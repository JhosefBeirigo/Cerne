//! Operações CRUD da Zona Pública (`drive_folders`, `files`, `files_fts_meta`, `files_fts_body`).
//!
//! Invariante: nenhum dado do Cofre pode ser gravado neste banco.

use core_domain::validate_logical_path;
use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::{MAX_HARD_TEXT_BYTES, StorageDb, StorageError};

#[derive(Debug, Clone, PartialEq)]
pub struct FolderRecord {
    pub id: String,
    pub name: String,
    pub logical_path: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileRecord {
    pub seq: i64,
    pub id: String,
    pub parent_folder_id: Option<String>,
    pub relative_path: String,
    pub filename: String,
    pub extension: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub local_mtime_ms: Option<i64>,
    pub is_downloaded: bool,
    pub sync_status: String,
    pub reading_percent: f64,
}

pub struct NewLocalFile<'a> {
    pub id: &'a str,
    pub parent_folder_id: Option<&'a str>,
    pub relative_path: &'a str,
    pub filename: &'a str,
    pub extension: &'a str,
    pub mime_type: &'a str,
    pub size_bytes: i64,
    pub sha256: &'a str,
    pub now_ms: i64,
    pub body_text: Option<&'a str>,
}

fn clean_fts_text(text: &str) -> String {
    if !text.as_bytes().iter().any(|&b| matches!(b, 0x00 | 0x02 | 0x03)) {
        return text.to_string();
    }
    text.chars()
        .map(|c| {
            if matches!(c, '\u{0000}' | '\u{0002}' | '\u{0003}') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

fn validate_folder_name(name: &str) -> Result<(), StorageError> {
    validate_logical_path(name)?;
    if name.contains('/') {
        return Err(StorageError::InvalidArgument(
            "nome de pasta não pode conter '/'",
        ));
    }
    Ok(())
}

impl StorageDb {
    pub fn list_user_folders(&self) -> Result<Vec<FolderRecord>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT drive_folder_id, name, logical_path
               FROM drive_folders
              WHERE role = 'USER' AND is_deleted = 0
              ORDER BY logical_path COLLATE NOCASE ASC;",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(FolderRecord {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    logical_path: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn create_user_folder(
        &mut self,
        id: &str,
        name: &str,
        now_ms: i64,
    ) -> Result<FolderRecord, StorageError> {
        self.ensure_writable()?;
        validate_folder_name(name)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let dup: Option<String> = tx
            .query_row(
                "SELECT drive_folder_id FROM drive_folders
                  WHERE role = 'USER' AND is_deleted = 0 AND logical_path = ?1 COLLATE NOCASE;",
                params![name],
                |r| r.get(0),
            )
            .optional()?;
        if dup.is_some() {
            return Err(StorageError::InvalidArgument("já existe pasta com esse nome"));
        }
        tx.execute(
            "INSERT INTO drive_folders (drive_folder_id, parent_drive_id, name, logical_path, role, created_time_ms, is_deleted)
             VALUES (?1, NULL, ?2, ?2, 'USER', ?3, 0);",
            params![id, name, now_ms],
        )?;
        tx.commit()?;
        Ok(FolderRecord {
            id: id.to_string(),
            name: name.to_string(),
            logical_path: name.to_string(),
        })
    }

    pub fn rename_user_folder(
        &mut self,
        folder_id: &str,
        new_name: &str,
    ) -> Result<(), StorageError> {
        self.ensure_writable()?;
        validate_folder_name(new_name)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let dup: Option<String> = tx
            .query_row(
                "SELECT drive_folder_id FROM drive_folders
                  WHERE role = 'USER' AND is_deleted = 0 AND logical_path = ?1 COLLATE NOCASE
                    AND drive_folder_id <> ?2;",
                params![new_name, folder_id],
                |r| r.get(0),
            )
            .optional()?;
        if dup.is_some() {
            return Err(StorageError::InvalidArgument("já existe pasta com esse nome"));
        }
        let updated = tx.execute(
            "UPDATE drive_folders
                SET name = ?1, logical_path = ?1
              WHERE drive_folder_id = ?2 AND role = 'USER' AND is_deleted = 0;",
            params![new_name, folder_id],
        )?;
        if updated != 1 {
            return Err(StorageError::InvalidArgument("pasta não encontrada"));
        }
        let files: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT seq, filename FROM files WHERE parent_folder_id = ?1 AND is_deleted = 0;",
            )?;
            stmt.query_map(params![folder_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for (seq, filename) in files {
            if filename.contains('/') {
                return Err(StorageError::InvariantViolation("filename contém '/'"));
            }
            let rel = format!("{new_name}/{filename}");
            validate_logical_path(&rel)?;
            tx.execute(
                "UPDATE files SET relative_path = ?1 WHERE seq = ?2;",
                params![rel, seq],
            )?;
            tx.execute("DELETE FROM files_fts_meta WHERE rowid = ?1;", params![seq])?;
            tx.execute(
                "INSERT INTO files_fts_meta (rowid, filename, relative_path) VALUES (?1, ?2, ?3);",
                params![seq, filename, rel],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Exclui logicamente uma pasta `USER`, cascateando soft delete para os arquivos ativos
    /// nela contidos e removendo suas entradas de `files_fts_meta`/`files_fts_body`.
    /// Retorna os `file_id`s afetados para limpeza no disco.
    pub fn soft_delete_user_folder(
        &mut self,
        folder_id: &str,
        now_ms: i64,
    ) -> Result<Vec<String>, StorageError> {
        self.ensure_writable()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let updated = tx.execute(
            "UPDATE drive_folders SET is_deleted = 1 WHERE drive_folder_id = ?1 AND role = 'USER' AND is_deleted = 0;",
            params![folder_id],
        )?;
        if updated != 1 {
            return Err(StorageError::InvalidArgument("pasta não encontrada"));
        }
        let files: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT seq, id FROM files WHERE parent_folder_id = ?1 AND is_deleted = 0;",
            )?;
            stmt.query_map(params![folder_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut deleted_ids = Vec::with_capacity(files.len());
        for (seq, id) in files {
            tx.execute(
                "UPDATE files SET is_deleted = 1, deleted_at_ms = ?1 WHERE seq = ?2;",
                params![now_ms, seq],
            )?;
            tx.execute("DELETE FROM files_fts_meta WHERE rowid = ?1;", params![seq])?;
            tx.execute("DELETE FROM files_fts_body WHERE rowid = ?1;", params![seq])?;
            deleted_ids.push(id);
        }
        tx.commit()?;
        Ok(deleted_ids)
    }

    pub fn list_active_files(&self) -> Result<Vec<FileRecord>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT f.seq, f.id, f.parent_folder_id, f.relative_path, f.filename,
                    f.extension, f.mime_type, f.size_bytes, f.local_mtime_ms,
                    f.is_downloaded, f.sync_status, COALESCE(rp.percent, 0.0)
               FROM files f
               LEFT JOIN reading_progress rp ON rp.file_id = f.id
              WHERE f.is_deleted = 0
              ORDER BY COALESCE(f.local_mtime_ms, 0) DESC, f.seq DESC;",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(FileRecord {
                    seq: r.get(0)?,
                    id: r.get(1)?,
                    parent_folder_id: r.get(2)?,
                    relative_path: r.get(3)?,
                    filename: r.get(4)?,
                    extension: r.get(5)?,
                    mime_type: r.get(6)?,
                    size_bytes: r.get(7)?,
                    local_mtime_ms: r.get(8)?,
                    is_downloaded: r.get::<_, i64>(9)? != 0,
                    sync_status: r.get(10)?,
                    reading_percent: r.get(11)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn insert_local_file(&mut self, file: &NewLocalFile<'_>) -> Result<i64, StorageError> {
        self.ensure_writable()?;
        validate_logical_path(file.relative_path)?;
        let expected_basename = file
            .relative_path
            .rsplit('/')
            .next()
            .unwrap_or(file.relative_path);
        if file.filename != expected_basename || file.filename.contains('/') {
            return Err(StorageError::InvariantViolation(
                "filename diverge do basename de relative_path",
            ));
        }
        if file.size_bytes < 0 {
            return Err(StorageError::InvalidArgument("size_bytes negativo"));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(parent_id) = file.parent_folder_id {
            let folder_path: Option<String> = tx
                .query_row(
                    "SELECT logical_path FROM drive_folders
                      WHERE drive_folder_id = ?1 AND role = 'USER' AND is_deleted = 0;",
                    params![parent_id],
                    |r| r.get(0),
                )
                .optional()?;
            let folder_path =
                folder_path.ok_or(StorageError::InvalidArgument("pasta destino não encontrada"))?;
            let expected_prefix = format!("{folder_path}/");
            if !file.relative_path.starts_with(&expected_prefix) {
                return Err(StorageError::InvariantViolation(
                    "relative_path não pertence à pasta informada",
                ));
            }
        }
        if let Some(body) = file.body_text {
            let max_bytes = Self::read_max_text_bytes(&tx)?.min(MAX_HARD_TEXT_BYTES);
            if body.len() > max_bytes {
                return Err(StorageError::TextTooLarge {
                    len: body.len(),
                    max: max_bytes,
                });
            }
        }
        tx.execute(
            "INSERT INTO files (
                id, parent_folder_id, relative_path, filename, extension, mime_type,
                size_bytes, local_sha256, local_mtime_ms, created_time_ms, is_downloaded,
                is_deleted, sync_status
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, 1, 0, 'PENDING_UPLOAD');",
            params![
                file.id,
                file.parent_folder_id,
                file.relative_path,
                file.filename,
                file.extension,
                file.mime_type,
                file.size_bytes,
                file.sha256,
                file.now_ms,
            ],
        )?;
        let seq = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO files_fts_meta (rowid, filename, relative_path) VALUES (?1, ?2, ?3);",
            params![seq, file.filename, file.relative_path],
        )?;
        if let Some(body) = file.body_text {
            let cleaned = clean_fts_text(body);
            tx.execute(
                "INSERT INTO files_fts_body (rowid, extracted_text) VALUES (?1, ?2);",
                params![seq, cleaned],
            )?;
        }
        tx.commit()?;
        Ok(seq)
    }

    pub fn move_file_to_folder(
        &mut self,
        file_id: &str,
        target_folder_id: &str,
    ) -> Result<(), StorageError> {
        self.ensure_writable()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let folder_path: Option<String> = tx
            .query_row(
                "SELECT logical_path FROM drive_folders WHERE drive_folder_id = ?1 AND role = 'USER' AND is_deleted = 0;",
                params![target_folder_id],
                |r| r.get(0),
            )
            .optional()?;
        let folder_path =
            folder_path.ok_or(StorageError::InvalidArgument("pasta destino não encontrada"))?;
        let row: Option<(i64, String)> = tx
            .query_row(
                "SELECT seq, filename FROM files WHERE id = ?1 AND is_deleted = 0;",
                params![file_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (seq, filename) = row.ok_or(StorageError::InvalidArgument("arquivo não encontrado"))?;
        if filename.contains('/') {
            return Err(StorageError::InvariantViolation("filename contém '/'"));
        }
        let new_rel = format!("{folder_path}/{filename}");
        validate_logical_path(&new_rel)?;
        tx.execute(
            "UPDATE files SET parent_folder_id = ?1, relative_path = ?2 WHERE seq = ?3;",
            params![target_folder_id, new_rel, seq],
        )?;
        tx.execute("DELETE FROM files_fts_meta WHERE rowid = ?1;", params![seq])?;
        tx.execute(
            "INSERT INTO files_fts_meta (rowid, filename, relative_path) VALUES (?1, ?2, ?3);",
            params![seq, filename, new_rel],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn soft_delete_file(&mut self, file_id: &str, now_ms: i64) -> Result<(), StorageError> {
        self.ensure_writable()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seq: Option<i64> = tx
            .query_row(
                "SELECT seq FROM files WHERE id = ?1 AND is_deleted = 0;",
                params![file_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(seq) = seq else {
            return Ok(());
        };
        tx.execute(
            "UPDATE files SET is_deleted = 1, deleted_at_ms = ?1 WHERE seq = ?2;",
            params![now_ms, seq],
        )?;
        tx.execute("DELETE FROM files_fts_meta WHERE rowid = ?1;", params![seq])?;
        tx.execute("DELETE FROM files_fts_body WHERE rowid = ?1;", params![seq])?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_files_fts_invariants_and_cascade_soft_delete() {
        let mut db = StorageDb::open_in_memory().unwrap();
        db.create_user_folder("f1", "Livros", 1).unwrap();
        db.create_user_folder("f2", "Notas", 2).unwrap();

        // Duplicata case-insensitive rejeitada.
        assert!(db.create_user_folder("f3", "livros", 3).is_err());

        // Invariante basename e prefixo de pasta.
        assert!(db
            .insert_local_file(&NewLocalFile {
                id: "bad-1",
                parent_folder_id: Some("f1"),
                relative_path: "Notas/errado.md",
                filename: "errado.md",
                extension: "md",
                mime_type: "text/markdown",
                size_bytes: 1,
                sha256: "00",
                now_ms: 10,
                body_text: Some("x"),
            })
            .is_err());
        assert!(db
            .insert_local_file(&NewLocalFile {
                id: "bad-2",
                parent_folder_id: Some("f1"),
                relative_path: "Livros/a.md",
                filename: "b.md",
                extension: "md",
                mime_type: "text/markdown",
                size_bytes: 1,
                sha256: "00",
                now_ms: 10,
                body_text: Some("x"),
            })
            .is_err());

        db.insert_local_file(&NewLocalFile {
            id: "doc-1",
            parent_folder_id: Some("f1"),
            relative_path: "Livros/dom.md",
            filename: "dom.md",
            extension: "md",
            mime_type: "text/markdown",
            size_bytes: 12,
            sha256: "abc",
            now_ms: 10,
            body_text: Some("capitu bentinho"),
        })
        .unwrap();

        assert_eq!(db.search_body_literal("capitu", 10).unwrap().len(), 1);

        // Renomear pasta atualiza relative_path e FTS5 meta.
        db.rename_user_folder("f1", "Leituras").unwrap();
        let active = db.list_active_files().unwrap();
        assert_eq!(active[0].relative_path, "Leituras/dom.md");

        // Mover arquivo para outra pasta.
        db.move_file_to_folder("doc-1", "f2").unwrap();
        assert_eq!(db.list_active_files().unwrap()[0].relative_path, "Notas/dom.md");

        // Soft delete da pasta cascateia para o arquivo e limpa FTS5.
        let removed = db.soft_delete_user_folder("f2", 99).unwrap();
        assert_eq!(removed, vec!["doc-1".to_string()]);
        assert!(db.list_active_files().unwrap().is_empty());
        assert!(db.search_body_literal("capitu", 10).unwrap().is_empty());
        assert!(db.soft_delete_user_folder("inexistente", 100).is_err());
    }
}
