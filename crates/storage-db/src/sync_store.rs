//! Camada de persistência da sincronização da Zona Pública (`outbox` e `sync_cursors`).

use rusqlite::{OptionalExtension, params};

use core_domain::validate_entity_id;

use crate::{StorageDb, StorageError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxItem {
    pub id: i64,
    pub op: String,
    pub file_id: Option<String>,
    pub folder_id: Option<String>,
    pub payload_json: Option<String>,
    pub attempts: i64,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSyncInfo {
    pub id: String,
    pub drive_file_id: Option<String>,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub is_deleted: bool,
}

impl StorageDb {
    /// Obtém metadados mínimos de sincronização de um arquivo (`drive_file_id`, nome, MIME, status).
    pub fn get_file_sync_info(&self, file_id: &str) -> Result<Option<FileSyncInfo>, StorageError> {
        validate_entity_id(file_id)?;
        self.conn
            .query_row(
                "SELECT id, drive_file_id, filename, mime_type, size_bytes, is_deleted FROM files WHERE id = ?1;",
                params![file_id],
                |r| {
                    Ok(FileSyncInfo {
                        id: r.get(0)?,
                        drive_file_id: r.get(1)?,
                        filename: r.get(2)?,
                        mime_type: r.get(3)?,
                        size_bytes: r.get(4)?,
                        is_deleted: r.get::<_, i64>(5)? != 0,
                    })
                },
            )
            .optional()
            .map_err(StorageError::from)
    }

    /// Vincula o `drive_file_id` retornado após upload e marca o arquivo como `SYNCED` (se ativo).
    /// Preserva `remote_sha256` anterior quando `remote_sha256` for `None`.
    pub fn mark_file_synced(
        &mut self,
        file_id: &str,
        drive_file_id: &str,
        remote_sha256: Option<&str>,
    ) -> Result<bool, StorageError> {
        self.ensure_writable()?;
        validate_entity_id(file_id)?;
        if drive_file_id.is_empty() || drive_file_id.chars().any(|c| c.is_control()) {
            return Err(StorageError::InvalidArgument("drive_file_id inválido"));
        }
        let updated = self.conn.execute(
            "UPDATE files
                SET drive_file_id = ?1,
                    remote_sha256 = COALESCE(?2, remote_sha256),
                    sync_status = 'SYNCED'
              WHERE id = ?3 AND is_deleted = 0;",
            params![drive_file_id, remote_sha256, file_id],
        )?;
        Ok(updated == 1)
    }

    /// Conta todas as operações `PENDING` na `outbox` (incluindo itens em backoff).
    pub fn count_pending_outbox(&self) -> Result<usize, StorageError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM outbox WHERE status = 'PENDING';",
            [],
            |r| r.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Enfileira uma operação de arquivo na `outbox` causal (`PENDING`).
    pub fn enqueue_outbox_file(
        &mut self,
        op: &str,
        file_id: &str,
        payload_json: Option<&str>,
        now_ms: i64,
    ) -> Result<i64, StorageError> {
        self.ensure_writable()?;
        validate_entity_id(file_id)?;
        self.conn.execute(
            "INSERT INTO outbox (op, file_id, folder_id, payload_json, status, claimed_at_ms, attempts, next_attempt_ms, created_at_ms)
             VALUES (?1, ?2, NULL, ?3, 'PENDING', NULL, 0, 0, ?4);",
            params![op, file_id, payload_json, now_ms],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Lista operações pendentes da `outbox` prontas para execução (`next_attempt_ms <= now_ms`).
    pub fn list_pending_outbox(
        &self,
        now_ms: i64,
        limit: usize,
    ) -> Result<Vec<OutboxItem>, StorageError> {
        let cap = i64::try_from(limit.min(500)).unwrap_or(500);
        let mut stmt = self.conn.prepare(
            "SELECT id, op, file_id, folder_id, payload_json, attempts, status
               FROM outbox
              WHERE status = 'PENDING' AND next_attempt_ms <= ?1
              ORDER BY id ASC
              LIMIT ?2;",
        )?;
        let rows = stmt
            .query_map(params![now_ms, cap], |r| {
                Ok(OutboxItem {
                    id: r.get(0)?,
                    op: r.get(1)?,
                    file_id: r.get(2)?,
                    folder_id: r.get(3)?,
                    payload_json: r.get(4)?,
                    attempts: r.get(5)?,
                    status: r.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Marca uma entrada da `outbox` como concluída (`DONE`).
    pub fn mark_outbox_done(&mut self, outbox_id: i64) -> Result<(), StorageError> {
        self.ensure_writable()?;
        self.conn.execute(
            "UPDATE outbox SET status = 'DONE', claimed_at_ms = NULL, last_error = NULL WHERE id = ?1;",
            params![outbox_id],
        )?;
        Ok(())
    }

    /// Registra falha em uma entrada da `outbox`, aplicando backoff exponencial ou `FAILED` após 5 tentativas.
    pub fn mark_outbox_failed(
        &mut self,
        outbox_id: i64,
        error_msg: &str,
        now_ms: i64,
    ) -> Result<(), StorageError> {
        self.ensure_writable()?;
        let attempts: Option<i64> = self
            .conn
            .query_row(
                "SELECT attempts FROM outbox WHERE id = ?1;",
                params![outbox_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(prev) = attempts else {
            return Ok(());
        };
        let next = prev.saturating_add(1);
        let status = if next >= 5 { "FAILED" } else { "PENDING" };
        let backoff_ms = 5_000i64.saturating_mul(1i64 << next.min(6));
        self.conn.execute(
            "UPDATE outbox
                SET status = ?1, claimed_at_ms = NULL, attempts = ?2, next_attempt_ms = ?3, last_error = ?4
              WHERE id = ?5;",
            params![status, next, now_ms.saturating_add(backoff_ms), error_msg, outbox_id],
        )?;
        Ok(())
    }

    /// Enfileira `UPLOAD` pendente para arquivos ativos que ainda não têm `drive_file_id` nem entrada `PENDING`.
    /// Idempotente: chamar múltiplas vezes não duplica itens na `outbox`.
    pub fn enqueue_missing_uploads(&mut self, now_ms: i64) -> Result<usize, StorageError> {
        self.ensure_writable()?;
        let inserted = self.conn.execute(
            "INSERT INTO outbox (op, file_id, folder_id, payload_json, status, claimed_at_ms, attempts, next_attempt_ms, created_at_ms)
             SELECT 'UPLOAD', f.id, NULL, NULL, 'PENDING', NULL, 0, 0, ?1
               FROM files f
              WHERE f.is_deleted = 0
                AND f.drive_file_id IS NULL
                AND NOT EXISTS (
                    SELECT 1 FROM outbox o
                     WHERE o.file_id = f.id
                       AND o.op = 'UPLOAD'
                       AND o.status IN ('PENDING', 'FAILED')
                );",
            params![now_ms],
        )?;
        Ok(inserted)
    }

    /// Lê o cursor de sincronização (`start_page_token`) armazenado para um provedor.
    pub fn get_sync_cursor(&self, provider: &str) -> Result<Option<String>, StorageError> {
        self.conn
            .query_row(
                "SELECT start_page_token FROM sync_cursors WHERE provider = ?1;",
                params![provider],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .map(Option::flatten)
            .map_err(StorageError::from)
    }

    /// Atualiza o cursor de sincronização de um provedor.
    pub fn set_sync_cursor(
        &mut self,
        provider: &str,
        cursor: &str,
        now_ms: i64,
    ) -> Result<(), StorageError> {
        self.ensure_writable()?;
        self.conn.execute(
            "INSERT INTO sync_cursors (provider, start_page_token, last_sync_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(provider) DO UPDATE SET start_page_token = excluded.start_page_token, last_sync_ms = excluded.last_sync_ms;",
            params![provider, cursor, now_ms],
        )?;
        Ok(())
    }

    /// Encontra um arquivo local vinculado ao `drive_file_id` remoto.
    pub fn find_file_id_by_drive_id(
        &self,
        drive_file_id: &str,
    ) -> Result<Option<String>, StorageError> {
        if drive_file_id.is_empty() || drive_file_id.chars().any(|c| c.is_control()) {
            return Err(StorageError::InvalidArgument("drive_file_id inválido"));
        }
        self.conn
            .query_row(
                "SELECT id FROM files WHERE drive_file_id = ?1;",
                params![drive_file_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(StorageError::from)
    }

    /// Aplica uma remoção/lixeira remota vinda de `changes.list` ao arquivo local vinculado.
    pub fn apply_remote_trash_by_drive_id(
        &mut self,
        drive_file_id: &str,
        now_ms: i64,
    ) -> Result<bool, StorageError> {
        self.ensure_writable()?;
        if drive_file_id.is_empty() || drive_file_id.chars().any(|c| c.is_control()) {
            return Err(StorageError::InvalidArgument("drive_file_id inválido"));
        }
        let row: Option<(String, String, i64)> = self
            .conn
            .query_row(
                "SELECT id, sync_status, is_deleted FROM files WHERE drive_file_id = ?1;",
                params![drive_file_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((file_id, sync_status, is_deleted)) = row else {
            return Ok(false);
        };
        if is_deleted != 0 {
            return Ok(false);
        }
        if sync_status == "PENDING_UPLOAD" || sync_status == "CONFLICT" {
            self.conn.execute(
                "UPDATE files SET sync_status = 'CONFLICT' WHERE id = ?1;",
                params![file_id],
            )?;
            return Ok(true);
        }
        self.soft_delete_file(&file_id, now_ms)
    }

    /// Reconcilia metadados remotos (`sha256`, `mtime`, `size`) vindos de `changes.list`.
    /// Retorna `Ok(Some(is_conflict))` se o arquivo local existir e tiver sido atualizado.
    /// Usa apenas valores válidos da constraint CHECK (`SYNCED`, `PENDING_DOWNLOAD`, `CONFLICT`).
    pub fn apply_remote_metadata_by_drive_id(
        &mut self,
        drive_file_id: &str,
        remote_sha256: Option<&str>,
        remote_size: Option<i64>,
        remote_mtime_ms: Option<i64>,
    ) -> Result<Option<bool>, StorageError> {
        self.ensure_writable()?;
        if drive_file_id.is_empty() || drive_file_id.chars().any(|c| c.is_control()) {
            return Err(StorageError::InvalidArgument("drive_file_id inválido"));
        }
        if remote_size.is_some_and(|s| s < 0) || remote_mtime_ms.is_some_and(|m| m < 0) {
            return Err(StorageError::InvalidArgument("metadado remoto inválido"));
        }
        let row: Option<(String, Option<String>, String, i64)> = self
            .conn
            .query_row(
                "SELECT id, local_sha256, sync_status, is_deleted
                   FROM files
                  WHERE drive_file_id = ?1;",
                params![drive_file_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((file_id, local_sha, sync_status, is_deleted)) = row else {
            return Ok(None);
        };
        if is_deleted != 0 {
            return Ok(None);
        }
        let hash_differs = match (local_sha.as_deref(), remote_sha256) {
            (Some(l), Some(r)) if !l.is_empty() && !r.is_empty() => !l.eq_ignore_ascii_case(r),
            _ => false,
        };
        let is_conflict =
            hash_differs && (sync_status == "PENDING_UPLOAD" || sync_status == "CONFLICT");
        let next_status = if is_conflict {
            "CONFLICT"
        } else if hash_differs {
            "PENDING_DOWNLOAD"
        } else if sync_status == "CONFLICT" {
            "CONFLICT"
        } else {
            "SYNCED"
        };
        // Nunca sobrescreve `size_bytes` local antes do download efetivo do blob remoto.
        self.conn.execute(
            "UPDATE files
                SET remote_sha256 = COALESCE(?1, remote_sha256),
                    remote_mtime_ms = COALESCE(?2, remote_mtime_ms),
                    sync_status = ?3
              WHERE id = ?4;",
            params![remote_sha256, remote_mtime_ms, next_status, file_id],
        )?;
        Ok(Some(is_conflict))
    }

    /// Limpa o estado de sincronização local (cursores e fila `outbox`).
    pub fn clear_sync_state(&mut self) -> Result<(), StorageError> {
        self.ensure_writable()?;
        self.conn.execute("DELETE FROM sync_cursors;", [])?;
        self.conn.execute("DELETE FROM outbox;", [])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewLocalFile;

    #[test]
    fn sync_cursors_and_outbox_roundtrip() {
        let mut db = StorageDb::open_in_memory().unwrap();
        assert_eq!(db.get_sync_cursor("gdrive").unwrap(), None);
        db.set_sync_cursor("gdrive", "tok-1", 1000).unwrap();
        assert_eq!(
            db.get_sync_cursor("gdrive").unwrap().as_deref(),
            Some("tok-1")
        );
        db.set_sync_cursor("gdrive", "tok-2", 2000).unwrap();
        assert_eq!(
            db.get_sync_cursor("gdrive").unwrap().as_deref(),
            Some("tok-2")
        );

        db.insert_local_file(&NewLocalFile {
            id: "doc-1",
            parent_folder_id: None,
            relative_path: "nota.md",
            filename: "nota.md",
            extension: "md",
            mime_type: "text/markdown",
            size_bytes: 5,
            sha256: "abc",
            now_ms: 1000,
            body_text: Some("hello"),
        })
        .unwrap();
        let oid = db
            .enqueue_outbox_file("UPLOAD", "doc-1", None, 1000)
            .unwrap();
        let pending = db.list_pending_outbox(1000, 10).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, oid);

        db.mark_outbox_failed(oid, "timeout", 1000).unwrap();
        assert!(db.list_pending_outbox(1000, 10).unwrap().is_empty());
        assert_eq!(db.list_pending_outbox(20_000, 10).unwrap().len(), 1);

        db.mark_outbox_done(oid).unwrap();
        assert!(db.list_pending_outbox(99_999, 10).unwrap().is_empty());
        assert_eq!(db.count_pending_outbox().unwrap(), 0);

        let info = db.get_file_sync_info("doc-1").unwrap().unwrap();
        assert_eq!(info.drive_file_id, None);
        assert!(
            db.mark_file_synced("doc-1", "drv-123", Some("sha-r1"))
                .unwrap()
        );
        assert!(db.mark_file_synced("doc-1", "drv-123", None).unwrap());
        let info2 = db.get_file_sync_info("doc-1").unwrap().unwrap();
        assert_eq!(info2.drive_file_id.as_deref(), Some("drv-123"));

        // Caso 1: arquivo local limpo (`SYNCED`) com hash remoto diferente -> `PENDING_DOWNLOAD` (nunca altera size_bytes).
        let upd = db
            .apply_remote_metadata_by_drive_id(
                "drv-123",
                Some("sha-remote-v1"),
                Some(999),
                Some(4000),
            )
            .unwrap();
        assert_eq!(upd, Some(false));
        let info_after_upd = db.get_file_sync_info("doc-1").unwrap().unwrap();
        assert_eq!(info_after_upd.size_bytes, 5);

        // Caso 2: conflito remoto quando local está pendente de upload e sha256 remoto difere.
        db.conn
            .execute(
                "UPDATE files SET sync_status = 'PENDING_UPLOAD' WHERE id = 'doc-1';",
                [],
            )
            .unwrap();
        let conflict = db
            .apply_remote_metadata_by_drive_id(
                "drv-123",
                Some("sha-remote-new"),
                Some(99),
                Some(5000),
            )
            .unwrap();
        assert_eq!(conflict, Some(true));

        // Caso 3: trash remoto em arquivo em CONFLICT preserva o arquivo ativo.
        assert!(db.apply_remote_trash_by_drive_id("drv-123", 5500).unwrap());
        assert!(db.has_active_file("doc-1").unwrap());

        // Caso 4: segunda atualização remota com arquivo já em CONFLICT mantém CONFLICT.
        let conflict2 = db
            .apply_remote_metadata_by_drive_id(
                "drv-123",
                Some("sha-remote-v3"),
                Some(120),
                Some(5600),
            )
            .unwrap();
        assert_eq!(conflict2, Some(true));

        // Caso 5: remoção remota em arquivo limpo move para Lixeira local.
        db.conn
            .execute(
                "UPDATE files SET sync_status = 'SYNCED' WHERE id = 'doc-1';",
                [],
            )
            .unwrap();
        assert!(db.apply_remote_trash_by_drive_id("drv-123", 6000).unwrap());
        assert!(!db.has_active_file("doc-1").unwrap());

        db.clear_sync_state().unwrap();
        assert_eq!(db.get_sync_cursor("gdrive").unwrap(), None);

        // Teste de idempotência de enqueue_missing_uploads: reativa arquivo sem drive_file_id.
        db.conn
            .execute(
                "UPDATE files SET is_deleted = 0, deleted_at_ms = NULL, drive_file_id = NULL WHERE id = 'doc-1';",
                [],
            )
            .unwrap();
        assert_eq!(db.enqueue_missing_uploads(7000).unwrap(), 1);
        assert_eq!(db.enqueue_missing_uploads(7001).unwrap(), 0);
        // Se o item atingir FAILED após 5 tentativas, não deve voltar automaticamente em loop.
        db.conn
            .execute(
                "UPDATE outbox SET status = 'FAILED' WHERE file_id = 'doc-1' AND op = 'UPLOAD';",
                [],
            )
            .unwrap();
        assert_eq!(db.enqueue_missing_uploads(7002).unwrap(), 0);
    }
}
