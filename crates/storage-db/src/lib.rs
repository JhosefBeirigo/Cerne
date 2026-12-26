//! Camada de persistência local da Zona Pública (`library.db`, SQLite *bundled* WAL + FTS5).
//!
//! Invariante: nenhum dado do Cofre (nomes, hashes, progresso, blobs) pode ser gravado aqui.

use std::fmt;
use std::path::Path;

use core_domain::validate_logical_path;
use rusqlite::{Connection, OptionalExtension, params};

/// Pragmas obrigatórios na criação do banco `library.db`.
/// `auto_vacuum = INCREMENTAL` DEVE preceder `journal_mode = WAL`.
pub const INIT_PRAGMAS: &[&str] = &[
    "PRAGMA auto_vacuum = INCREMENTAL;",
    "PRAGMA journal_mode = WAL;",
    "PRAGMA foreign_keys = ON;",
    "PRAGMA busy_timeout = 5000;",
    "PRAGMA synchronous = NORMAL;",
];

/// Versão atual do schema (`PRAGMA user_version`).
pub const SCHEMA_VERSION: u32 = 1;

const MIGRATION_001: &str = include_str!("../migrations/001_init.sql");

#[derive(Debug)]
pub enum StorageError {
    Sqlite(rusqlite::Error),
    FutureSchema { found: u32, supported: u32 },
    InvalidPath(core_domain::PathValidationError),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "erro SQLite: {e}"),
            Self::FutureSchema { found, supported } => write!(
                f,
                "schema futuro (user_version={found}, suportado={supported})"
            ),
            Self::InvalidPath(e) => write!(f, "caminho inválido: {e}"),
        }
    }
}

impl std::error::Error for StorageError {}

impl From<rusqlite::Error> for StorageError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

impl From<core_domain::PathValidationError> for StorageError {
    fn from(err: core_domain::PathValidationError) -> Self {
        Self::InvalidPath(err)
    }
}

/// Resultado mínimo de uma busca FTS5 na Zona Pública.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub file_id: String,
    pub relative_path: String,
    pub filename: String,
    pub snippet: String,
}

/// Job reclamado atomicamente da `index_queue`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedIndexJob {
    pub file_id: String,
    pub content_sha256: String,
    pub claimed_at_ms: i64,
}

/// Wrapper fino sobre `rusqlite::Connection` garantindo ordem de pragmas e migrações.
pub struct StorageDb {
    conn: Connection,
}

