//! Camada de persistência local da Zona Pública (`library.db`, SQLite *bundled* WAL + FTS5).
//!
//! Invariante: nenhum dado do Cofre (nomes, hashes, progresso, blobs) pode ser gravado aqui.

use std::fmt;
use std::io::ErrorKind;
use std::path::Path;

use core_domain::validate_logical_path;
use rusqlite::{
    Connection, DatabaseName, OpenFlags, OptionalExtension, TransactionBehavior, params,
};

pub mod library;
pub mod sync_store;
pub use library::{DuplicateFileItem, DuplicateGroup, FileRecord, FolderRecord, NewLocalFile};
pub use sync_store::{FileSyncInfo, OutboxItem};

/// Versão atual do schema (`PRAGMA user_version`).
pub const SCHEMA_VERSION: u32 = 1;

/// Teto padrão de texto extraído indexado por arquivo (2 MiB).
pub const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;

/// Teto rígido de sanidade mesmo que `app_settings['indexing.max_text_bytes']` seja elevado.
pub const MAX_HARD_TEXT_BYTES: usize = 16 * 1024 * 1024;

/// Teto absoluto de resultados retornados por uma consulta de busca.
pub const MAX_SEARCH_LIMIT: usize = 500;

/// Tamanho máximo permitido para a query FTS5.
pub const MAX_QUERY_BYTES: usize = 512;

/// Número máximo de tentativas de indexação antes de promover a `FAILED`.
pub const MAX_INDEX_ATTEMPTS: i64 = 5;

/// Marcadores de destaque no `snippet()` (NUL/STX/ETX literais são removidos na ingestão).
pub const SNIPPET_OPEN_MARK: &str = "\u{0002}";
pub const SNIPPET_CLOSE_MARK: &str = "\u{0003}";

const MIGRATION_001: &str = include_str!("../migrations/001_init.sql");
const SAFETY_PRAGMAS_SQL: &str = if cfg!(target_os = "android") {
    "PRAGMA busy_timeout = 5000;
     PRAGMA trusted_schema = OFF;
     PRAGMA temp_store = MEMORY;"
} else {
    "PRAGMA busy_timeout = 5000;
     PRAGMA trusted_schema = OFF;"
};
const RUNTIME_PRAGMAS_SQL: &str = "PRAGMA foreign_keys = ON;
                                   PRAGMA synchronous = NORMAL;
                                   PRAGMA wal_autocheckpoint = 1000;";

#[derive(Debug)]
pub enum StorageError {
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
    InvalidPath(core_domain::PathValidationError),
    NonUtf8Path,
    InvalidQuery,
    InvalidArgument(&'static str),
    FileNotFoundOrDeleted(i64),
    TextTooLarge { len: usize, max: usize },
    StaleIndexClaim,
    ReadOnly,
    ReadOnlyFutureSchema { version: u32 },
    PendingSidecarInReadOnlyDir,
    InvariantViolation(&'static str),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "erro SQLite: {e}"),
            Self::Io(e) => write!(f, "erro de I/O: {e}"),
            Self::InvalidPath(e) => write!(f, "caminho inválido: {e}"),
            Self::NonUtf8Path => write!(f, "caminho do banco não é UTF-8 válido"),
            Self::InvalidQuery => write!(f, "consulta de busca vazia ou inválida"),
            Self::InvalidArgument(msg) => write!(f, "argumento inválido: {msg}"),
            Self::FileNotFoundOrDeleted(seq) => {
                write!(f, "arquivo ativo não encontrado para seq={seq}")
            }
            Self::TextTooLarge { len, max } => {
                write!(f, "texto extraído ({len} B) excede o teto ({max} B)")
            }
            Self::StaleIndexClaim => write!(f, "claim de indexação expirado ou substituído"),
            Self::ReadOnly => write!(f, "banco aberto em modo somente-leitura"),
            Self::ReadOnlyFutureSchema { version } => write!(
                f,
                "banco aberto em modo somente-leitura (schema futuro user_version={version})"
            ),
            Self::PendingSidecarInReadOnlyDir => {
                write!(
                    f,
                    "arquivo -wal/-journal pendente em diretório somente-leitura"
                )
            }
            Self::InvariantViolation(msg) => write!(f, "invariante violada: {msg}"),
        }
    }
}

impl std::error::Error for StorageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(e) => Some(e),
            Self::Io(e) => Some(e),
            Self::InvalidPath(e) => Some(e),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for StorageError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

impl From<std::io::Error> for StorageError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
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
    pub attempts: i64,
}

/// Wrapper sobre `rusqlite::Connection` garantindo ordem de pragmas, migrações e compatibilidade futura.
pub struct StorageDb {
    conn: Connection,
    read_only: bool,
    read_only_future_schema: bool,
    schema_version: u32,
}

