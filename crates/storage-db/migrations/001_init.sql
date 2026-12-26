-- Migração v1 — Cerne (Zona Pública exclusivamente)
-- Invariante: nenhum dado do Cofre pode ser gravado neste banco.

CREATE TABLE drive_folders (
    drive_folder_id  TEXT PRIMARY KEY,
    parent_drive_id  TEXT REFERENCES drive_folders(drive_folder_id) ON UPDATE CASCADE,
    name             TEXT NOT NULL,
    logical_path     TEXT NOT NULL,
    role             TEXT NOT NULL CHECK (role IN (
        'ROOT','PUBLIC','META','INDEX_CACHE','READING_STATE',
        'VAULT','VAULT_HEADER','VAULT_CATALOG','VAULT_READING','VAULT_BLOBS','USER'
    )),
    created_time_ms  INTEGER NOT NULL,
    is_deleted       INTEGER NOT NULL DEFAULT 0 CHECK (is_deleted IN (0, 1)),
    CHECK (parent_drive_id IS NULL OR parent_drive_id <> drive_folder_id)
);
CREATE INDEX idx_folders_parent ON drive_folders(parent_drive_id);
CREATE INDEX idx_folders_path   ON drive_folders(logical_path);

CREATE TABLE files (
    seq                  INTEGER PRIMARY KEY AUTOINCREMENT, -- rowid de files_fts_meta e files_fts_body
    id                   TEXT NOT NULL UNIQUE,                -- app_uuid (UUIDv7)
    drive_file_id        TEXT UNIQUE,
    parent_folder_id     TEXT REFERENCES drive_folders(drive_folder_id) ON UPDATE CASCADE,
    relative_path        TEXT NOT NULL COLLATE BINARY,        -- NFC
    filename             TEXT NOT NULL,
    extension            TEXT NOT NULL,
    mime_type            TEXT NOT NULL,
    size_bytes           INTEGER NOT NULL CHECK (size_bytes >= 0),
    local_sha256         TEXT,                                -- NULL quando is_downloaded = 0
    base_sha256          TEXT,
    base_rev_id          TEXT,
    remote_sha256        TEXT,
    local_mtime_ms       INTEGER,
    remote_mtime_ms      INTEGER,
    created_time_ms      INTEGER,                             -- createdTime do Drive (regra CREATE_VS_CREATE)
    index_cache_drive_id TEXT,
    index_cache_sha256   TEXT,
    is_downloaded        INTEGER NOT NULL DEFAULT 1 CHECK (is_downloaded IN (0, 1)),
    pinned_offline       INTEGER NOT NULL DEFAULT 0 CHECK (pinned_offline IN (0, 1)),
    last_access_ms       INTEGER,
    is_deleted           INTEGER NOT NULL DEFAULT 0 CHECK (is_deleted IN (0, 1)),
    deleted_at_ms        INTEGER,
    sync_status          TEXT NOT NULL DEFAULT 'PENDING_UPLOAD'
                         CHECK (sync_status IN ('SYNCED','PENDING_UPLOAD','PENDING_DOWNLOAD','CONFLICT','ERROR')),
    CHECK (is_downloaded = 1 OR local_sha256 IS NULL),
    CHECK ((is_deleted = 0 AND deleted_at_ms IS NULL) OR (is_deleted = 1 AND deleted_at_ms IS NOT NULL))
);
CREATE UNIQUE INDEX idx_files_active_path ON files(relative_path) WHERE is_deleted = 0;
CREATE INDEX idx_files_sync_status ON files(sync_status);
CREATE INDEX idx_files_parent      ON files(parent_folder_id);

CREATE TABLE outbox (
    id                    INTEGER PRIMARY KEY AUTOINCREMENT,
    op                    TEXT NOT NULL CHECK (op IN (
        'UPLOAD','UPLOAD_INDEX_CACHE','UPLOAD_READING_STATE','TRASH','UNTRASH',
        'MOVE_RENAME','CREATE_FOLDER','MOVE_FOLDER','TRASH_FOLDER','UNTRASH_FOLDER','UNPIN_REVISION'
    )),
    file_id               TEXT REFERENCES files(id) ON DELETE CASCADE,
    folder_id             TEXT REFERENCES drive_folders(drive_folder_id) ON UPDATE CASCADE,
    uploaded_sha256       TEXT,
    uploaded_size         INTEGER CHECK (uploaded_size IS NULL OR uploaded_size >= 0),
    payload_json          TEXT,
    resumable_session_uri TEXT,
    status                TEXT NOT NULL DEFAULT 'PENDING' CHECK (status IN ('PENDING','IN_FLIGHT','DONE','FAILED')),
    claimed_at_ms         INTEGER,
    attempts              INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_attempt_ms       INTEGER NOT NULL DEFAULT 0,
    last_error            TEXT,
    created_at_ms         INTEGER NOT NULL,
    CHECK (
        (status = 'IN_FLIGHT' AND claimed_at_ms IS NOT NULL)
        OR (status <> 'IN_FLIGHT' AND claimed_at_ms IS NULL)
    ),
    CHECK (
        (op IN ('CREATE_FOLDER','MOVE_FOLDER','TRASH_FOLDER','UNTRASH_FOLDER') AND folder_id IS NOT NULL AND file_id IS NULL)
        OR (op = 'UPLOAD_READING_STATE' AND file_id IS NULL AND folder_id IS NULL)
        OR (op NOT IN ('CREATE_FOLDER','MOVE_FOLDER','TRASH_FOLDER','UNTRASH_FOLDER','UPLOAD_READING_STATE') AND file_id IS NOT NULL AND folder_id IS NULL)
    )
);
CREATE INDEX idx_outbox_ready     ON outbox(status, next_attempt_ms);
CREATE INDEX idx_outbox_file_id   ON outbox(file_id, id);
CREATE INDEX idx_outbox_folder_id ON outbox(folder_id);
CREATE UNIQUE INDEX idx_outbox_readstate ON outbox(op)            WHERE status = 'PENDING' AND op = 'UPLOAD_READING_STATE';
CREATE UNIQUE INDEX idx_outbox_folder    ON outbox(folder_id, op) WHERE status = 'PENDING' AND folder_id IS NOT NULL;
CREATE UNIQUE INDEX idx_outbox_unpin     ON outbox(file_id)       WHERE status = 'PENDING' AND op = 'UNPIN_REVISION';
CREATE UNIQUE INDEX idx_outbox_idxcache  ON outbox(file_id)       WHERE status = 'PENDING' AND op = 'UPLOAD_INDEX_CACHE';

