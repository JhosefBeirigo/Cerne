//! Camada de persistência local da Zona Pública (`library.db`, SQLite WAL + FTS5).
//!
//! Invariante: nenhum dado do Cofre (nomes, hashes, progresso, blobs) pode ser gravado aqui.
//! A dependência `rusqlite` (`bundled` + `SQLITE_ENABLE_FTS5`) será adicionada no Spike S1.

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