impl StorageDb {
    /// Abre (ou cria) um banco em disco aplicando `auto_vacuum = INCREMENTAL` antes de `WAL`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let conn = Connection::open(path)?;
        Self::initialize(conn)
    }

    /// Abre um banco em memória (útil para testes unitários rápidos).
    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        Self::initialize(conn)
    }

    fn initialize(conn: Connection) -> Result<Self, StorageError> {
        let current_version: u32 =
            conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
        if current_version > SCHEMA_VERSION {
            return Err(StorageError::FutureSchema {
                found: current_version,
                supported: SCHEMA_VERSION,
            });
        }

        // Ordem obrigatória: auto_vacuum = INCREMENTAL antes de journal_mode = WAL.
        if current_version == 0 {
            conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL;")?;
        }
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;
             PRAGMA synchronous = NORMAL;",
        )?;

        if current_version == 0 {
            let tx = conn.unchecked_transaction()?;
            tx.execute_batch(MIGRATION_001)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
        }

        Ok(Self { conn })
    }

    /// Acesso somente-leitura/direto à conexão para testes e repositórios de domínio.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Retorna o valor atual de `PRAGMA user_version`.
    pub fn user_version(&self) -> Result<u32, StorageError> {
        Ok(self.conn.query_row("PRAGMA user_version;", [], |r| r.get(0))?)
    }

    /// Retorna o valor atual de `PRAGMA auto_vacuum` (`2` = `INCREMENTAL`).
    pub fn auto_vacuum(&self) -> Result<i64, StorageError> {
        Ok(self.conn.query_row("PRAGMA auto_vacuum;", [], |r| r.get(0))?)
    }

    /// Atualiza `files_fts_meta` e `files_fts_body` na mesma transação usando `rowid = files.seq`.
    pub fn upsert_fts(
        &mut self,
        file_seq: i64,
        filename: &str,
        relative_path: &str,
        extracted_text: &str,
    ) -> Result<(), StorageError> {
        validate_logical_path(relative_path)?;
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM files_fts_meta WHERE rowid = ?1;", params![file_seq])?;
        tx.execute(
            "INSERT INTO files_fts_meta (rowid, filename, relative_path) VALUES (?1, ?2, ?3);",
            params![file_seq, filename, relative_path],
        )?;
        tx.execute("DELETE FROM files_fts_body WHERE rowid = ?1;", params![file_seq])?;
        tx.execute(
            "INSERT INTO files_fts_body (rowid, extracted_text) VALUES (?1, ?2);",
            params![file_seq, extracted_text],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Busca full-text insensível a acentos (`unicode61 remove_diacritics 2`) apenas em itens ativos.
    pub fn search_body(&self, match_query: &str, limit: usize) -> Result<Vec<SearchHit>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT f.id, f.relative_path, f.filename,
                    snippet(files_fts_body, 0, '[', ']', '…', 12) AS snip
               FROM files_fts_body b
               JOIN files f ON f.seq = b.rowid
              WHERE files_fts_body MATCH ?1
                AND f.is_deleted = 0
              ORDER BY bm25(files_fts_body)
              LIMIT ?2;",
        )?;
        let rows = stmt.query_map(params![match_query, limit as i64], |row| {
            Ok(SearchHit {
                file_id: row.get(0)?,
                relative_path: row.get(1)?,
                filename: row.get(2)?,
                snippet: row.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Executa `merge` incremental nas duas tabelas FTS5 (usa coluna `rank`).
    pub fn merge_fts_segments(&self, pages: i64) -> Result<(), StorageError> {
        self.conn.execute(
            "INSERT INTO files_fts_meta(files_fts_meta, rank) VALUES('merge', ?1);",
            params![pages],
        )?;
        self.conn.execute(
            "INSERT INTO files_fts_body(files_fts_body, rank) VALUES('merge', ?1);",
            params![pages],
        )?;
        Ok(())
    }

    /// Claim atômico do próximo item elegível da `index_queue` (`is_deleted=0 AND is_downloaded=1`).
    pub fn claim_next_index_job(&self, now_ms: i64) -> Result<Option<ClaimedIndexJob>, StorageError> {
        self.conn
            .query_row(
                "UPDATE index_queue
                    SET status = 'INDEXING', claimed_at_ms = ?1
                  WHERE file_id = (
                        SELECT q.file_id
                          FROM index_queue q
                          JOIN files f ON f.id = q.file_id
                         WHERE q.status = 'PENDING'
                           AND q.retry_after_ms <= ?1
                           AND f.is_deleted = 0
                           AND f.is_downloaded = 1
                         ORDER BY q.retry_after_ms, q.updated_at_ms
                         LIMIT 1
                  )
              RETURNING file_id, content_sha256, claimed_at_ms;",
                params![now_ms],
                |row| {
                    Ok(ClaimedIndexJob {
                        file_id: row.get(0)?,
                        content_sha256: row.get(1)?,
                        claimed_at_ms: row.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_db_path(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("cerne_test_{label}_{nanos}.db"))
    }

    #[test]
    fn file_backed_db_sets_incremental_auto_vacuum_and_wal() {
        let path = unique_temp_db_path("pragmas");
        {
            let db = StorageDb::open(&path).expect("abrir banco");
            assert_eq!(db.user_version().unwrap(), SCHEMA_VERSION);
            assert_eq!(db.auto_vacuum().unwrap(), 2, "esperado INCREMENTAL (2)");
            let journal: String = db
                .conn()
                .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
                .unwrap();
            assert_eq!(journal.to_lowercase(), "wal");
        }
        // Reabrir deve ser idempotente.
        {
            let db = StorageDb::open(&path).expect("reabrir banco");
            assert_eq!(db.user_version().unwrap(), SCHEMA_VERSION);
            assert_eq!(db.auto_vacuum().unwrap(), 2);
        }
        for suffix in ["", "-wal", "-shm"] {
            let p = format!("{}{suffix}", path.display());
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn fts5_diacritic_insensitive_search_and_merge() {
        let mut db = StorageDb::open_in_memory().unwrap();
        db.conn()
            .execute(
                "INSERT INTO files (id, relative_path, filename, extension, mime_type, size_bytes)
                 VALUES ('u1', 'Notas/educacao.md', 'educacao.md', 'md', 'text/markdown', 120);",
                [],
            )
            .unwrap();
        let seq: i64 = db
            .conn()
            .query_row("SELECT seq FROM files WHERE id = 'u1';", [], |r| r.get(0))
            .unwrap();

        db.upsert_fts(
            seq,
            "educacao.md",
            "Notas/educacao.md",
            "A Educação brasileira e a ação comunitária exigem atenção.",
        )
        .unwrap();

        let hits = db.search_body("educacao AND acao", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].file_id, "u1");
        assert!(hits[0].snippet.contains("[Educação]") || hits[0].snippet.contains("[ação]"));

        db.merge_fts_segments(16).unwrap();
    }

    #[test]
    fn outbox_check_enforces_mutual_exclusivity_and_untrash_folder() {
        let db = StorageDb::open_in_memory().unwrap();
        db.conn()
            .execute(
                "INSERT INTO files (id, relative_path, filename, extension, mime_type, size_bytes)
                 VALUES ('f1', 'Notas/a.md', 'a.md', 'md', 'text/markdown', 10);",
                [],
            )
            .unwrap();

        // Casos válidos
        db.conn()
            .execute(
                "INSERT INTO outbox (op, file_id, folder_id, status, created_at_ms)
                 VALUES ('UPLOAD_READING_STATE', NULL, NULL, 'PENDING', 1);",
                [],
            )
            .unwrap();
        db.conn()
            .execute(
                "INSERT INTO outbox (op, file_id, folder_id, status, created_at_ms)
                 VALUES ('UNTRASH_FOLDER', NULL, 'dir1', 'PENDING', 2);",
                [],
            )
            .unwrap();

        // Casos inválidos (file_id e folder_id não exclusivos)
        for (op, fid, dir) in [
            ("UPLOAD_READING_STATE", Some("f1"), None),
            ("CREATE_FOLDER", Some("f1"), Some("dir1")),
            ("UPLOAD", Some("f1"), Some("dir1")),
            ("UNTRASH_FOLDER", Some("f1"), None),
        ] {
            let err = db.conn().execute(
                "INSERT INTO outbox (op, file_id, folder_id, status, created_at_ms)
                 VALUES (?1, ?2, ?3, 'PENDING', 3);",
                params![op, fid, dir],
            );
            assert!(err.is_err(), "esperava erro CHECK para {op}");
        }
    }

    #[test]
    fn drive_folders_cascade_and_claim_filters_deleted_or_evicted() {
        let db = StorageDb::open_in_memory().unwrap();
        db.conn()
            .execute_batch(
                "INSERT INTO drive_folders VALUES ('local_tmp:1', NULL, 'A', 'A', 'USER', 1, 0);
                 INSERT INTO drive_folders VALUES ('local_tmp:2', 'local_tmp:1', 'B', 'A/B', 'USER', 2, 0);
                 INSERT INTO files (id, parent_folder_id, relative_path, filename, extension, mime_type, size_bytes, is_downloaded, is_deleted)
                 VALUES ('evicted', 'local_tmp:2', 'A/B/e.pdf', 'e.pdf', 'pdf', 'application/pdf', 100, 0, 0);
                 INSERT INTO files (id, parent_folder_id, relative_path, filename, extension, mime_type, size_bytes, is_downloaded, is_deleted, deleted_at_ms)
                 VALUES ('deleted', 'local_tmp:2', 'A/B/d.md', 'd.md', 'md', 'text/markdown', 10, 1, 1, 50);
                 INSERT INTO files (id, parent_folder_id, relative_path, filename, extension, mime_type, size_bytes, is_downloaded, is_deleted)
                 VALUES ('active', 'local_tmp:2', 'A/B/a.md', 'a.md', 'md', 'text/markdown', 20, 1, 0);
                 INSERT INTO index_queue (file_id, content_sha256, status, updated_at_ms) VALUES
                   ('evicted', 'h1', 'PENDING', 1),
                   ('deleted', 'h2', 'PENDING', 2),
                   ('active',  'h3', 'PENDING', 3);",
            )
            .unwrap();

        db.conn()
            .execute(
                "UPDATE drive_folders SET drive_folder_id = 'real_1' WHERE drive_folder_id = 'local_tmp:1';",
                [],
            )
            .unwrap();
        let updated_parent: String = db
            .conn()
            .query_row(
                "SELECT parent_drive_id FROM drive_folders WHERE drive_folder_id = 'local_tmp:2';",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(updated_parent, "real_1");

        let job = db.claim_next_index_job(100).unwrap().unwrap();
        assert_eq!(job.file_id, "active");
        assert!(db.claim_next_index_job(100).unwrap().is_none());
    }
}
