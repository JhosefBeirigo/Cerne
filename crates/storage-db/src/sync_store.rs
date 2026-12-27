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

impl StorageDb {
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

    /// Lê o cursor de sincronização (`start_page_token`) armazenado para um provedor.
    pub fn get_sync_cursor(&self, provider: &str) -> Result<Option<String>, StorageError> {
        self.conn
            .query_row(
                "SELECT cursor FROM sync_cursors WHERE provider = ?1;",
                params![provider],
                |r| r.get(0),
            )
            .optional()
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
            "INSERT INTO sync_cursors (provider, cursor, updated_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(provider) DO UPDATE SET cursor = excluded.cursor, updated_at_ms = excluded.updated_at_ms;",
            params![provider, cursor, now_ms],
        )?;
        Ok(())
    }

    /// Limpa o estado de sincronização local (cursores e fila `outbox`).
    pub fn clear_sync_state(&mut self) -> Result<(), StorageError> {
        self.ensure_writable()?;
        self.conn.execute("DELETE FROM sync_cursors;", [])?;
        self.conn.execute("DELETE FROM outbox;", [])?;
        Ok(())
    }
}
