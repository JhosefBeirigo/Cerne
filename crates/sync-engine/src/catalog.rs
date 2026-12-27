//! Envelopes versionados de catálogo (`kind=2`) e progresso de leitura (`kind=3`).

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use vault_crypto::{
    CATALOG_MAX_PLAINTEXT_LEN, ContainerHeader, ContainerKind, Dek, DeviceObjectKind, NameKey,
    READING_MAX_PLAINTEXT_LEN, VaultCryptoError, decrypt_container, derive_device_object_name,
    encrypt_container,
};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

pub const MAX_HISTORY_LEN: usize = 64;
pub const GC_KEPT_HISTORY_LEN: usize = 5;
pub const MAX_DEVICE_LABEL_BYTES: usize = 128;
pub const MAX_DRIVE_ID_BYTES: usize = 256;
pub const MAX_POSITION_REF_BYTES: usize = 1024;

/// Relógio lógico híbrido serializável em `postcard` (espelha `core_domain::Hlc`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Zeroize)]
pub struct CatalogHlc {
    pub wall_ms: u64,
    pub counter: u32,
    pub node: [u8; 16],
}

impl fmt::Debug for CatalogHlc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogHlc")
            .field("wall_ms", &self.wall_ms)
            .field("counter", &self.counter)
            .field("node", &"<redacted>")
            .finish()
    }
}

impl CatalogHlc {
    pub fn new(wall_ms: u64, counter: u32, node: [u8; 16]) -> Self {
        Self {
            wall_ms,
            counter,
            node,
        }
    }
}

/// Marcador de remoção (tombstone) preservando `history` para convergência.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
pub struct DeletedMarker {
    pub deleted_after_blob: [u8; 16],
    pub hlc: CatalogHlc,
}

impl fmt::Debug for DeletedMarker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeletedMarker")
            .field("deleted_after_blob", &"<redacted>")
            .field("hlc", &self.hlc)
            .finish()
    }
}

/// Entrada de catálogo do Cofre (UUIDs sempre em `[u8; 16]`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
pub struct CatalogEntry {
    pub entry_uuid: [u8; 16],
    pub logical_path: String,
    pub path_hlc: CatalogHlc,
    pub head_blob_uuid: [u8; 16],
    pub head_blob_drive_id: Option<String>,
    pub content_hlc: CatalogHlc,
    pub history: Vec<[u8; 16]>,
    pub deleted: Option<DeletedMarker>,
}

impl fmt::Debug for CatalogEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogEntry")
            .field("entry_uuid", &"<redacted>")
            .field("logical_path", &"<redacted>")
            .field("path_hlc", &self.path_hlc)
            .field("head_blob_uuid", &"<redacted>")
            .field("has_drive_id", &self.head_blob_drive_id.is_some())
            .field("content_hlc", &self.content_hlc)
            .field("history_len", &self.history.len())
            .field("is_deleted", &self.deleted.is_some())
            .finish()
    }
}

/// Catálogo cifrado por dispositivo (`kind=2`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct CatalogV1 {
    pub vault_device_id: [u8; 16],
    pub device_label: String,
    pub entries: Vec<CatalogEntry>,
}

impl fmt::Debug for CatalogV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogV1")
            .field("vault_device_id", &"<redacted>")
            .field("device_label", &"<redacted>")
            .field("entries_len", &self.entries.len())
            .finish()
    }
}

/// Envelope versionado de catálogo serializado em `postcard`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
pub enum CatalogEnvelope {
    V1(CatalogV1),
}

#[derive(Serialize)]
enum CatalogEnvelopeRef<'a> {
    V1(&'a CatalogV1),
}

/// Item de progresso de leitura por entrada.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
pub struct ReadingItem {
    pub entry_uuid: [u8; 16],
    pub position_ref: String,
    pub percent: u8,
    pub updated_hlc: CatalogHlc,
}

impl fmt::Debug for ReadingItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadingItem")
            .field("entry_uuid", &"<redacted>")
            .field("position_ref", &"<redacted>")
            .field("percent", &self.percent)
            .field("updated_hlc", &self.updated_hlc)
            .finish()
    }
}