impl StorageDb {
    /// Abre (ou cria) um banco em disco sem TOCTOU de `path.exists()`.
    ///
    /// - Tenta sondar `PRAGMA user_version` em modo `SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NOFOLLOW`.
    /// - Em diretório somente-leitura (`ReadOnly` ao abrir `-shm`), checa ausência de `-wal` com
    ///   `symlink_metadata` (fail-closed) e abre via URI percent-encoded `immutable=1`.
    /// - Se `user_version > SCHEMA_VERSION`, mantém a conexão em somente-leitura (`query_only = ON`).
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = path.as_ref();
        if path.as_os_str().is_empty() {
            return Err(StorageError::InvalidArgument(
                "caminho do banco não pode ser vazio",
            ));
        }
        if path == Path::new(":memory:") {
            return Err(StorageError::InvalidArgument(
                "use StorageDb::open_in_memory() para banco em memória",
            ));
        }
        // No Android 14+/One UI, SQLITE_OPEN_NOFOLLOW falha com SQLITE_CANTOPEN sobre
        // o bind-mount /data/user/0, disparando incorretamente o fallback read-only
        // quando há um -wal normal. Validamos o arquivo com symlink_metadata antes de abrir.
        #[cfg(target_os = "android")]
        {
            match std::fs::symlink_metadata(path) {
                Ok(meta) if !meta.is_file() => {
                    return Err(StorageError::InvariantViolation(
                        "caminho do banco não é um arquivo regular",
                    ));
                }
                Ok(_) => {}
                Err(io_err) if io_err.kind() == ErrorKind::NotFound => {}
                Err(io_err) => return Err(StorageError::Io(io_err)),
            }
            let conn = Connection::open(path)?;
            Self::initialize(conn, true)
        }
        #[cfg(not(target_os = "android"))]
        {
            Self::open_non_android(path)
        }
    }

    #[cfg(not(target_os = "android"))]
    fn open_non_android(path: &Path) -> Result<Self, StorageError> {
        #[cfg(unix)]
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty()
                && std::fs::metadata(parent).is_ok_and(|m| m.permissions().readonly())
                && std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
            {
                return Self::open_immutable_if_clean(path);
            }
        }
        let ro_flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        match Connection::open_with_flags(path, ro_flags) {
            Ok(probe) => {
                probe.execute_batch(SAFETY_PRAGMAS_SQL)?;
                match probe.query_row("PRAGMA user_version;", [], |row| row.get::<_, u32>(0)) {
                    Ok(found_version) if found_version > SCHEMA_VERSION => {
                        probe.execute_batch("PRAGMA query_only = ON;")?;
                        return Ok(Self {
                            conn: probe,
                            read_only: true,
                            read_only_future_schema: true,
                            schema_version: found_version,
                        });
                    }
                    Ok(_) => drop(probe),
                    Err(e) if is_readonly_error(&e) || is_cantopen(&e) => {
                        drop(probe);
                        return Self::open_immutable_if_clean(path);
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            Err(e) if is_cantopen(&e) => match std::fs::symlink_metadata(path) {
                Ok(meta) if meta.is_file() => return Self::open_immutable_if_clean(path),
                Ok(_) => {
                    return Err(StorageError::InvariantViolation(
                        "caminho do banco não é um arquivo regular",
                    ));
                }
                Err(io_err) if io_err.kind() == ErrorKind::NotFound => {}
                Err(io_err) => return Err(StorageError::Io(io_err)),
            },
            Err(e) if is_readonly_error(&e) => {
                return Self::open_immutable_if_clean(path);
            }
            Err(e) => return Err(e.into()),
        }

        #[cfg(unix)]
        let rw_flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        #[cfg(not(unix))]
        let rw_flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        // Em Unix, pré-cria arquivo novo com 0o600 via create_new (sem janela umask 0644 nem chmod por caminho).
        let mut created_new_file = false;
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
            {
                Ok(_) => created_new_file = true,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e)
                    if e.kind() == ErrorKind::PermissionDenied
                        || e.kind() == ErrorKind::ReadOnlyFilesystem =>
                {
                    if std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
                        return Self::open_immutable_if_clean(path);
                    }
                    return Err(StorageError::Io(e));
                }
                Err(e) => return Err(StorageError::Io(e)),
            }
        }
        let init_result = (|| -> Result<Self, StorageError> {
            let conn = match Connection::open_with_flags(path, rw_flags) {
                Ok(c) => c,
                Err(e) if cfg!(target_os = "android") => {
                    // Android 14+ / One UI: se OpenFlags custom falhar por SELinux/VFS,
                    // valida que não é symlink e abre com flags padrão.
                    if let Ok(meta) = std::fs::symlink_metadata(path) {
                        if !meta.is_file() {
                            return Err(e.into());
                        }
                    }
                    Connection::open(path)?
                }
                Err(e) => return Err(e.into()),
            };
            if conn.is_readonly(DatabaseName::Main)? {
                conn.execute_batch(SAFETY_PRAGMAS_SQL)?;
                conn.execute_batch("PRAGMA query_only = ON;")?;
                let found_version: u32 =
                    conn.query_row("PRAGMA user_version;", [], |r| r.get(0))?;
                if found_version == 0 {
                    return Err(StorageError::InvariantViolation(
                        "banco somente-leitura não inicializado (user_version=0)",
                    ));
                }
                return Ok(Self {
                    conn,
                    read_only: true,
                    read_only_future_schema: found_version > SCHEMA_VERSION,
                    schema_version: found_version,
                });
            }
            Self::initialize(conn, true)
        })();
        if init_result.is_err() && created_new_file {
            let _ = std::fs::remove_file(path);
        }
        init_result
    }

    fn ensure_no_pending_sidecar(path: &Path, suffix: &str) -> Result<(), StorageError> {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        match std::fs::symlink_metadata(Path::new(&sidecar)) {
            Ok(meta) if meta.is_file() && meta.len() == 0 => Ok(()),
            Ok(_) => Err(StorageError::PendingSidecarInReadOnlyDir),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(StorageError::Io(e)),
        }
    }

    fn open_immutable_if_clean(path: &Path) -> Result<Self, StorageError> {
        Self::ensure_no_pending_sidecar(path, "-wal")?;
        Self::ensure_no_pending_sidecar(path, "-journal")?;

        let path_str = path.to_str().ok_or(StorageError::NonUtf8Path)?;
        let encoded = percent_encode_sqlite_uri_path(path_str);
        let uri = format!("file:{encoded}?mode=ro&immutable=1");
        let conn = Connection::open_with_flags(
            uri,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        conn.execute_batch(SAFETY_PRAGMAS_SQL)?;
        conn.execute_batch("PRAGMA query_only = ON;")?;
        let found_version: u32 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
        if found_version == 0 {
            return Err(StorageError::InvariantViolation(
                "banco somente-leitura não inicializado (user_version=0)",
            ));
        }
        Ok(Self {
            conn,
            read_only: true,
            read_only_future_schema: found_version > SCHEMA_VERSION,
            schema_version: found_version,
        })
    }

    /// Abre um banco em memória (útil para testes unitários rápidos).
    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        Self::initialize(conn, false)
    }

    fn initialize(mut conn: Connection, expect_file_backed: bool) -> Result<Self, StorageError> {
        conn.execute_batch(SAFETY_PRAGMAS_SQL)?;

        let current_version: u32 = conn.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
        if current_version > SCHEMA_VERSION {
            conn.execute_batch("PRAGMA query_only = ON;")?;
            return Ok(Self {
                conn,
                read_only: true,
                read_only_future_schema: true,
                schema_version: current_version,
            });
        }

        if current_version == 0 {
            // Ordem obrigatória: auto_vacuum = INCREMENTAL antes de journal_mode = WAL.
            // Verifica ANTES de mutar journal_mode em disco.
            conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL;")?;
            if expect_file_backed {
                let av: i64 = conn.query_row("PRAGMA auto_vacuum;", [], |row| row.get(0))?;
                if av != 2 {
                    return Err(StorageError::InvariantViolation(
                        "auto_vacuum deveria ser INCREMENTAL (2)",
                    ));
                }
            }
        }
        let current_journal: String =
            conn.query_row("PRAGMA journal_mode;", [], |row| row.get(0))?;
        let journal_mode = if !current_journal.eq_ignore_ascii_case("wal") {
            conn.query_row("PRAGMA journal_mode = WAL;", [], |row| row.get(0))?
        } else {
            current_journal
        };
        conn.execute_batch(RUNTIME_PRAGMAS_SQL)?;

        if expect_file_backed && !journal_mode.eq_ignore_ascii_case("wal") {
            return Err(StorageError::InvariantViolation(
                "journal_mode deveria ser WAL em banco em disco",
            ));
        }

        // Usa transação IMMEDIATE somente quando precisa migrar (ou reconfirmar v0).
        if current_version == 0 {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let tx_version: u32 = tx.query_row("PRAGMA user_version;", [], |row| row.get(0))?;
            if tx_version > SCHEMA_VERSION {
                drop(tx);
                conn.execute_batch("PRAGMA query_only = ON;")?;
                return Ok(Self {
                    conn,
                    read_only: true,
                    read_only_future_schema: true,
                    schema_version: tx_version,
                });
            }
            if tx_version == 0 {
                tx.execute_batch(MIGRATION_001)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            tx.commit()?;
        }

        Ok(Self {
            conn,
            read_only: false,
            read_only_future_schema: false,
            schema_version: SCHEMA_VERSION,
        })
    }

    fn ensure_writable(&self) -> Result<(), StorageError> {
        if self.read_only_future_schema {
            return Err(StorageError::ReadOnlyFutureSchema {
                version: self.schema_version,
            });
        }
        if self.read_only {
            return Err(StorageError::ReadOnly);
        }
        Ok(())
    }

    /// Indica se o banco foi aberto em modo somente-leitura (ex.: diretório RO ou schema futuro).
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Indica se o banco foi aberto em modo somente-leitura por ter `user_version` futuro.
    pub fn is_read_only_future_schema(&self) -> bool {
        self.read_only_future_schema
    }

    #[cfg(test)]
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Retorna o valor atual de `PRAGMA user_version`.
    pub fn user_version(&self) -> Result<u32, StorageError> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))?)
    }

    /// Retorna o valor atual de `PRAGMA auto_vacuum` (`2` = `INCREMENTAL`).
    pub fn auto_vacuum(&self) -> Result<i64, StorageError> {
        Ok(self
            .conn
            .query_row("PRAGMA auto_vacuum;", [], |r| r.get(0))?)
    }

    /// Atualiza apenas `files_fts_meta` lendo `filename`/`relative_path` de `files` como fonte única.
    pub fn sync_fts_meta(&mut self, file_seq: i64) -> Result<(), StorageError> {
        self.ensure_writable()?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<(String, String)> = tx
            .query_row(
                "SELECT filename, relative_path FROM files WHERE seq = ?1 AND is_deleted = 0;",
                params![file_seq],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (filename, relative_path) = row.ok_or(StorageError::FileNotFoundOrDeleted(file_seq))?;
        validate_logical_path(&relative_path)?;
        let expected_basename = relative_path.rsplit('/').next().unwrap_or(&relative_path);
        if filename != expected_basename {
            return Err(StorageError::InvariantViolation(
                "filename diverge do basename de relative_path",
            ));
        }

        tx.execute(
            "DELETE FROM files_fts_meta WHERE rowid = ?1;",
            params![file_seq],
        )?;
        tx.execute(
            "INSERT INTO files_fts_meta (rowid, filename, relative_path) VALUES (?1, ?2, ?3);",
            params![file_seq, filename, relative_path],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn read_max_text_bytes(conn: &Connection) -> Result<usize, StorageError> {
        let val: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'indexing.max_text_bytes';",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match val {
            None => Ok(MAX_TEXT_BYTES),
            Some(s) => {
                if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(StorageError::InvalidArgument(
                        "indexing.max_text_bytes inválido",
                    ));
                }
                let n = s.parse::<usize>().map_err(|_| {
                    StorageError::InvalidArgument("indexing.max_text_bytes inválido")
                })?;
                if n == 0 || n > MAX_HARD_TEXT_BYTES {
                    return Err(StorageError::InvalidArgument(
                        "indexing.max_text_bytes fora da faixa permitida",
                    ));
                }
                Ok(n)
            }
        }
    }

    /// Conclui um job de indexação com cerca otimista em `index_queue` e validação completa em `files`
    /// **antes** de gravar `files_fts_body`.
    pub fn complete_index_job(
        &mut self,
        job: &ClaimedIndexJob,
        extracted_text: &str,
        is_truncated: bool,
        now_ms: i64,
    ) -> Result<(), StorageError> {
        self.ensure_writable()?;
        if extracted_text.len() > MAX_HARD_TEXT_BYTES {
            return Err(StorageError::TextTooLarge {
                len: extracted_text.len(),
                max: MAX_HARD_TEXT_BYTES,
            });
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let max_bytes = Self::read_max_text_bytes(&tx)?;
        if extracted_text.len() > max_bytes {
            return Err(StorageError::TextTooLarge {
                len: extracted_text.len(),
                max: max_bytes,
            });
        }

        // Cerca otimista ANTES de qualquer alocação/limpeza de `clean_text`.
        let updated = tx.execute(
            "UPDATE index_queue
                SET status = 'INDEXED',
                    is_truncated = ?1,
                    extracted_chars = ?2,
                    claimed_at_ms = NULL,
                    last_error = NULL,
                    updated_at_ms = ?3
              WHERE file_id = ?4
                AND status = 'INDEXING'
                AND claimed_at_ms = ?5
                AND attempts = ?6
                AND content_sha256 = ?7;",
            params![
                i64::from(is_truncated),
                0_i64,
                now_ms,
                job.file_id,
                job.claimed_at_ms,
                job.attempts,
                job.content_sha256,
            ],
        )?;
        if updated != 1 {
            return Err(StorageError::StaleIndexClaim);
        }

        let file_seq: Option<i64> = tx
            .query_row(
                "SELECT seq FROM files
                  WHERE id = ?1
                    AND is_deleted = 0
                    AND is_downloaded = 1
                    AND local_sha256 = ?2;",
                params![job.file_id, job.content_sha256],
                |r| r.get(0),
            )
            .optional()?;
        let file_seq = file_seq.ok_or(StorageError::StaleIndexClaim)?;

        // Passagem única em bytes (< 0x80): substitui NUL/STX/ETX por espaço (não funde tokens nem colide com marcadores).
        let clean_text = if extracted_text
            .as_bytes()
            .iter()
            .any(|&b| matches!(b, 0x00 | 0x02 | 0x03))
        {
            let mut buf = String::with_capacity(extracted_text.len());
            for c in extracted_text.chars() {
                match c {
                    '\u{0000}' | '\u{0002}' | '\u{0003}' => buf.push(' '),
                    other => buf.push(other),
                }
            }
            std::borrow::Cow::Owned(buf)
        } else {
            std::borrow::Cow::Borrowed(extracted_text)
        };
        tx.execute(
            "UPDATE index_queue SET extracted_chars = ?1 WHERE file_id = ?2;",
            params![clean_text.chars().count() as i64, job.file_id],
        )?;

        tx.execute(
            "DELETE FROM files_fts_body WHERE rowid = ?1;",
            params![file_seq],
        )?;
        tx.execute(
            "INSERT INTO files_fts_body (rowid, extracted_text) VALUES (?1, ?2);",
            params![file_seq, clean_text.as_ref()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Registra falha de um job em `INDEXING`, promovendo para `'FAILED'` ao atingir `MAX_INDEX_ATTEMPTS`.
    pub fn fail_index_job(
        &mut self,
        job: &ClaimedIndexJob,
        error_msg: &str,
        retry_after_ms: i64,
        now_ms: i64,
    ) -> Result<(), StorageError> {
        self.ensure_writable()?;
        let next_status = if job.attempts >= MAX_INDEX_ATTEMPTS {
            "FAILED"
        } else {
            "PENDING"
        };
        let next_retry = if next_status == "FAILED" {
            0
        } else {
            retry_after_ms
        };
        let safe_err = sanitize_error_msg(error_msg);
        let updated = self.conn.execute(
            "UPDATE index_queue
                SET status = ?1,
                    retry_after_ms = ?2,
                    claimed_at_ms = NULL,
                    last_error = ?3,
                    updated_at_ms = ?4
              WHERE file_id = ?5
                AND status = 'INDEXING'
                AND claimed_at_ms = ?6
                AND attempts = ?7
                AND content_sha256 = ?8;",
            params![
                next_status,
                next_retry,
                safe_err,
                now_ms,
                job.file_id,
                job.claimed_at_ms,
                job.attempts,
                job.content_sha256,
            ],
        )?;
        if updated != 1 {
            return Err(StorageError::StaleIndexClaim);
        }
        Ok(())
    }

    fn build_literal_fts_query(user_input: &str) -> Result<String, StorageError> {
        const MAX_LITERAL_TERMS: usize = 64;
        if user_input.len() > MAX_QUERY_BYTES * 2 {
            return Err(StorageError::InvalidQuery);
        }
        let trimmed = user_input.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_QUERY_BYTES {
            return Err(StorageError::InvalidQuery);
        }
        if trimmed
            .chars()
            .any(|c| c == '\0' || (c.is_control() && !matches!(c, '\t' | '\n' | '\r')))
        {
            return Err(StorageError::InvalidQuery);
        }
        let mut terms = Vec::new();
        for t in trimmed.split_whitespace() {
            if terms.len() >= MAX_LITERAL_TERMS {
                return Err(StorageError::InvalidQuery);
            }
            terms.push(format!("\"{}\"", t.replace('"', "\"\"")));
        }
        Ok(terms.join(" "))
    }

    /// Busca literal segura: envolve cada termo separado por espaço em aspas FTS5 (`AND` implícito;
    /// ordem livre). Aceita `off-line`, `arquivo.pdf`, `c++`, `12:30`, aspas e até `MAX_LITERAL_TERMS`.
    pub fn search_body_literal(
        &self,
        user_input: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>, StorageError> {
        let query = Self::build_literal_fts_query(user_input)?;
        self.execute_fts_body_query(&query, limit)
    }

    /// Busca literal combinada em `files_fts_body` e `files_fts_meta` (arquivos sem corpo
    /// indexado ou ignorados por regra/orçamento continuam encontráveis por nome/caminho).
    pub fn search_combined_literal(
        &self,
        user_input: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>, StorageError> {
        let query = Self::build_literal_fts_query(user_input)?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut results = self.execute_fts_body_query(&query, limit)?;
        if results.len() >= limit {
            return Ok(results);
        }
        let meta_limit =
            i64::try_from(limit.min(MAX_SEARCH_LIMIT)).unwrap_or(MAX_SEARCH_LIMIT as i64);
        let mut stmt = self.conn.prepare_cached(
            "SELECT f.id, f.relative_path, f.filename,
                    snippet(files_fts_meta, 1, ?1, ?2, '…', 12) AS snip
               FROM files_fts_meta
               JOIN files f ON f.seq = files_fts_meta.rowid
              WHERE files_fts_meta MATCH ?3
                AND f.is_deleted = 0
              ORDER BY bm25(files_fts_meta), f.seq
              LIMIT ?4;",
        )?;
        let meta_hits: Vec<SearchHit> = stmt
            .query_map(
                params![SNIPPET_OPEN_MARK, SNIPPET_CLOSE_MARK, query, meta_limit],
                |row| {
                    Ok(SearchHit {
                        file_id: row.get(0)?,
                        relative_path: row.get(1)?,
                        filename: row.get(2)?,
                        snippet: row.get(3)?,
                    })
                },
            )
            .map_err(map_fts_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_fts_err)?;
        for hit in meta_hits {
            if results.len() >= limit {
                break;
            }
            if !results
                .iter()
                .any(|existing| existing.file_id == hit.file_id)
            {
                results.push(hit);
            }
        }
        Ok(results)
    }

    /// Busca full-text insensível a acentos (`unicode61 remove_diacritics 2`) apenas em itens ativos.
    /// `limit == 0` retorna vazio; `limit > MAX_SEARCH_LIMIT` é limitado (nunca wrap negativo).
    /// Aceita sintaxe FTS5 validada por `validate_fts_query` (para entrada livre, prefira `search_body_literal`).
    pub fn search_body(
        &self,
        match_query: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>, StorageError> {
        let trimmed = validate_fts_query(match_query)?;
        self.execute_fts_body_query(trimmed, limit)
    }

    fn execute_fts_body_query(
        &self,
        fts_match: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>, StorageError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let clamped_limit =
            i64::try_from(limit.min(MAX_SEARCH_LIMIT)).unwrap_or(MAX_SEARCH_LIMIT as i64);

        let mut stmt = self.conn.prepare_cached(
            "SELECT f.id, f.relative_path, f.filename,
                    snippet(files_fts_body, 0, ?1, ?2, '…', 12) AS snip
               FROM files_fts_body
               JOIN files f ON f.seq = files_fts_body.rowid
              WHERE files_fts_body MATCH ?3
                AND f.is_deleted = 0
              ORDER BY bm25(files_fts_body), f.seq
              LIMIT ?4;",
        )?;
        let rows = stmt
            .query_map(
                params![
                    SNIPPET_OPEN_MARK,
                    SNIPPET_CLOSE_MARK,
                    fts_match,
                    clamped_limit
                ],
                |row| {
                    Ok(SearchHit {
                        file_id: row.get(0)?,
                        relative_path: row.get(1)?,
                        filename: row.get(2)?,
                        snippet: row.get(3)?,
                    })
                },
            )
            .map_err(map_fts_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(map_fts_err)
    }

    /// Executa `merge` incremental nas duas tabelas FTS5 (usa coluna `rank`, `pages` em `1..=1024`).
    pub fn merge_fts_segments(&mut self, pages: i32) -> Result<(), StorageError> {
        self.ensure_writable()?;
        if !(1..=1024).contains(&pages) {
            return Err(StorageError::InvalidArgument(
                "pages deve estar em 1..=1024",
            ));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO files_fts_meta(files_fts_meta, rank) VALUES('merge', ?1);",
            params![pages],
        )?;
        tx.execute(
            "INSERT INTO files_fts_body(files_fts_body, rank) VALUES('merge', ?1);",
            params![pages],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Claim atômico do próximo item elegível da `index_queue`
    /// (`is_deleted=0 AND is_downloaded=1 AND local_sha256 = content_sha256 AND attempts < MAX_INDEX_ATTEMPTS`).
    pub fn claim_next_index_job(
        &mut self,
        now_ms: i64,
    ) -> Result<Option<ClaimedIndexJob>, StorageError> {
        self.ensure_writable()?;
        let mut stmt = self.conn.prepare_cached(
            "UPDATE index_queue
                SET status = 'INDEXING',
                    claimed_at_ms = ?1,
                    attempts = attempts + 1,
                    updated_at_ms = ?1
              WHERE file_id = (
                    SELECT q.file_id
                      FROM index_queue q
                      JOIN files f ON f.id = q.file_id
                     WHERE q.status = 'PENDING'
                       AND q.retry_after_ms <= ?1
                       AND q.attempts < ?2
                       AND f.is_deleted = 0
                       AND f.is_downloaded = 1
                       AND f.local_sha256 = q.content_sha256
                     ORDER BY q.retry_after_ms, q.updated_at_ms, q.file_id
                     LIMIT 1
              )
          RETURNING file_id, content_sha256, claimed_at_ms, attempts;",
        )?;
        stmt.query_row(params![now_ms, MAX_INDEX_ATTEMPTS], |row| {
            Ok(ClaimedIndexJob {
                file_id: row.get(0)?,
                content_sha256: row.get(1)?,
                claimed_at_ms: row.get(2)?,
                attempts: row.get(3)?,
            })
        })
        .optional()
        .map_err(Into::into)
    }
}

fn sanitize_error_msg(msg: &str) -> String {
    const MAX_ERR_BYTES: usize = 512;
    let mut out = String::with_capacity(MAX_ERR_BYTES.min(msg.len()));
    for c in msg.chars() {
        let ch = if c == '\0' || c.is_control() { ' ' } else { c };
        if out.len() + ch.len_utf8() > MAX_ERR_BYTES {
            break;
        }
        out.push(ch);
    }
    out
}

fn validate_fts_query(raw: &str) -> Result<&str, StorageError> {
    const MAX_PAREN_DEPTH: usize = 8;
    const MAX_WILDCARDS: usize = 4;
    const MAX_TERMS: usize = 16;

    if raw.len() > MAX_QUERY_BYTES * 2 {
        return Err(StorageError::InvalidQuery);
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_QUERY_BYTES {
        return Err(StorageError::InvalidQuery);
    }
    if trimmed
        .chars()
        .any(|c| c == '\0' || (c.is_control() && !matches!(c, '\t' | '\n' | '\r')))
    {
        return Err(StorageError::InvalidQuery);
    }

    // Scanner alinhado aos delimitadores reais do FTS5 (' ', '\t', '\n', '\r', '(', ')', '{', '}', ':', ',', '+', '-', '^').
    let mut in_quotes = false;
    let mut paren_depth = 0usize;
    let mut wildcard_count = 0usize;
    let mut term_count = 0usize;
    let mut expect_near_distance = false;
    let mut term = String::new();
    let mut last_quoted_alnum: Option<usize> = None;
    let mut current_quoted_alnum = 0usize;
    let mut prev_non_ws = None;
    let mut chars = trimmed.chars().peekable();

    let last_token_alnum = |s: &str| -> usize {
        let mut cur = 0usize;
        for c in s.chars() {
            if c.is_alphanumeric() {
                cur += 1;
            } else if !matches!(c, '\u{0300}'..='\u{036F}') {
                cur = 0;
            }
        }
        cur
    };

    let flush_term = |t: &mut String,
                      quoted_alnum: &mut Option<usize>,
                      wildcards: &mut usize,
                      terms: &mut usize,
                      near_dist: &mut bool|
     -> Result<(), StorageError> {
        if *near_dist && !t.is_empty() {
            // Protege contra signed int overflow (UB) em sqlite3Fts5ParseSetDistance (SQLite 3.46.0).
            let dist = t.parse::<u32>().map_err(|_| StorageError::InvalidQuery)?;
            if dist > 1000 {
                return Err(StorageError::InvalidQuery);
            }
            *near_dist = false;
        }
        if let Some(qlen) = quoted_alnum.take() {
            *near_dist = false;
            *terms += 1;
            if *terms > MAX_TERMS {
                return Err(StorageError::InvalidQuery);
            }
            if t == "*" {
                *wildcards += 1;
                if *wildcards > MAX_WILDCARDS || qlen < 2 {
                    return Err(StorageError::InvalidQuery);
                }
                t.clear();
                return Ok(());
            }
            if t.is_empty() {
                return Ok(());
            }
        }
        if t.is_empty() {
            return Ok(());
        }
        *terms += 1;
        if *terms > MAX_TERMS {
            return Err(StorageError::InvalidQuery);
        }
        if t.contains(':') || t.contains("**") {
            return Err(StorageError::InvalidQuery);
        }
        if let Some(star_pos) = t.find('*') {
            // Rejeita '*' no meio do termo (ex.: "a*beta", "a*b*").
            if star_pos != t.len() - 1 {
                return Err(StorageError::InvalidQuery);
            }
            *wildcards += 1;
            if *wildcards > MAX_WILDCARDS {
                return Err(StorageError::InvalidQuery);
            }
            let base = &t[..star_pos];
            // Valida apenas o ÚLTIMO token alfanumérico contíguo (bloqueia "a_z*", "abc\u{200B}z*").
            if last_token_alnum(base) < 2 {
                return Err(StorageError::InvalidQuery);
            }
        }
        t.clear();
        Ok(())
    };

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    // Aspas escapadas quebram o token para efeito de validação de prefixo.
                    current_quoted_alnum = 0;
                } else {
                    in_quotes = false;
                    last_quoted_alnum = Some(current_quoted_alnum);
                    prev_non_ws = Some('"');
                }
            } else if c.is_alphanumeric() {
                current_quoted_alnum += 1;
            } else if !matches!(c, '\u{0300}'..='\u{036F}') {
                // Reinicia contagem no último token dentro das aspas (ex.: "foo a"* -> token final "a").
                current_quoted_alnum = 0;
            }
            continue;
        }
        match c {
            '"' => {
                flush_term(
                    &mut term,
                    &mut last_quoted_alnum,
                    &mut wildcard_count,
                    &mut term_count,
                    &mut expect_near_distance,
                )?;
                in_quotes = true;
                current_quoted_alnum = 0;
            }
            '(' => {
                flush_term(
                    &mut term,
                    &mut last_quoted_alnum,
                    &mut wildcard_count,
                    &mut term_count,
                    &mut expect_near_distance,
                )?;
                paren_depth += 1;
                if paren_depth > MAX_PAREN_DEPTH {
                    return Err(StorageError::InvalidQuery);
                }
                prev_non_ws = Some('(');
            }
            ')' => {
                flush_term(
                    &mut term,
                    &mut last_quoted_alnum,
                    &mut wildcard_count,
                    &mut term_count,
                    &mut expect_near_distance,
                )?;
                paren_depth = paren_depth
                    .checked_sub(1)
                    .ok_or(StorageError::InvalidQuery)?;
                prev_non_ws = Some(')');
            }
            ' ' | '\t' | '\n' | '\r' | '+' | '^' | ',' | '{' | '}' => {
                flush_term(
                    &mut term,
                    &mut last_quoted_alnum,
                    &mut wildcard_count,
                    &mut term_count,
                    &mut expect_near_distance,
                )?;
                if c == ',' {
                    expect_near_distance = true;
                }
                if !matches!(c, ' ' | '\t' | '\n' | '\r') {
                    prev_non_ws = Some(c);
                }
            }
            '-' if term.is_empty() && matches!(prev_non_ws, None | Some('(' | ',')) => {
                return Err(StorageError::InvalidQuery);
            }
            '-' => {
                flush_term(
                    &mut term,
                    &mut last_quoted_alnum,
                    &mut wildcard_count,
                    &mut term_count,
                    &mut expect_near_distance,
                )?;
                prev_non_ws = Some('-');
            }
            _ => {
                term.push(c);
                prev_non_ws = Some(c);
            }
        }
    }
    flush_term(
        &mut term,
        &mut last_quoted_alnum,
        &mut wildcard_count,
        &mut term_count,
        &mut expect_near_distance,
    )?;
    if in_quotes || paren_depth != 0 {
        return Err(StorageError::InvalidQuery);
    }
    Ok(trimmed)
}

fn percent_encode_sqlite_uri_path(path: &str) -> String {
    // Evita que prefixo '//' seja interpretado como authority (file://host/...).
    let normalized = if path.starts_with("//") {
        format!("/{}", path.trim_start_matches('/'))
    } else {
        path.to_string()
    };
    // Allowlist RFC 3986 (mantém '/' para separador de diretório).
    let mut out = String::with_capacity(normalized.len());
    for b in normalized.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn map_fts_err(e: rusqlite::Error) -> StorageError {
    // Chamada apenas em query_map/step do MATCH (prepare_cached já validou o SQL externo).
    match e {
        rusqlite::Error::SqliteFailure(err, Some(ref msg))
            if err.extended_code == rusqlite::ffi::SQLITE_ERROR
                && (msg.contains("fts5: syntax error")
                    || msg.contains("fts5: parser stack overflow")
                    || msg.contains("fts5 expression tree is too large")
                    || msg.contains("expected integer, got ")
                    || msg.contains("unknown special query")
                    || msg.contains("unterminated string")
                    || msg.contains("no such column:")) =>
        {
            StorageError::InvalidQuery
        }
        other => StorageError::Sqlite(other),
    }
}

fn is_cantopen(e: &rusqlite::Error) -> bool {
    matches!(
        e,
        rusqlite::Error::SqliteFailure(err, _) if err.code == rusqlite::ErrorCode::CannotOpen
    )
}

fn is_readonly_error(e: &rusqlite::Error) -> bool {
    matches!(
        e,
        rusqlite::Error::SqliteFailure(err, _) if err.code == rusqlite::ErrorCode::ReadOnly
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: std::path::PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let pid = std::process::id();
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!("cerne_test_{label}_{pid}_{seq}_{nanos}"));
            std::fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ =
                    std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o755));
            }
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn file_backed_db_sets_pragmas_reopens_and_handles_future_schema() {
        let dir = TempDir::new("pragmas_future");
        let db_path = dir.path.join("ação espaço #1%2.db");
        {
            let db = StorageDb::open(&db_path).unwrap();
            assert!(!db.is_read_only());
            assert!(!db.is_read_only_future_schema());
            assert_eq!(db.user_version().unwrap(), SCHEMA_VERSION);
            assert_eq!(db.auto_vacuum().unwrap(), 2);
            let journal: String = db
                .conn()
                .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
                .unwrap();
            assert_eq!(journal.to_lowercase(), "wal");
            let fk: i64 = db
                .conn()
                .query_row("PRAGMA foreign_keys;", [], |r| r.get(0))
                .unwrap();
            assert_eq!(fk, 1);
            let sync: i64 = db
                .conn()
                .query_row("PRAGMA synchronous;", [], |r| r.get(0))
                .unwrap();
            assert_eq!(sync, 1);
            let timeout: i64 = db
                .conn()
                .query_row("PRAGMA busy_timeout;", [], |r| r.get(0))
                .unwrap();
            assert_eq!(timeout, 5000);
            let wac: i64 = db
                .conn()
                .query_row("PRAGMA wal_autocheckpoint;", [], |r| r.get(0))
                .unwrap();
            assert_eq!(wac, 1000);
            let trusted: i64 = db
                .conn()
                .query_row("PRAGMA trusted_schema;", [], |r| r.get(0))
                .unwrap();
            assert_eq!(trusted, 0);
        }
        // Reabrir banco v1 existente e promover para schema futuro.
        {
            let mut db = StorageDb::open(&db_path).unwrap();
            assert!(!db.is_read_only_future_schema());
            db.conn()
                .pragma_update(None, "user_version", SCHEMA_VERSION + 5)
                .unwrap();
            assert!(db.merge_fts_segments(1).is_ok());
        }
        // Reabrir com schema futuro entra em modo somente-leitura e recusa escritas.
        let mut future = StorageDb::open(&db_path).unwrap();
        assert!(future.is_read_only());
        assert!(future.is_read_only_future_schema());
        assert_eq!(future.user_version().unwrap(), SCHEMA_VERSION + 5);
        assert!(future.search_body("educacao", 10).is_ok());
        assert!(matches!(
            future.claim_next_index_job(10),
            Err(StorageError::ReadOnlyFutureSchema { .. })
        ));
        assert!(matches!(
            future.sync_fts_meta(1),
            Err(StorageError::ReadOnlyFutureSchema { .. })
        ));
        assert!(matches!(
            future.merge_fts_segments(1),
            Err(StorageError::ReadOnlyFutureSchema { .. })
        ));

        // Teste direto de open_immutable_if_clean com caminho contendo '#' e '%', sem e com -wal.
        drop(future);
        let imm = StorageDb::open_immutable_if_clean(&db_path).unwrap();
        assert!(imm.is_read_only());
        assert!(imm.is_read_only_future_schema());
        drop(imm);

        let wal_file = dir.path.join("ação espaço #1%2.db-wal");
        std::fs::write(&wal_file, b"pending").unwrap();
        assert!(matches!(
            StorageDb::open_immutable_if_clean(&db_path),
            Err(StorageError::PendingSidecarInReadOnlyDir)
        ));
        std::fs::remove_file(&wal_file).unwrap();

        let journal_file = dir.path.join("ação espaço #1%2.db-journal");
        std::fs::write(&journal_file, b"hot").unwrap();
        assert!(matches!(
            StorageDb::open_immutable_if_clean(&db_path),
            Err(StorageError::PendingSidecarInReadOnlyDir)
        ));
        std::fs::remove_file(&journal_file).unwrap();

        // 0-byte -wal não bloqueia abertura imutável.
        std::fs::write(&wal_file, b"").unwrap();
        assert!(StorageDb::open_immutable_if_clean(&db_path).is_ok());
        std::fs::remove_file(&wal_file).unwrap();

        // Teste de user_version=0 em open_immutable_if_clean deve falhar fechado.
        let empty_db = dir.path.join("empty.db");
        std::fs::write(&empty_db, b"").unwrap();
        assert!(matches!(
            StorageDb::open_immutable_if_clean(&empty_db),
            Err(StorageError::InvariantViolation(_))
        ));
        std::fs::remove_file(&empty_db).unwrap();

        // Teste real de StorageDb::open em arquivo 0444 e diretório 0555 (quando não-root).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let uid = std::process::Command::new("id")
                .arg("-u")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .map(|s| s.trim().to_string());
            if uid.as_deref() != Some("0") {
                // Verifica que arquivo recém-criado recebeu 0o600.
                let created_mode =
                    std::fs::metadata(&db_path).unwrap().permissions().mode() & 0o777;
                assert_eq!(created_mode, 0o600);

                // Banco v1 dedicado para exercitar exatamente o ramo conn.is_readonly e dir 0o555.
                let v1_dir = TempDir::new("ro_v1");
                let v1_path = v1_dir.path.join("v1.db");
                {
                    let db_v1 = StorageDb::open(&v1_path).unwrap();
                    assert_eq!(db_v1.user_version().unwrap(), SCHEMA_VERSION);
                }

                std::fs::set_permissions(&v1_path, std::fs::Permissions::from_mode(0o444)).unwrap();
                let mut ro_file = StorageDb::open(&v1_path).unwrap();
                assert!(ro_file.is_read_only());
                assert!(!ro_file.is_read_only_future_schema());
                assert!(matches!(
                    ro_file.sync_fts_meta(1),
                    Err(StorageError::ReadOnly)
                ));
                assert!(matches!(
                    ro_file.claim_next_index_job(1),
                    Err(StorageError::ReadOnly)
                ));
                assert!(matches!(
                    ro_file.merge_fts_segments(1),
                    Err(StorageError::ReadOnly)
                ));
                drop(ro_file);
                // Garante que open() NÃO alterou 0o444 para 0o600!
                let after_mode = std::fs::metadata(&v1_path).unwrap().permissions().mode() & 0o777;
                assert_eq!(after_mode, 0o444);
                std::fs::set_permissions(&v1_path, std::fs::Permissions::from_mode(0o600)).unwrap();

                // Dir 0o555 com banco v1 limpo -> read_only=true, future=false.
                std::fs::set_permissions(&v1_dir.path, std::fs::Permissions::from_mode(0o555))
                    .unwrap();
                let ro_dir_v1 = StorageDb::open(&v1_path).unwrap();
                assert!(ro_dir_v1.is_read_only());
                assert!(!ro_dir_v1.is_read_only_future_schema());
                drop(ro_dir_v1);
                std::fs::set_permissions(&v1_dir.path, std::fs::Permissions::from_mode(0o755))
                    .unwrap();

                // Dir 0o555 com -wal pendente -> PendingSidecarInReadOnlyDir pela API pública open().
                let v1_wal = v1_dir.path.join("v1.db-wal");
                let _ = std::fs::remove_file(&v1_wal);
                std::fs::write(&v1_wal, b"pending").unwrap();
                std::fs::set_permissions(&v1_dir.path, std::fs::Permissions::from_mode(0o555))
                    .unwrap();
                assert!(matches!(
                    StorageDb::open(&v1_path),
                    Err(StorageError::PendingSidecarInReadOnlyDir)
                ));
                std::fs::set_permissions(&v1_dir.path, std::fs::Permissions::from_mode(0o755))
                    .unwrap();
            }
        }
    }

    #[test]
    fn fts5_meta_body_fencing_stx_strip_and_error_mapping() {
        let mut db = StorageDb::open_in_memory().unwrap();
        db.conn()
            .execute(
                "INSERT INTO files (id, relative_path, filename, extension, mime_type, size_bytes, local_sha256)
                 VALUES ('u1', 'Notas/educacao.md', 'educacao.md', 'md', 'text/markdown', 120, 'h1');",
                [],
            )
            .unwrap();
        db.conn()
            .execute(
                "INSERT INTO index_queue (file_id, content_sha256, status, last_error, updated_at_ms)
                 VALUES ('u1', 'h1', 'PENDING', 'falha anterior', 1);",
                [],
            )
            .unwrap();
        let seq: i64 = db
            .conn()
            .query_row("SELECT seq FROM files WHERE id = 'u1';", [], |r| r.get(0))
            .unwrap();

        assert!(matches!(
            db.sync_fts_meta(9999),
            Err(StorageError::FileNotFoundOrDeleted(9999))
        ));
        db.sync_fts_meta(seq).unwrap();

        // Confirma que files_fts_meta foi realmente populada e é pesquisável sem acento.
        let meta_hit: String = db
            .conn()
            .query_row(
                "SELECT f.id FROM files_fts_meta JOIN files f ON f.seq = files_fts_meta.rowid WHERE files_fts_meta MATCH 'educacao';",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(meta_hit, "u1");

        let job = db.claim_next_index_job(100).unwrap().unwrap();
        assert_eq!(job.attempts, 1);

        // Claim obsoleto não pode gravar body.
        let stale = ClaimedIndexJob {
            attempts: 99,
            ..job.clone()
        };
        assert!(matches!(
            db.complete_index_job(&stale, "texto obsoleto", false, 110),
            Err(StorageError::StaleIndexClaim)
        ));
        assert!(db.search_body("obsoleto", 10).unwrap().is_empty());

        // Se local_sha256 mudar antes de concluir, retorna StaleIndexClaim e mantém status INDEXING.
        db.conn()
            .execute("UPDATE files SET local_sha256 = 'h2' WHERE id = 'u1';", [])
            .unwrap();
        assert!(matches!(
            db.complete_index_job(&job, "texto antigo", false, 115),
            Err(StorageError::StaleIndexClaim)
        ));
        let status_after: String = db
            .conn()
            .query_row(
                "SELECT status FROM index_queue WHERE file_id = 'u1';",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status_after, "INDEXING");
        db.conn()
            .execute("UPDATE files SET local_sha256 = 'h1' WHERE id = 'u1';", [])
            .unwrap();

        // Rejeita texto acima de indexing.max_text_bytes configurado em app_settings.
        db.conn()
            .execute(
                "INSERT INTO app_settings (key, value) VALUES ('indexing.max_text_bytes', '100');",
                [],
            )
            .unwrap();
        assert!(matches!(
            db.complete_index_job(&job, &"a".repeat(101), false, 118),
            Err(StorageError::TextTooLarge { len: 101, max: 100 })
        ));
        db.conn()
            .execute(
                "DELETE FROM app_settings WHERE key = 'indexing.max_text_bytes';",
                [],
            )
            .unwrap();

        // STX/ETX em palavra NÃO pesquisada somem; NUL entre dois tokens vira espaço (não funde).
        db.complete_index_job(
            &job,
            "A Educação brasileira e a ação \u{0002}ruido\u{0003} alfa\u{0000}beta comunitária.",
            false,
            120,
        )
        .unwrap();
        let stored_body: String = db
            .conn()
            .query_row(
                "SELECT extracted_text FROM files_fts_body WHERE rowid = ?1;",
                params![seq],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!stored_body.contains(['\u{0000}', '\u{0002}', '\u{0003}']));
        assert_eq!(db.search_body("alfa", 10).unwrap().len(), 1);
        assert_eq!(db.search_body("beta", 10).unwrap().len(), 1);
        assert!(db.search_body("alfabeta", 10).unwrap().is_empty());

        let (claimed, last_err): (Option<i64>, Option<String>) = db
            .conn()
            .query_row(
                "SELECT claimed_at_ms, last_error FROM index_queue WHERE file_id = 'u1';",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(claimed.is_none());
        assert!(last_err.is_none());

        assert!(db.search_body("educacao", 0).unwrap().is_empty());
        let hits = db.search_body("educacao AND acao", usize::MAX).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(
            hits[0]
                .snippet
                .contains(&format!("{SNIPPET_OPEN_MARK}Educação{SNIPPET_CLOSE_MARK}"))
        );

        for bad_q in [
            "   ",
            "\"unclosed",
            "foo:bar",
            "-foo",
            "(-foo)",
            "a*",
            "(a*)",
            "foo AND",
            ")(",
            "(((((((((a)))))))))",
        ] {
            assert!(
                matches!(db.search_body(bad_q, 10), Err(StorageError::InvalidQuery)),
                "query inválida deveria falhar: {bad_q}"
            );
        }
        // Busca com ":" dentro de aspas e prefixo cotado >= 2 chars devem ser aceitos.
        assert!(db.search_body("\"nota: resumo\"", 10).is_ok());
        assert!(db.search_body("\"ab\"*", 10).is_ok());
        assert!(matches!(
            db.search_body("\"a\"*", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("ab* cd* ef* gh* ij*", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("NEAR(a*, 10)", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("NEAR(\"a\"*, 10)", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("NEAR(foo bar, abc)", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("NEAR(a b, 99999999999999999999)", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("NEAR(a b, 1001)", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(db.search_body("NEAR(educacao brasileira, 5)", 10).is_ok());
        assert!(matches!(
            db.search_body("\"a \"*", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("a\u{0301}*", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("\"foo a\"*", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("\"a-b\"*", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("\"ab\"\"c\"*", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("ab**", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("a*beta", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("a*b*", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("a_z*", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("abc\u{200B}z*", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("foo-files_fts_x", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("foo-files_fts_body", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("foo-files_fts_meta", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("foo{files_fts_body}", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("foo-f.id", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body("a-b-c-d-e-f-g-h-i-j-k-l-m-n-o-p-q", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(
            db.search_body_literal("off-line arquivo.pdf c++", 10)
                .is_ok()
        );
        // Busca literal aceita frases > 16 palavras e realmente retorna o hit.
        let lit_hits = db
            .search_body_literal("Educação brasileira ação alfa beta", 10)
            .unwrap();
        assert_eq!(lit_hits.len(), 1);
        assert_eq!(lit_hits[0].file_id, "u1");
        assert!(
            db.search_body_literal("a b c d e f g h i j k l m n o p q r s t", 10)
                .is_ok()
        );
        assert!(matches!(
            db.search_body("", 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            StorageDb::open(""),
            Err(StorageError::InvalidArgument(_))
        ));
        assert!(matches!(
            db.search_body(&"a".repeat(MAX_QUERY_BYTES + 1), 10),
            Err(StorageError::InvalidQuery)
        ));

        // SQLITE_CORRUPT nunca deve ser mascarado como InvalidQuery.
        let corrupt = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error {
                code: rusqlite::ErrorCode::DatabaseCorrupt,
                extended_code: 11,
            },
            Some("fts5: missing row".into()),
        );
        assert!(matches!(map_fts_err(corrupt), StorageError::Sqlite(_)));

        // Rename em sync_fts_meta deve remover o nome antigo do índice.
        db.conn()
            .execute(
                "UPDATE files SET relative_path = 'Notas/novo.md', filename = 'novo.md' WHERE id = 'u1';",
                [],
            )
            .unwrap();
        db.sync_fts_meta(seq).unwrap();
        let old_count: i64 = db
            .conn()
            .query_row(
                "SELECT count(*) FROM files_fts_meta WHERE files_fts_meta MATCH 'educacao';",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let new_count: i64 = db
            .conn()
            .query_row(
                "SELECT count(*) FROM files_fts_meta WHERE files_fts_meta MATCH 'novo';",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(old_count, 0);
        assert_eq!(new_count, 1);

        // Soft-delete exclui dos resultados.
        db.conn()
            .execute(
                "UPDATE files SET is_deleted = 1, deleted_at_ms = 200 WHERE id = 'u1';",
                [],
            )
            .unwrap();
        assert!(db.search_body("educacao", 10).unwrap().is_empty());

        db.merge_fts_segments(16).unwrap();
        assert!(matches!(
            db.merge_fts_segments(0),
            Err(StorageError::InvalidArgument(_))
        ));
        assert!(matches!(
            db.merge_fts_segments(1025),
            Err(StorageError::InvalidArgument(_))
        ));
        assert!(matches!(
            db.merge_fts_segments(-1),
            Err(StorageError::InvalidArgument(_))
        ));
    }

    #[test]
    fn literal_search_limits_and_extra_schema_constraints() {
        let mut db = StorageDb::open_in_memory().unwrap();
        // 64 termos aceitos; 65 rejeitados; espaço gigante pré-trim rejeitado.
        let q64 = vec!["ab"; 64].join(" ");
        let q65 = vec!["ab"; 65].join(" ");
        assert!(db.search_body_literal(&q64, 10).is_ok());
        assert!(matches!(
            db.search_body_literal(&q65, 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(matches!(
            db.search_body_literal(&" ".repeat(MAX_QUERY_BYTES * 2 + 1), 10),
            Err(StorageError::InvalidQuery)
        ));
        assert!(db.search_body_literal("foo\"bar", 10).is_ok());

        // Constraints extras em 001_init.sql:
        db.conn()
            .execute_batch(
                "INSERT INTO drive_folders VALUES ('d1', NULL, 'D', 'D', 'USER', 1, 0);
                 INSERT INTO files (id, parent_folder_id, relative_path, filename, extension, mime_type, size_bytes, local_sha256)
                 VALUES ('f1', 'd1', 'D/a.md', 'a.md', 'md', 'text/markdown', 10, 'h1');
                 INSERT INTO files (id, parent_folder_id, relative_path, filename, extension, mime_type, size_bytes, local_sha256)
                 VALUES ('f2', 'd1', 'D/b.md', 'b.md', 'md', 'text/markdown', 10, 'h2');",
            )
            .unwrap();

        // EDIT_VS_DELETE não pode ter conflict_file_id.
        assert!(db
            .conn()
            .execute(
                "INSERT INTO conflicts (id, original_file_id, conflict_file_id, conflict_type, detected_at_ms)
                 VALUES ('c_bad', 'f1', 'f2', 'EDIT_VS_DELETE', 1);",
                [],
            )
            .is_err());

        // reading_progress.percent fora de [0, 100].
        assert!(
            db.conn()
                .execute(
                    "INSERT INTO reading_progress VALUES ('f1', 'p1', -1.0, 1, 'dev');",
                    [],
                )
                .is_err()
        );
        assert!(
            db.conn()
                .execute(
                    "INSERT INTO reading_progress VALUES ('f1', 'p1', 101.0, 1, 'dev');",
                    [],
                )
                .is_err()
        );

        // is_deleted = 0 com deleted_at_ms preenchido.
        assert!(db
            .conn()
            .execute(
                "INSERT INTO files (id, parent_folder_id, relative_path, filename, extension, mime_type, size_bytes, local_sha256, is_deleted, deleted_at_ms)
                 VALUES ('f_bad', 'd1', 'D/c.md', 'c.md', 'md', 'text/markdown', 10, 'h3', 0, 99);",
                [],
            )
            .is_err());

        // IN_FLIGHT sem claimed_at_ms na outbox.
        assert!(
            db.conn()
                .execute(
                    "INSERT INTO outbox (op, file_id, status, claimed_at_ms, created_at_ms)
                 VALUES ('UPLOAD', 'f1', 'IN_FLIGHT', NULL, 1);",
                    [],
                )
                .is_err()
        );

        // INDEXING sem claimed_at_ms na index_queue.
        assert!(db
            .conn()
            .execute(
                "INSERT INTO index_queue (file_id, content_sha256, status, claimed_at_ms, updated_at_ms)
                 VALUES ('f1', 'h1', 'INDEXING', NULL, 1);",
                [],
            )
            .is_err());

        // sync_fts_meta rejeita filename divergente do basename.
        db.conn()
            .execute(
                "UPDATE files SET filename = 'outro.md' WHERE id = 'f1';",
                [],
            )
            .unwrap();
        let f1_seq: i64 = db
            .conn()
            .query_row("SELECT seq FROM files WHERE id = 'f1';", [], |r| r.get(0))
            .unwrap();
        assert!(matches!(
            db.sync_fts_meta(f1_seq),
            Err(StorageError::InvariantViolation(_))
        ));

        // indexing.max_text_bytes inválido ("0" e "abc").
        db.conn()
            .execute(
                "INSERT INTO app_settings (key, value) VALUES ('indexing.max_text_bytes', '0');",
                [],
            )
            .unwrap();
        assert!(matches!(
            StorageDb::read_max_text_bytes(db.conn()),
            Err(StorageError::InvalidArgument(_))
        ));
        db.conn()
            .execute(
                "UPDATE app_settings SET value = 'abc' WHERE key = 'indexing.max_text_bytes';",
                [],
            )
            .unwrap();
        assert!(matches!(
            StorageDb::read_max_text_bytes(db.conn()),
            Err(StorageError::InvalidArgument(_))
        ));
    }

    #[test]
    fn fail_index_job_promotes_poison_pill_to_failed() {
        let mut db = StorageDb::open_in_memory().unwrap();
        db.conn()
            .execute_batch(
                "INSERT INTO files (id, relative_path, filename, extension, mime_type, size_bytes, local_sha256)
                 VALUES ('p1', 'Notas/p.md', 'p.md', 'md', 'text/markdown', 10, 'hp');
                 INSERT INTO index_queue (file_id, content_sha256, status, attempts, updated_at_ms)
                 VALUES ('p1', 'hp', 'PENDING', 4, 1);",
            )
            .unwrap();

        let job = db.claim_next_index_job(10).unwrap().unwrap();
        assert_eq!(job.attempts, MAX_INDEX_ATTEMPTS);
        let noisy_err = format!("err\0\n{}", "é".repeat(400));
        db.fail_index_job(&job, &noisy_err, 100, 20).unwrap();

        let (status, saved_err): (String, String) = db
            .conn()
            .query_row(
                "SELECT status, last_error FROM index_queue WHERE file_id = 'p1';",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, "FAILED");
        assert!(saved_err.starts_with("err  é"));
        assert!(saved_err.len() <= 512);
        assert!(saved_err.len() > 500);
        assert!(!saved_err.contains('\0'));
        assert!(db.claim_next_index_job(500).unwrap().is_none());

        db.conn()
            .execute_batch(
                "INSERT INTO files (id, relative_path, filename, extension, mime_type, size_bytes, local_sha256)
                 VALUES ('p2', 'Notas/p2.md', 'p2.md', 'md', 'text/markdown', 10, 'hp2');
                 INSERT INTO index_queue (file_id, content_sha256, status, attempts, updated_at_ms)
                 VALUES ('p2', 'hp2', 'PENDING', 0, 2);",
            )
            .unwrap();
        let job2 = db.claim_next_index_job(50).unwrap().unwrap();
        assert_eq!(job2.attempts, 1);
        db.fail_index_job(&job2, "transitório", 200, 60).unwrap();
        assert!(db.claim_next_index_job(150).unwrap().is_none());
        let job2_retry = db.claim_next_index_job(200).unwrap().unwrap();
        assert_eq!(job2_retry.file_id, "p2");
        assert_eq!(job2_retry.attempts, 2);
    }

    #[test]
    fn outbox_constraints_conflicts_and_folder_constraints() {
        let db = StorageDb::open_in_memory().unwrap();
        assert!(
            db.conn()
                .execute(
                    "INSERT INTO drive_folders VALUES ('self', 'self', 'S', 'S', 'USER', 1, 0);",
                    [],
                )
                .is_err()
        );

        db.conn()
            .execute_batch(
                "INSERT INTO drive_folders VALUES ('dir1', NULL, 'D', 'D', 'USER', 1, 0);
                 INSERT INTO files (id, parent_folder_id, relative_path, filename, extension, mime_type, size_bytes, local_sha256)
                 VALUES ('f1', 'dir1', 'D/a.md', 'a.md', 'md', 'text/markdown', 10, 'h1');",
            )
            .unwrap();

        assert!(db
            .conn()
            .execute(
                "INSERT INTO files (id, parent_folder_id, relative_path, filename, extension, mime_type, size_bytes, local_sha256, is_downloaded)
                 VALUES ('bad_ev', 'dir1', 'D/b.md', 'b.md', 'md', 'text/markdown', 10, 'h1', 0);",
                [],
            )
            .is_err());

        assert!(db
            .conn()
            .execute(
                "INSERT INTO conflicts (id, original_file_id, conflict_file_id, conflict_type, detected_at_ms)
                 VALUES ('c1', 'f1', 'f1', 'EDIT_VS_EDIT', 1);",
                [],
            )
            .is_err());

        db.conn()
            .execute(
                "INSERT INTO outbox (op, file_id, folder_id, status, created_at_ms)
                 VALUES ('UPLOAD_READING_STATE', NULL, NULL, 'PENDING', 1);",
                [],
            )
            .unwrap();
        assert!(
            db.conn()
                .execute(
                    "INSERT INTO outbox (op, file_id, folder_id, status, created_at_ms)
                 VALUES ('UPLOAD_READING_STATE', NULL, NULL, 'PENDING', 2);",
                    [],
                )
                .is_err()
        );

        db.conn()
            .execute(
                "INSERT INTO outbox (op, file_id, folder_id, status, created_at_ms)
                 VALUES ('UNTRASH_FOLDER', NULL, 'dir1', 'PENDING', 2);",
                [],
            )
            .unwrap();

        for (op, fid, dir) in [
            ("UPLOAD_READING_STATE", Some("f1"), None),
            ("CREATE_FOLDER", Some("f1"), Some("dir1")),
            ("UPLOAD", Some("f1"), Some("dir1")),
            ("UNTRASH_FOLDER", Some("f1"), None),
        ] {
            assert!(
                db.conn()
                    .execute(
                        "INSERT INTO outbox (op, file_id, folder_id, status, created_at_ms)
                         VALUES (?1, ?2, ?3, 'PENDING', 3);",
                        params![op, fid, dir],
                    )
                    .is_err(),
                "esperava erro CHECK para {op}"
            );
        }
    }

    #[test]
    fn drive_folders_cascade_outbox_and_claim_filters_including_max_attempts() {
        let mut db = StorageDb::open_in_memory().unwrap();
        db.conn()
            .execute_batch(
                "INSERT INTO drive_folders VALUES ('local_tmp:1', NULL, 'A', 'A', 'USER', 1, 0);
                 INSERT INTO drive_folders VALUES ('local_tmp:2', 'local_tmp:1', 'B', 'A/B', 'USER', 2, 0);
                 INSERT INTO outbox (op, folder_id, status, created_at_ms)
                 VALUES ('CREATE_FOLDER', 'local_tmp:1', 'PENDING', 1);
                 INSERT INTO files (id, parent_folder_id, relative_path, filename, extension, mime_type, size_bytes, local_sha256, is_downloaded, is_deleted)
                 VALUES ('evicted', 'local_tmp:2', 'A/B/e.pdf', 'e.pdf', 'pdf', 'application/pdf', 100, NULL, 0, 0);
                 INSERT INTO files (id, parent_folder_id, relative_path, filename, extension, mime_type, size_bytes, local_sha256, is_downloaded, is_deleted, deleted_at_ms)
                 VALUES ('deleted', 'local_tmp:2', 'A/B/d.md', 'd.md', 'md', 'text/markdown', 10, 'h2', 1, 1, 50);
                 INSERT INTO files (id, parent_folder_id, relative_path, filename, extension, mime_type, size_bytes, local_sha256, is_downloaded, is_deleted)
                 VALUES ('stale_hash', 'local_tmp:2', 'A/B/s.md', 's.md', 'md', 'text/markdown', 15, 'new_h', 1, 0);
                 INSERT INTO files (id, parent_folder_id, relative_path, filename, extension, mime_type, size_bytes, local_sha256, is_downloaded, is_deleted)
                 VALUES ('poison', 'local_tmp:2', 'A/B/p.md', 'p.md', 'md', 'text/markdown', 15, 'hp', 1, 0);
                 INSERT INTO files (id, parent_folder_id, relative_path, filename, extension, mime_type, size_bytes, local_sha256, is_downloaded, is_deleted)
                 VALUES ('active', 'local_tmp:2', 'A/B/a.md', 'a.md', 'md', 'text/markdown', 20, 'h3', 1, 0);
                 INSERT INTO index_queue (file_id, content_sha256, status, attempts, updated_at_ms) VALUES
                   ('evicted', 'h1', 'PENDING', 0, 1),
                   ('deleted', 'h2', 'PENDING', 0, 2),
                   ('stale_hash', 'old_h', 'PENDING', 0, 3),
                   ('poison', 'hp', 'PENDING', 5, 4),
                   ('active',  'h3', 'PENDING', 0, 5);",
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
        let updated_outbox: String = db
            .conn()
            .query_row("SELECT folder_id FROM outbox LIMIT 1;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(updated_outbox, "real_1");

        db.conn()
            .execute(
                "UPDATE drive_folders SET drive_folder_id = 'real_2' WHERE drive_folder_id = 'local_tmp:2';",
                [],
            )
            .unwrap();
        let updated_file_parent: String = db
            .conn()
            .query_row(
                "SELECT parent_folder_id FROM files WHERE id = 'active';",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(updated_file_parent, "real_2");

        let job = db.claim_next_index_job(100).unwrap().unwrap();
        assert_eq!(job.file_id, "active");
        assert!(db.claim_next_index_job(100).unwrap().is_none());
    }
}