CREATE VIRTUAL TABLE files_fts_meta USING fts5(
    filename,
    relative_path,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE VIRTUAL TABLE files_fts_body USING fts5(
    extracted_text,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TABLE indexing_rules (
    extension   TEXT PRIMARY KEY,
    enabled     INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    ocr_enabled INTEGER NOT NULL DEFAULT 0 CHECK (ocr_enabled IN (0, 1))
);

CREATE TABLE app_settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE index_queue (
    file_id         TEXT PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    content_sha256  TEXT NOT NULL,
    status          TEXT NOT NULL DEFAULT 'PENDING'
                    CHECK (status IN ('PENDING','INDEXING','INDEXED','SKIPPED_BY_RULE','SKIPPED_BY_BUDGET','FAILED')),
    is_truncated    INTEGER NOT NULL DEFAULT 0 CHECK (is_truncated IN (0, 1)),
    extract_source  TEXT NOT NULL DEFAULT 'native' CHECK (extract_source IN ('native','ocr')),
    extracted_chars INTEGER CHECK (extracted_chars IS NULL OR extracted_chars >= 0),
    needs_ocr       INTEGER NOT NULL DEFAULT 0 CHECK (needs_ocr IN (0, 1)),
    attempts        INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    retry_after_ms  INTEGER NOT NULL DEFAULT 0,
    claimed_at_ms   INTEGER,
    last_error      TEXT,
    updated_at_ms   INTEGER NOT NULL,
    CHECK (
        (status = 'INDEXING' AND claimed_at_ms IS NOT NULL)
        OR (status <> 'INDEXING' AND claimed_at_ms IS NULL)
    )
);
CREATE INDEX idx_index_queue_ready
    ON index_queue(retry_after_ms, updated_at_ms, file_id)
    WHERE status = 'PENDING';

CREATE TABLE reading_progress (
    file_id       TEXT PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    position_ref  TEXT NOT NULL,
    percent       REAL NOT NULL DEFAULT 0.0 CHECK (percent >= 0.0 AND percent <= 100.0),
    updated_at_ms INTEGER NOT NULL,
    device_id     TEXT NOT NULL
);

CREATE TABLE conflicts (
    id               TEXT PRIMARY KEY,
    original_file_id TEXT NOT NULL REFERENCES files(id) ON DELETE RESTRICT,
    conflict_file_id TEXT REFERENCES files(id) ON DELETE RESTRICT,
    conflict_type    TEXT NOT NULL CHECK (conflict_type IN (
        'EDIT_VS_EDIT','EDIT_VS_DELETE','CREATE_VS_CREATE','RENAME_VS_RENAME','RENAME_VS_EDIT'
    )),
    detected_at_ms   INTEGER NOT NULL,
    resolved         INTEGER NOT NULL DEFAULT 0 CHECK (resolved IN (0, 1)),
    CHECK (conflict_file_id IS NULL OR conflict_file_id <> original_file_id),
    CHECK (conflict_type <> 'EDIT_VS_DELETE' OR conflict_file_id IS NULL)
);
CREATE INDEX idx_conflicts_orig ON conflicts(original_file_id);
CREATE INDEX idx_conflicts_conf ON conflicts(conflict_file_id);

CREATE TABLE sync_cursors (
    provider         TEXT PRIMARY KEY,
    start_page_token TEXT,
    last_sync_ms     INTEGER,
    last_gc_ms       INTEGER
);

CREATE TABLE external_open_sessions (
    file_id         TEXT PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    pre_open_sha256 TEXT NOT NULL,
    opened_at_ms    INTEGER NOT NULL,
    session_dir     TEXT NOT NULL
);