/// Progresso de leitura cifrado por dispositivo (`kind=3`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct ReadingV1 {
    pub vault_device_id: [u8; 16],
    pub items: Vec<ReadingItem>,
}

impl fmt::Debug for ReadingV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadingV1")
            .field("vault_device_id", &"<redacted>")
            .field("items_len", &self.items.len())
            .finish()
    }
}

/// Envelope versionado de leitura serializado em `postcard`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
pub enum ReadingEnvelope {
    V1(ReadingV1),
}

#[derive(Serialize)]
enum ReadingEnvelopeRef<'a> {
    V1(&'a ReadingV1),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncEngineError {
    Crypto(VaultCryptoError),
    InvalidEnvelope,
    UnsupportedCatalogVersion(u64),
    UnsupportedReadingVersion(u64),
    HistoryTooLong(usize),
    DuplicateHistoryBlob,
    DuplicateEntry([u8; 16]),
    InvalidTombstoneHead,
    InvalidPath(String),
    InvalidField(&'static str),
    InvalidPercent(u8),
    PayloadTooLarge,
    DeviceObjectIdMismatch,
    ProviderUnauthorized,
    ProviderInvalidGrant,
    ProviderNotFound,
    ProviderQuotaExceeded,
    ProviderCursorExpired,
    ProviderUploadSessionExpired,
    ProviderRateLimited { retry_after_secs: Option<u64> },
    Provider(String),
}

impl fmt::Display for SyncEngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Crypto(e) => write!(f, "erro criptográfico: {e}"),
            Self::InvalidEnvelope => write!(f, "envelope postcard inválido"),
            Self::UnsupportedCatalogVersion(v) => {
                write!(f, "versão interna desconhecida de catálogo: {v}")
            }
            Self::UnsupportedReadingVersion(v) => {
                write!(f, "versão interna desconhecida de leitura: {v}")
            }
            Self::HistoryTooLong(n) => write!(f, "history excede {MAX_HISTORY_LEN} itens: {n}"),
            Self::DuplicateHistoryBlob => {
                write!(f, "history contém duplicata ou o próprio head_blob_uuid")
            }
            Self::DuplicateEntry(_) => write!(f, "entry_uuid duplicado no mesmo envelope"),
            Self::InvalidTombstoneHead => {
                write!(
                    f,
                    "tombstone deve manter head_blob_uuid == deleted_after_blob"
                )
            }
            Self::InvalidPath(msg) => write!(f, "logical_path inválido: {msg}"),
            Self::InvalidField(msg) => write!(f, "campo inválido: {msg}"),
            Self::InvalidPercent(p) => write!(f, "percent fora de 0..=100: {p}"),
            Self::PayloadTooLarge => write!(f, "payload excede o teto permitido"),
            Self::DeviceObjectIdMismatch => {
                write!(
                    f,
                    "vault_device_id não corresponde ao object_id do cabeçalho"
                )
            }
            Self::ProviderUnauthorized => write!(f, "provedor remoto: token inválido ou expirado"),
            Self::ProviderInvalidGrant => write!(f, "provedor remoto: grant OAuth revogado"),
            Self::ProviderNotFound => write!(f, "provedor remoto: recurso não encontrado"),
            Self::ProviderQuotaExceeded => {
                write!(f, "provedor remoto: cota de armazenamento excedida")
            }
            Self::ProviderCursorExpired => write!(f, "provedor remoto: cursor/token expirado"),
            Self::ProviderUploadSessionExpired => {
                write!(f, "provedor remoto: sessão de upload expirada")
            }
            Self::ProviderRateLimited { retry_after_secs } => match retry_after_secs {
                Some(s) => write!(f, "provedor remoto: rate limited (aguardar {s}s)"),
                None => write!(f, "provedor remoto: rate limited"),
            },
            Self::Provider(msg) => write!(f, "erro no provedor remoto: {msg}"),
        }
    }
}

impl std::error::Error for SyncEngineError {}

impl From<VaultCryptoError> for SyncEngineError {
    fn from(value: VaultCryptoError) -> Self {
        Self::Crypto(value)
    }
}

fn has_control_char(s: &str) -> bool {
    s.chars().any(|c| c.is_control())
}

