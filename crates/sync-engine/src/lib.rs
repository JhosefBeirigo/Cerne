//! Motor de sincronização, envelopes cifrados de catálogo/leitura e merge determinístico do Cofre.

pub mod catalog;
pub mod merge;
pub mod provider;

pub use catalog::{
    CatalogEntry, CatalogEnvelope, CatalogHlc, CatalogV1, DeletedMarker, GC_KEPT_HISTORY_LEN,
    MAX_HISTORY_LEN, ReadingEnvelope, ReadingItem, ReadingV1, SyncEngineError, decode_catalog,
    decode_reading, encode_catalog, encode_reading, validate_catalog, validate_reading,
};
pub use merge::{compute_orphan_blobs, live_blob_uuids, merge_catalogs, merge_readings};
pub use provider::{MockSyncProvider, RemoteFileMeta, SyncProvider};
