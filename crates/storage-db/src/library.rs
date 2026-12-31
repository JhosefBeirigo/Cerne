//! Operações CRUD da Zona Pública (`drive_folders`, `files`, `files_fts_meta`, `files_fts_body`, `app_settings`).
//!
//! Invariante: nenhum dado do Cofre pode ser gravado neste banco.

use core_domain::{validate_entity_id, validate_logical_path};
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
    pub local_sha256: Option<String>,
    pub local_mtime_ms: Option<i64>,
    pub created_time_ms: Option<i64>,
    pub is_downloaded: bool,
    pub is_deleted: bool,
    pub deleted_at_ms: Option<i64>,
    pub sync_status: String,
    pub reading_percent: f64,
    pub reading_position_ref: Option<String>,
    pub reading_updated_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DuplicateFileItem {
    pub id: String,
    pub filename: String,
    pub relative_path: String,
    pub size_bytes: i64,
    pub seq: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DuplicateGroup {
    pub sha256: String,
    pub size_bytes: i64,
    pub keep: DuplicateFileItem,
    pub duplicates: Vec<DuplicateFileItem>,
}

fn duplicate_name_penalty(filename: &str) -> (u8, usize) {
    let lower = filename.to_lowercase();
    let has_copy_marker = lower.contains("(1)")
        || lower.contains("(2)")
        || lower.contains("(3)")
        || lower.contains("copia")
        || lower.contains("cópia")
        || lower.contains(" copy")
        || lower.contains(".epub 1")
        || lower.contains(".pdf 1");
    (u8::from(has_copy_marker), filename.len())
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
    if !text
        .as_bytes()
        .iter()
        .any(|&b| matches!(b, 0x00 | 0x02 | 0x03))
    {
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

fn validate_filename(name: &str) -> Result<(), StorageError> {
    validate_logical_path(name)?;
    if name.contains('/') {
        return Err(StorageError::InvalidArgument(
            "nome de arquivo não pode conter '/'",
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
              ORDER BY logical_path COLLATE BINARY ASC;",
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
        validate_entity_id(id)?;
        validate_folder_name(name)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let dup: Option<String> = tx
            .query_row(
                "SELECT drive_folder_id FROM drive_folders
                  WHERE role = 'USER' AND is_deleted = 0 AND logical_path = ?1;",
                params![name],
                |r| r.get(0),
            )
            .optional()?;
        if dup.is_some() {
            return Err(StorageError::InvalidArgument(
                "já existe pasta com esse nome",
            ));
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
        validate_entity_id(folder_id)?;
        validate_folder_name(new_name)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old_path: Option<String> = tx
            .query_row(
                "SELECT logical_path FROM drive_folders
                  WHERE drive_folder_id = ?1 AND role = 'USER' AND is_deleted = 0;",
                params![folder_id],
                |r| r.get(0),
            )
            .optional()?;
        let old_path = old_path.ok_or(StorageError::InvalidArgument("pasta não encontrada"))?;
        let new_path = match old_path.rsplit_once('/') {
            Some((parent, _)) => format!("{parent}/{new_name}"),
            None => new_name.to_string(),
        };
        validate_logical_path(&new_path)?;

        let dup: Option<String> = tx
            .query_row(
                "SELECT drive_folder_id FROM drive_folders
                  WHERE role = 'USER' AND is_deleted = 0 AND logical_path = ?1
                    AND drive_folder_id <> ?2;",
                params![new_path, folder_id],
                |r| r.get(0),
            )
            .optional()?;
        if dup.is_some() {
            return Err(StorageError::InvalidArgument(
                "já existe pasta com esse nome",
            ));
        }

        // Atualiza a pasta e quaisquer subpastas descendentes via CTE recursiva.
        let subtree: Vec<(String, String)> = {
            let mut stmt = tx.prepare(
                "WITH RECURSIVE sub(id, lp) AS (
                    SELECT drive_folder_id, logical_path FROM drive_folders
                     WHERE drive_folder_id = ?1 AND role = 'USER' AND is_deleted = 0
                    UNION ALL
                    SELECT df.drive_folder_id, df.logical_path FROM drive_folders df
                      JOIN sub ON df.parent_drive_id = sub.id
                     WHERE df.role = 'USER' AND df.is_deleted = 0
                 )
                 SELECT id, lp FROM sub;",
            )?;
            stmt.query_map(params![folder_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?
        };

        let old_prefix = format!("{old_path}/");
        for (fid, lp) in &subtree {
            let updated_lp = if fid == folder_id {
                new_path.clone()
            } else if let Some(rest) = lp.strip_prefix(&old_prefix) {
                format!("{new_path}/{rest}")
            } else {
                return Err(StorageError::InvariantViolation(
                    "subpasta com logical_path inconsistente",
                ));
            };
            validate_logical_path(&updated_lp)?;
            if fid == folder_id {
                tx.execute(
                    "UPDATE drive_folders SET name = ?1, logical_path = ?2 WHERE drive_folder_id = ?3;",
                    params![new_name, updated_lp, fid],
                )?;
            } else {
                tx.execute(
                    "UPDATE drive_folders SET logical_path = ?1 WHERE drive_folder_id = ?2;",
                    params![updated_lp, fid],
                )?;
            }

            let files: Vec<(i64, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT seq, filename FROM files WHERE parent_folder_id = ?1 AND is_deleted = 0;",
                )?;
                stmt.query_map(params![fid], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for (seq, filename) in files {
                if filename.contains('/') {
                    return Err(StorageError::InvariantViolation("filename contém '/'"));
                }
                let rel = format!("{updated_lp}/{filename}");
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
        }
        tx.commit()?;
        Ok(())
    }

    /// Exclui logicamente uma pasta `USER` (e subpastas), cascateando soft delete para os arquivos
    /// ativos, removendo `index_queue` e entradas FTS5. Retorna os `file_id`s afetados.
    pub fn soft_delete_user_folder(
        &mut self,
        folder_id: &str,
        now_ms: i64,
    ) -> Result<Vec<String>, StorageError> {
        self.ensure_writable()?;
        validate_entity_id(folder_id)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let folder_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "WITH RECURSIVE sub(id) AS (
                    SELECT drive_folder_id FROM drive_folders
                     WHERE drive_folder_id = ?1 AND role = 'USER' AND is_deleted = 0
                    UNION ALL
                    SELECT df.drive_folder_id FROM drive_folders df
                      JOIN sub ON df.parent_drive_id = sub.id
                     WHERE df.role = 'USER' AND df.is_deleted = 0
                 )
                 SELECT id FROM sub;",
            )?;
            stmt.query_map(params![folder_id], |r| r.get(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        if folder_ids.is_empty() {
            return Err(StorageError::InvalidArgument("pasta não encontrada"));
        }
        let mut deleted_ids = Vec::new();
        for fid in &folder_ids {
            tx.execute(
                "UPDATE drive_folders SET is_deleted = 1 WHERE drive_folder_id = ?1;",
                params![fid],
            )?;
            let files: Vec<(i64, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT seq, id FROM files WHERE parent_folder_id = ?1 AND is_deleted = 0;",
                )?;
                stmt.query_map(params![fid], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?
            };
            for (seq, id) in files {
                tx.execute(
                    "UPDATE files SET is_deleted = 1, deleted_at_ms = ?1 WHERE seq = ?2;",
                    params![now_ms, seq],
                )?;
                tx.execute("DELETE FROM index_queue WHERE file_id = ?1;", params![id])?;
                tx.execute("DELETE FROM files_fts_meta WHERE rowid = ?1;", params![seq])?;
                tx.execute("DELETE FROM files_fts_body WHERE rowid = ?1;", params![seq])?;
                deleted_ids.push(id);
            }
        }
        tx.commit()?;
        Ok(deleted_ids)
    }

    pub fn find_duplicate_groups(&self) -> Result<Vec<DuplicateGroup>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT local_sha256, id, filename, relative_path, size_bytes, seq
             FROM files
             WHERE is_deleted = 0
               AND local_sha256 IS NOT NULL
               AND local_sha256 != ''
               AND local_sha256 IN (
                   SELECT local_sha256
                   FROM files
                   WHERE is_deleted = 0
                     AND local_sha256 IS NOT NULL
                     AND local_sha256 != ''
                   GROUP BY local_sha256
                   HAVING COUNT(*) > 1
               )
             ORDER BY local_sha256 ASC, seq ASC;",
        )?;

        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                DuplicateFileItem {
                    id: r.get(1)?,
                    filename: r.get(2)?,
                    relative_path: r.get(3)?,
                    size_bytes: r.get(4)?,
                    seq: r.get(5)?,
                },
            ))
        })?;

        let mut grouped: Vec<(String, Vec<DuplicateFileItem>)> = Vec::new();
        for row in rows {
            let (sha, item) = row?;
            if let Some(last) = grouped.last_mut() {
                if last.0 == sha {
                    last.1.push(item);
                    continue;
                }
            }
            grouped.push((sha, vec![item]));
        }

        let mut out = Vec::with_capacity(grouped.len());
        for (sha256, mut items) in grouped {
            if items.len() < 2 {
                continue;
            }
            // Mantém primeiro o nome mais limpo (sem "(1)", "cópia", etc.), depois mais curto e mais antigo.
            items.sort_by(|a, b| {
                duplicate_name_penalty(&a.filename)
                    .cmp(&duplicate_name_penalty(&b.filename))
                    .then_with(|| a.seq.cmp(&b.seq))
            });
            let keep = items.remove(0);
            let size_bytes = keep.size_bytes;
            out.push(DuplicateGroup {
                sha256,
                size_bytes,
                keep,
                duplicates: items,
            });
        }
        // Ordena por espaço recuperável (maior primeiro).
        out.sort_by(|a, b| {
            let freed_a = a.size_bytes.saturating_mul(a.duplicates.len() as i64);
            let freed_b = b.size_bytes.saturating_mul(b.duplicates.len() as i64);
            freed_b.cmp(&freed_a)
        });
        Ok(out)
    }

    pub fn list_active_files(&self) -> Result<Vec<FileRecord>, StorageError> {
        self.list_files_by_deleted(false)
    }

    pub fn list_trashed_files(&self) -> Result<Vec<FileRecord>, StorageError> {
        self.list_files_by_deleted(true)
    }

    pub fn has_active_file(&self, file_id: &str) -> Result<bool, StorageError> {
        validate_entity_id(file_id)?;
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT seq FROM files WHERE id = ?1 AND is_deleted = 0;",
                params![file_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    pub fn has_active_path(&self, relative_path: &str) -> Result<bool, StorageError> {
        validate_logical_path(relative_path)?;
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT seq FROM files WHERE relative_path = ?1 AND is_deleted = 0;",
                params![relative_path],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    fn list_files_by_deleted(&self, deleted: bool) -> Result<Vec<FileRecord>, StorageError> {
        let flag = i64::from(deleted);
        let mut stmt = self.conn.prepare(
            "SELECT f.seq, f.id, f.parent_folder_id, f.relative_path, f.filename,
                    f.extension, f.mime_type, f.size_bytes, f.local_sha256, f.local_mtime_ms,
                    f.created_time_ms, f.is_downloaded, f.is_deleted, f.deleted_at_ms, f.sync_status,
                    COALESCE(rp.percent, 0.0), rp.position_ref, rp.updated_at_ms
               FROM files f
               LEFT JOIN reading_progress rp ON rp.file_id = f.id
              WHERE f.is_deleted = ?1
              ORDER BY COALESCE(f.created_time_ms, f.local_mtime_ms, 0) DESC, f.seq DESC;",
        )?;
        let rows = stmt
            .query_map(params![flag], |r| {
                Ok(FileRecord {
                    seq: r.get(0)?,
                    id: r.get(1)?,
                    parent_folder_id: r.get(2)?,
                    relative_path: r.get(3)?,
                    filename: r.get(4)?,
                    extension: r.get(5)?,
                    mime_type: r.get(6)?,
                    size_bytes: r.get(7)?,
                    local_sha256: r.get(8)?,
                    local_mtime_ms: r.get(9)?,
                    created_time_ms: r.get(10)?,
                    is_downloaded: r.get::<_, i64>(11)? != 0,
                    is_deleted: r.get::<_, i64>(12)? != 0,
                    deleted_at_ms: r.get(13)?,
                    sync_status: r.get(14)?,
                    reading_percent: r.get(15)?,
                    reading_position_ref: r.get(16)?,
                    reading_updated_at_ms: r.get(17)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Atualiza apenas o texto extraído em `files_fts_body` (usado após extração assíncrona no worker isolado).
    pub fn update_file_extracted_body(
        &mut self,
        file_id: &str,
        body_text: &str,
    ) -> Result<bool, StorageError> {
        self.ensure_writable()?;
        validate_entity_id(file_id)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let max_bytes = Self::read_max_text_bytes(&tx)?.min(MAX_HARD_TEXT_BYTES);
        if body_text.len() > max_bytes {
            return Err(StorageError::TextTooLarge {
                len: body_text.len(),
                max: max_bytes,
            });
        }
        let seq: Option<i64> = tx
            .query_row(
                "SELECT seq FROM files WHERE id = ?1 AND is_deleted = 0;",
                params![file_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(seq) = seq else {
            return Ok(false);
        };
        tx.execute("DELETE FROM files_fts_body WHERE rowid = ?1;", params![seq])?;
        let cleaned = clean_fts_text(body_text);
        tx.execute(
            "INSERT INTO files_fts_body (rowid, extracted_text) VALUES (?1, ?2);",
            params![seq, cleaned],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Consulta o progresso de leitura atual (`position_ref`, `percent`, `updated_at_ms`) de um arquivo.
    pub fn get_reading_progress(
        &self,
        file_id: &str,
    ) -> Result<Option<(String, f64, i64)>, StorageError> {
        validate_entity_id(file_id)?;
        let row = self
            .conn
            .query_row(
                "SELECT position_ref, percent, updated_at_ms FROM reading_progress WHERE file_id = ?1;",
                params![file_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(row)
    }

    /// Salva ou atualiza o progresso de leitura (`reading_progress`) de um arquivo ativo.
    pub fn upsert_reading_progress(
        &mut self,
        file_id: &str,
        percent: f64,
        position_ref: &str,
        now_ms: i64,
    ) -> Result<bool, StorageError> {
        self.ensure_writable()?;
        validate_entity_id(file_id)?;
        if !percent.is_finite() || !(0.0..=100.0).contains(&percent) {
            return Err(StorageError::InvalidArgument(
                "percentual de leitura deve estar entre 0 e 100",
            ));
        }
        if position_ref.is_empty()
            || position_ref.len() > 1024
            || position_ref.chars().any(|c| c.is_control())
        {
            return Err(StorageError::InvalidArgument("position_ref inválido"));
        }
        if now_ms < 0 {
            return Err(StorageError::InvalidArgument("now_ms negativo"));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT seq FROM files WHERE id = ?1 AND is_deleted = 0;",
                params![file_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO reading_progress (file_id, position_ref, percent, updated_at_ms, device_id)
             VALUES (?1, ?2, ?3, ?4, 'local')
             ON CONFLICT(file_id) DO UPDATE
               SET position_ref = excluded.position_ref,
                   percent = excluded.percent,
                   updated_at_ms = excluded.updated_at_ms,
                   device_id = excluded.device_id;",
            params![file_id, position_ref, percent, now_ms],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Mescla progresso de leitura remoto usando regra LWW (*last-write-wins*) por `updated_at_ms`.
    /// Retorna `Ok(true)` apenas quando o progresso local foi efetivamente inserido ou atualizado.
    pub fn merge_reading_progress(
        &mut self,
        file_id: &str,
        percent: f64,
        position_ref: &str,
        updated_at_ms: i64,
        device_id: &str,
    ) -> Result<bool, StorageError> {
        self.ensure_writable()?;
        validate_entity_id(file_id)?;
        if !percent.is_finite() || !(0.0..=100.0).contains(&percent) {
            return Err(StorageError::InvalidArgument(
                "percentual de leitura deve estar entre 0 e 100",
            ));
        }
        let clean_pos = if position_ref.trim().is_empty() {
            format!("percent:{:.1}", percent)
        } else {
            position_ref.trim().to_string()
        };
        if clean_pos.len() > 1024 || clean_pos.chars().any(|c| c.is_control()) {
            return Err(StorageError::InvalidArgument("position_ref inválido"));
        }
        if updated_at_ms < 0 {
            return Err(StorageError::InvalidArgument("updated_at_ms negativo"));
        }
        let clean_dev = if device_id.trim().is_empty() || device_id.len() > 128 {
            "remote"
        } else {
            device_id.trim()
        };
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT seq FROM files WHERE id = ?1 AND is_deleted = 0;",
                params![file_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Ok(false);
        }
        let existing: Option<(String, f64, i64)> = tx
            .query_row(
                "SELECT position_ref, percent, updated_at_ms FROM reading_progress WHERE file_id = ?1;",
                params![file_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let should_apply = match existing {
            None => true,
            Some((cur_pos, cur_pct, cur_ts)) => {
                if updated_at_ms > cur_ts {
                    true
                } else if updated_at_ms == cur_ts {
                    percent > cur_pct
                        || (percent == cur_pct
                            && clean_pos != cur_pos
                            && !cur_pos.starts_with("page:"))
                } else {
                    false
                }
            }
        };
        if !should_apply {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO reading_progress (file_id, position_ref, percent, updated_at_ms, device_id)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(file_id) DO UPDATE
               SET position_ref = excluded.position_ref,
                   percent = excluded.percent,
                   updated_at_ms = excluded.updated_at_ms,
                   device_id = excluded.device_id;",
            params![file_id, clean_pos, percent, updated_at_ms, clean_dev],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn insert_local_file(&mut self, file: &NewLocalFile<'_>) -> Result<i64, StorageError> {
        self.ensure_writable()?;
        validate_entity_id(file.id)?;
        validate_logical_path(file.relative_path)?;
        validate_filename(file.filename)?;
        let expected_basename = file
            .relative_path
            .rsplit('/')
            .next()
            .unwrap_or(file.relative_path);
        if file.filename != expected_basename {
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
            validate_entity_id(parent_id)?;
            let folder_path: Option<String> = tx
                .query_row(
                    "SELECT logical_path FROM drive_folders
                      WHERE drive_folder_id = ?1 AND role = 'USER' AND is_deleted = 0;",
                    params![parent_id],
                    |r| r.get(0),
                )
                .optional()?;
            let folder_path = folder_path.ok_or(StorageError::InvalidArgument(
                "pasta destino não encontrada",
            ))?;
            let expected_rel = format!("{folder_path}/{}", file.filename);
            if file.relative_path != expected_rel {
                return Err(StorageError::InvariantViolation(
                    "relative_path deve ser exatamente '<pasta>/<filename>'",
                ));
            }
        } else if file.relative_path.contains('/') {
            return Err(StorageError::InvariantViolation(
                "arquivo na raiz não pode conter '/' em relative_path",
            ));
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
        let body_clean = file.body_text.map(clean_fts_text).unwrap_or_default();
        tx.execute(
            "INSERT INTO files_fts_body (rowid, extracted_text) VALUES (?1, ?2);",
            params![seq, body_clean],
        )?;
        tx.commit()?;
        Ok(seq)
    }

    pub fn update_file_content(
        &mut self,
        file_id: &str,
        content: &str,
        size_bytes: i64,
        sha256: &str,
        now_ms: i64,
    ) -> Result<(), StorageError> {
        self.ensure_writable()?;
        validate_entity_id(file_id)?;
        if size_bytes < 0 {
            return Err(StorageError::InvalidArgument("size_bytes negativo"));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let max_bytes = Self::read_max_text_bytes(&tx)?.min(MAX_HARD_TEXT_BYTES);
        if content.len() > max_bytes {
            return Err(StorageError::TextTooLarge {
                len: content.len(),
                max: max_bytes,
            });
        }
        let seq: Option<i64> = tx
            .query_row(
                "SELECT seq FROM files WHERE id = ?1 AND is_deleted = 0;",
                params![file_id],
                |r| r.get(0),
            )
            .optional()?;
        let seq = seq.ok_or(StorageError::InvalidArgument("arquivo não encontrado"))?;
        tx.execute(
            "UPDATE files
                SET size_bytes = ?1, local_sha256 = ?2, local_mtime_ms = ?3, sync_status = 'PENDING_UPLOAD'
              WHERE seq = ?4;",
            params![size_bytes, sha256, now_ms, seq],
        )?;
        tx.execute("DELETE FROM files_fts_body WHERE rowid = ?1;", params![seq])?;
        let cleaned = clean_fts_text(content);
        tx.execute(
            "INSERT INTO files_fts_body (rowid, extracted_text) VALUES (?1, ?2);",
            params![seq, cleaned],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn rename_file(
        &mut self,
        file_id: &str,
        new_filename: &str,
        now_ms: i64,
    ) -> Result<String, StorageError> {
        self.ensure_writable()?;
        validate_entity_id(file_id)?;
        validate_filename(new_filename)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(i64, Option<String>)> = tx
            .query_row(
                "SELECT seq, parent_folder_id FROM files WHERE id = ?1 AND is_deleted = 0;",
                params![file_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (seq, parent_id) =
            row.ok_or(StorageError::InvalidArgument("arquivo não encontrado"))?;
        let new_rel = match parent_id {
            Some(pid) => {
                let folder_path: String = tx.query_row(
                    "SELECT logical_path FROM drive_folders WHERE drive_folder_id = ?1 AND role = 'USER' AND is_deleted = 0;",
                    params![pid],
                    |r| r.get(0),
                )?;
                format!("{folder_path}/{new_filename}")
            }
            None => new_filename.to_string(),
        };
        validate_logical_path(&new_rel)?;
        tx.execute(
            "UPDATE files SET filename = ?1, relative_path = ?2, local_mtime_ms = ?3, sync_status = 'PENDING_UPLOAD' WHERE seq = ?4;",
            params![new_filename, new_rel, now_ms, seq],
        )?;
        tx.execute("DELETE FROM files_fts_meta WHERE rowid = ?1;", params![seq])?;
        tx.execute(
            "INSERT INTO files_fts_meta (rowid, filename, relative_path) VALUES (?1, ?2, ?3);",
            params![seq, new_filename, new_rel],
        )?;
        tx.commit()?;
        Ok(new_rel)
    }

    pub fn move_file_to_folder(
        &mut self,
        file_id: &str,
        target_folder_id: &str,
    ) -> Result<(), StorageError> {
        self.ensure_writable()?;
        validate_entity_id(file_id)?;
        validate_entity_id(target_folder_id)?;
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
        let folder_path = folder_path.ok_or(StorageError::InvalidArgument(
            "pasta destino não encontrada",
        ))?;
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
            "UPDATE files SET parent_folder_id = ?1, relative_path = ?2, sync_status = 'PENDING_UPLOAD' WHERE seq = ?3;",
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

    /// Envia um arquivo ativo para a Lixeira (soft-delete), removendo `index_queue` e entradas FTS5.
    /// Retorna `Ok(true)` se exatamente 1 arquivo ativo foi marcado, ou `Ok(false)` se não existia.
    pub fn soft_delete_file(&mut self, file_id: &str, now_ms: i64) -> Result<bool, StorageError> {
        self.ensure_writable()?;
        validate_entity_id(file_id)?;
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
            return Ok(false);
        };
        tx.execute(
            "UPDATE files SET is_deleted = 1, deleted_at_ms = ?1 WHERE seq = ?2;",
            params![now_ms, seq],
        )?;
        tx.execute(
            "DELETE FROM index_queue WHERE file_id = ?1;",
            params![file_id],
        )?;
        tx.execute("DELETE FROM files_fts_meta WHERE rowid = ?1;", params![seq])?;
        tx.execute("DELETE FROM files_fts_body WHERE rowid = ?1;", params![seq])?;
        tx.commit()?;
        Ok(true)
    }

    /// Restaura um arquivo da Lixeira (`is_deleted = 1` -> `0`) e reinscreve `files_fts_meta`.
    pub fn restore_file(&mut self, file_id: &str) -> Result<bool, StorageError> {
        self.ensure_writable()?;
        validate_entity_id(file_id)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        struct RestoreRow {
            seq: i64,
            filename: String,
            relative_path: String,
            parent_folder_id: Option<String>,
            local_sha256: Option<String>,
        }
        let row: Option<RestoreRow> = tx
            .query_row(
                "SELECT seq, filename, relative_path, parent_folder_id, local_sha256 FROM files WHERE id = ?1 AND is_deleted = 1;",
                params![file_id],
                |r| {
                    Ok(RestoreRow {
                        seq: r.get(0)?,
                        filename: r.get(1)?,
                        relative_path: r.get(2)?,
                        parent_folder_id: r.get(3)?,
                        local_sha256: r.get(4)?,
                    })
                },
            )
            .optional()?;
        let Some(RestoreRow {
            seq,
            filename,
            relative_path,
            parent_folder_id,
            local_sha256,
        }) = row
        else {
            return Ok(false);
        };
        if let Some(ref pid) = parent_folder_id {
            let parent_active: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM drive_folders WHERE drive_folder_id = ?1 AND is_deleted = 0;",
                    params![pid],
                    |r| r.get(0),
                )
                .optional()?;
            if parent_active.is_none() {
                return Err(StorageError::InvalidArgument(
                    "pasta pai está excluída; restaure ou mova o arquivo primeiro",
                ));
            }
        }
        let conflict_active: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM files WHERE relative_path = ?1 AND is_deleted = 0 AND seq <> ?2;",
                params![relative_path, seq],
                |r| r.get(0),
            )
            .optional()?;
        if conflict_active.is_some() {
            return Err(StorageError::InvalidArgument(
                "já existe um arquivo ativo com o mesmo caminho",
            ));
        }
        tx.execute(
            "UPDATE files SET is_deleted = 0, deleted_at_ms = NULL WHERE seq = ?1;",
            params![seq],
        )?;
        tx.execute(
            "INSERT INTO files_fts_meta (rowid, filename, relative_path) VALUES (?1, ?2, ?3);",
            params![seq, filename, relative_path],
        )?;
        if let Some(sha) = local_sha256 {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()
                .and_then(|d| i64::try_from(d.as_millis()).ok())
                .unwrap_or(0);
            tx.execute(
                "INSERT OR REPLACE INTO index_queue (file_id, content_sha256, status, attempts, retry_after_ms, claimed_at_ms, last_error, updated_at_ms) VALUES (?1, ?2, 'PENDING', 0, 0, NULL, NULL, ?3);",
                params![file_id, sha, now_ms],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Remove definitivamente um arquivo do banco (seja ativo ou na Lixeira) e limpa FTS5/fila.
    /// Retorna `Ok(true)` somente se a linha existia e foi removida.
    pub fn purge_file(&mut self, file_id: &str) -> Result<bool, StorageError> {
        self.ensure_writable()?;
        validate_entity_id(file_id)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seq: Option<i64> = tx
            .query_row(
                "SELECT seq FROM files WHERE id = ?1;",
                params![file_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(seq) = seq else {
            return Ok(false);
        };
        tx.execute(
            "DELETE FROM index_queue WHERE file_id = ?1;",
            params![file_id],
        )?;
        tx.execute("DELETE FROM files_fts_meta WHERE rowid = ?1;", params![seq])?;
        tx.execute("DELETE FROM files_fts_body WHERE rowid = ?1;", params![seq])?;
        let deleted = tx.execute("DELETE FROM files WHERE seq = ?1;", params![seq])?;
        tx.commit()?;
        Ok(deleted == 1)
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, StorageError> {
        if key.is_empty() || key.len() > 128 || key.chars().any(|c| c.is_control()) {
            return Err(StorageError::InvalidArgument(
                "chave de configuração inválida",
            ));
        }
        let val: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?1;",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(val)
    }

    pub fn set_setting(&mut self, key: &str, value: &str) -> Result<(), StorageError> {
        self.ensure_writable()?;
        if key.is_empty() || key.len() > 128 || key.chars().any(|c| c.is_control()) {
            return Err(StorageError::InvalidArgument(
                "chave de configuração inválida",
            ));
        }
        if value.len() > 64 * 1024 {
            return Err(StorageError::InvalidArgument(
                "valor de configuração excede 64 KiB",
            ));
        }
        self.conn.execute(
            "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value;",
            params![key, value],
        )?;
        Ok(())
    }

    /// Lista todas as entradas de `app_settings` cuja chave começa com `prefix`,
    /// retornando um mapa com a chave já sem o prefixo (sufixo -> valor).
    pub fn list_settings_by_prefix(
        &self,
        prefix: &str,
    ) -> Result<std::collections::HashMap<String, String>, StorageError> {
        if prefix.is_empty() || prefix.len() > 120 || prefix.chars().any(|c| c.is_control()) {
            return Err(StorageError::InvalidArgument(
                "prefixo de configuração inválido",
            ));
        }
        let mut upper = prefix.to_string();
        let last = upper.pop().unwrap();
        let next_char = char::from_u32(last as u32 + 1).ok_or(StorageError::InvalidArgument(
            "prefixo de configuração inválido",
        ))?;
        upper.push(next_char);

        let mut stmt = self
            .conn
            .prepare("SELECT key, value FROM app_settings WHERE key >= ?1 AND key < ?2;")?;
        let mut map = std::collections::HashMap::new();
        let rows = stmt.query_map(params![prefix, upper], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (k, v) = row?;
            if let Some(suffix) = k.strip_prefix(prefix) {
                map.insert(suffix.to_string(), v);
            }
        }
        Ok(map)
    }

    /// Grava várias entradas em `app_settings` dentro de uma única transação.
    pub fn set_settings_batch(&mut self, entries: &[(String, String)]) -> Result<(), StorageError> {
        if entries.is_empty() {
            return Ok(());
        }
        self.ensure_writable()?;
        for (key, value) in entries {
            if key.is_empty() || key.len() > 128 || key.chars().any(|c| c.is_control()) {
                return Err(StorageError::InvalidArgument(
                    "chave de configuração inválida",
                ));
            }
            if value.len() > 64 * 1024 {
                return Err(StorageError::InvalidArgument(
                    "valor de configuração excede 64 KiB",
                ));
            }
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value;",
            )?;
            for (key, value) in entries {
                stmt.execute(params![key, value])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_setting(&mut self, key: &str) -> Result<(), StorageError> {
        self.ensure_writable()?;
        if key.is_empty() || key.len() > 128 || key.chars().any(|c| c.is_control()) {
            return Err(StorageError::InvalidArgument(
                "chave de configuração inválida",
            ));
        }
        self.conn
            .execute("DELETE FROM app_settings WHERE key = ?1;", params![key])?;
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

        // Duplicata exata (case-sensitive binária) rejeitada; ID com traversal rejeitado.
        assert!(db.create_user_folder("f3", "Livros", 3).is_err());
        assert!(db.create_user_folder("../evil", "Evil", 3).is_err());

        // Invariante basename e prefixo exato de pasta.
        assert!(
            db.insert_local_file(&NewLocalFile {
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
            .is_err()
        );
        assert!(
            db.insert_local_file(&NewLocalFile {
                id: "bad-sub",
                parent_folder_id: Some("f1"),
                relative_path: "Livros/sub/a.md",
                filename: "a.md",
                extension: "md",
                mime_type: "text/markdown",
                size_bytes: 1,
                sha256: "00",
                now_ms: 10,
                body_text: Some("x"),
            })
            .is_err()
        );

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

        // Arquivo sem corpo indexado ainda é encontrado por metadados em search_combined_literal!
        db.insert_local_file(&NewLocalFile {
            id: "doc-2",
            parent_folder_id: Some("f1"),
            relative_path: "Livros/manual-rust.pdf",
            filename: "manual-rust.pdf",
            extension: "pdf",
            mime_type: "application/pdf",
            size_bytes: 500,
            sha256: "def",
            now_ms: 11,
            body_text: None,
        })
        .unwrap();
        assert_eq!(db.search_combined_literal("manual", 10).unwrap().len(), 1);
        assert_eq!(db.search_combined_literal("capitu", 10).unwrap().len(), 1);

        // Renomear pasta atualiza relative_path e FTS5 meta.
        db.rename_user_folder("f1", "Leituras").unwrap();
        assert!(
            db.list_active_files()
                .unwrap()
                .iter()
                .any(|f| f.relative_path == "Leituras/dom.md")
        );

        // Atualizar conteúdo e renomear arquivo.
        db.update_file_content("doc-1", "machado de assis", 16, "xyz", 20)
            .unwrap();
        assert_eq!(db.search_body_literal("machado", 10).unwrap().len(), 1);
        let new_rel = db.rename_file("doc-1", "casmurro.md", 21).unwrap();
        assert_eq!(new_rel, "Leituras/casmurro.md");

        // Mover arquivo para outra pasta.
        db.move_file_to_folder("doc-1", "f2").unwrap();
        assert!(
            db.list_active_files()
                .unwrap()
                .iter()
                .any(|f| f.id == "doc-1" && f.relative_path == "Notas/casmurro.md")
        );

        // Progresso de leitura e atualização assíncrona do corpo FTS5.
        assert!(
            db.upsert_reading_progress("doc-1", 42.5, "page:10/24", 25)
                .unwrap()
        );
        // Merge LWW: timestamp mais antigo não sobrescreve progresso mais recente.
        assert!(
            !db.merge_reading_progress("doc-1", 10.0, "page:2/24", 20, "android-1")
                .unwrap()
        );
        // Merge LWW: timestamp mais recente vence e atualiza position_ref e percent.
        assert!(
            db.merge_reading_progress("doc-1", 65.0, "page:16/24", 30, "android-1")
                .unwrap()
        );
        assert!(
            db.list_active_files()
                .unwrap()
                .iter()
                .any(|f| f.id == "doc-1"
                    && (f.reading_percent - 65.0).abs() < 0.01
                    && f.reading_position_ref.as_deref() == Some("page:16/24")
                    && f.reading_updated_at_ms == Some(30))
        );
        assert!(
            db.update_file_extracted_body("doc-2", "guia rust avancado")
                .unwrap()
        );
        assert_eq!(db.search_body_literal("avancado", 10).unwrap().len(), 1);

        // soft_delete_file retorna false para ID inexistente, true para existente, e restore/purge funcionam.
        assert!(!db.soft_delete_file("nao-existe", 50).unwrap());
        assert!(db.soft_delete_file("doc-2", 50).unwrap());
        assert_eq!(db.list_trashed_files().unwrap().len(), 1);
        assert!(db.restore_file("doc-2").unwrap());
        assert!(db.purge_file("doc-2").unwrap());
        assert!(!db.purge_file("doc-2").unwrap());

        // Settings persistência em app_settings, prefix scan, batch e delete.
        db.set_setting("ui.theme", "dracula").unwrap();
        assert_eq!(
            db.get_setting("ui.theme").unwrap().as_deref(),
            Some("dracula")
        );
        db.set_settings_batch(&[
            ("note.excerpt.a".to_string(), "texto A".to_string()),
            ("note.excerpt.b".to_string(), "texto B".to_string()),
        ])
        .unwrap();
        let prefixed = db.list_settings_by_prefix("note.excerpt.").unwrap();
        assert_eq!(prefixed.len(), 2);
        assert_eq!(prefixed.get("a").map(String::as_str), Some("texto A"));
        assert_eq!(prefixed.get("b").map(String::as_str), Some("texto B"));
        db.delete_setting("note.excerpt.a").unwrap();
        assert_eq!(
            db.list_settings_by_prefix("note.excerpt.").unwrap().len(),
            1
        );
        assert!(db.list_settings_by_prefix("").is_err());

        // Soft delete da pasta cascateia para o arquivo e limpa FTS5.
        let removed = db.soft_delete_user_folder("f2", 99).unwrap();
        assert_eq!(removed, vec!["doc-1".to_string()]);
        assert!(db.list_active_files().unwrap().is_empty());
        assert!(
            db.search_combined_literal("machado", 10)
                .unwrap()
                .is_empty()
        );
        assert!(db.soft_delete_user_folder("inexistente", 100).is_err());
    }
}