fn decode_varint_u64(input: &[u8]) -> Option<u64> {
    let mut out: u64 = 0;
    for (i, &b) in input.iter().take(10).enumerate() {
        let shift = i * 7;
        if shift >= 64 {
            return None;
        }
        out |= u64::from(b & 0x7F) << shift;
        if b & 0x80 == 0 {
            return Some(out);
        }
    }
    None
}

pub fn validate_catalog(catalog: &CatalogV1) -> Result<(), SyncEngineError> {
    if catalog.device_label.len() > MAX_DEVICE_LABEL_BYTES
        || has_control_char(&catalog.device_label)
    {
        return Err(SyncEngineError::InvalidField("device_label"));
    }
    let mut seen_entries = BTreeSet::new();
    for entry in &catalog.entries {
        if !seen_entries.insert(entry.entry_uuid) {
            return Err(SyncEngineError::DuplicateEntry(entry.entry_uuid));
        }
        if entry.history.len() > MAX_HISTORY_LEN {
            return Err(SyncEngineError::HistoryTooLong(entry.history.len()));
        }
        let mut seen_hist = BTreeSet::new();
        seen_hist.insert(entry.head_blob_uuid);
        for &h in &entry.history {
            if !seen_hist.insert(h) {
                return Err(SyncEngineError::DuplicateHistoryBlob);
            }
        }
        if let Some(ref marker) = entry.deleted {
            if entry.head_blob_uuid != marker.deleted_after_blob {
                return Err(SyncEngineError::InvalidTombstoneHead);
            }
        }
        if let Some(ref drive_id) = entry.head_blob_drive_id {
            if drive_id.len() > MAX_DRIVE_ID_BYTES || has_control_char(drive_id) {
                return Err(SyncEngineError::InvalidField("head_blob_drive_id"));
            }
        }
        core_domain::validate_logical_path(&entry.logical_path)
            .map_err(|e| SyncEngineError::InvalidPath(e.to_string()))?;
    }
    Ok(())
}

pub fn validate_reading(reading: &ReadingV1) -> Result<(), SyncEngineError> {
    let mut seen = BTreeSet::new();
    for item in &reading.items {
        if !seen.insert(item.entry_uuid) {
            return Err(SyncEngineError::DuplicateEntry(item.entry_uuid));
        }
        if item.percent > 100 {
            return Err(SyncEngineError::InvalidPercent(item.percent));
        }
        if item.position_ref.len() > MAX_POSITION_REF_BYTES || has_control_char(&item.position_ref)
        {
            return Err(SyncEngineError::InvalidField("position_ref"));
        }
    }
    Ok(())
}

/// Cifra `CatalogV1` em contêiner `CVCT` (`kind=2`) sem clonar o catálogo e com checagem prévia de teto.
pub fn encode_catalog(
    dek: &Dek,
    name_key: &NameKey,
    seq: u64,
    catalog: &CatalogV1,
) -> Result<(ContainerHeader, Vec<u8>), SyncEngineError> {
    validate_catalog(catalog)?;
    let object_id = derive_device_object_name(
        name_key,
        &catalog.vault_device_id,
        DeviceObjectKind::Catalog,
    );
    let env = CatalogEnvelopeRef::V1(catalog);
    let ser_len = postcard::experimental::serialized_size(&env)
        .map_err(|_| SyncEngineError::InvalidEnvelope)?;
    if ser_len as u64 > CATALOG_MAX_PLAINTEXT_LEN {
        return Err(SyncEngineError::PayloadTooLarge);
    }
    let mut buf = Vec::new();
    buf.try_reserve_exact(ser_len)
        .map_err(|_| SyncEngineError::Crypto(VaultCryptoError::AllocationFailed))?;
    buf.resize(ser_len, 0);
    let mut payload = Zeroizing::new(buf);
    let written = postcard::to_slice(&env, &mut payload)
        .map_err(|_| SyncEngineError::InvalidEnvelope)?
        .len();
    let (hdr, ct) = encrypt_container(
        dek,
        ContainerKind::Catalog,
        object_id,
        seq,
        &payload[..written],
    )?;
    Ok((hdr, ct))
}

/// Decifra e valida um contêiner `CVCT` (`kind=2`), conferindo variante interna e `object_id`.
pub fn decode_catalog(
    dek: &Dek,
    name_key: &NameKey,
    expected_object_id: &[u8; 16],
    container: &[u8],
) -> Result<(ContainerHeader, CatalogV1), SyncEngineError> {
    let (hdr, pt) = decrypt_container(dek, ContainerKind::Catalog, expected_object_id, container)?;
    if let Some(disc) = decode_varint_u64(pt.as_slice()) {
        if disc != 0 {
            return Err(SyncEngineError::UnsupportedCatalogVersion(disc));
        }
    }
    let (env, rest) = postcard::take_from_bytes::<CatalogEnvelope>(pt.as_slice())
        .map_err(|_| SyncEngineError::InvalidEnvelope)?;
    if !rest.is_empty() {
        return Err(SyncEngineError::InvalidEnvelope);
    }
    let CatalogEnvelope::V1(catalog) = env;
    let derived_id = derive_device_object_name(
        name_key,
        &catalog.vault_device_id,
        DeviceObjectKind::Catalog,
    );
    if &derived_id != expected_object_id || hdr.object_id != derived_id {
        return Err(SyncEngineError::DeviceObjectIdMismatch);
    }
    validate_catalog(&catalog)?;
    Ok((hdr, catalog))
}

/// Cifra `ReadingV1` em contêiner `CVRD` (`kind=3`) sem clonar o struct e com checagem prévia de teto.
pub fn encode_reading(
    dek: &Dek,
    name_key: &NameKey,
    seq: u64,
    reading: &ReadingV1,
) -> Result<(ContainerHeader, Vec<u8>), SyncEngineError> {
    validate_reading(reading)?;
    let object_id = derive_device_object_name(
        name_key,
        &reading.vault_device_id,
        DeviceObjectKind::Reading,
    );
    let env = ReadingEnvelopeRef::V1(reading);
    let ser_len = postcard::experimental::serialized_size(&env)
        .map_err(|_| SyncEngineError::InvalidEnvelope)?;
    if ser_len as u64 > READING_MAX_PLAINTEXT_LEN {
        return Err(SyncEngineError::PayloadTooLarge);
    }
    let mut buf = Vec::new();
    buf.try_reserve_exact(ser_len)
        .map_err(|_| SyncEngineError::Crypto(VaultCryptoError::AllocationFailed))?;
    buf.resize(ser_len, 0);
    let mut payload = Zeroizing::new(buf);
    let written = postcard::to_slice(&env, &mut payload)
        .map_err(|_| SyncEngineError::InvalidEnvelope)?
        .len();
    let (hdr, ct) = encrypt_container(
        dek,
        ContainerKind::Reading,
        object_id,
        seq,
        &payload[..written],
    )?;
    Ok((hdr, ct))
}

/// Decifra e valida um contêiner `CVRD` (`kind=3`), conferindo variante interna e `object_id`.
pub fn decode_reading(
    dek: &Dek,
    name_key: &NameKey,
    expected_object_id: &[u8; 16],
    container: &[u8],
) -> Result<(ContainerHeader, ReadingV1), SyncEngineError> {
    let (hdr, pt) = decrypt_container(dek, ContainerKind::Reading, expected_object_id, container)?;
    if let Some(disc) = decode_varint_u64(pt.as_slice()) {
        if disc != 0 {
            return Err(SyncEngineError::UnsupportedReadingVersion(disc));
        }
    }
    let (env, rest) = postcard::take_from_bytes::<ReadingEnvelope>(pt.as_slice())
        .map_err(|_| SyncEngineError::InvalidEnvelope)?;
    if !rest.is_empty() {
        return Err(SyncEngineError::InvalidEnvelope);
    }
    let ReadingEnvelope::V1(reading) = env;
    let derived_id = derive_device_object_name(
        name_key,
        &reading.vault_device_id,
        DeviceObjectKind::Reading,
    );
    if &derived_id != expected_object_id || hdr.object_id != derived_id {
        return Err(SyncEngineError::DeviceObjectIdMismatch);
    }
    validate_reading(&reading)?;
    Ok((hdr, reading))
}
