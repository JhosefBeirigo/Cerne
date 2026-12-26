//! Criptografia do Cofre E2EE do Cerne (v1).
//!
//! - Header `CVHD` (226 bytes, imutável, versionado)
//! - Recovery Key de 256 bits em Crockford Base32 com checksum de 16 bits (55 chars, 11×5)
//! - Contêiner STREAM (`CVLT`/`CVCT`/`CVRD`/`CVSG`, cabeçalho fixo de 64 B, XChaCha20-Poly1305)
//! - Padding Padmé com piso de 4096 bytes e `content_len` cifrado no chunk 0

pub mod container;
pub mod header;
pub mod recovery;

use std::fmt;

pub use container::{
    CONTAINER_HEADER_LEN, ContainerHeader, ContainerKind, DEFAULT_CHUNK_SIZE, MIN_PLAINTEXT_LEN,
    POLY1305_TAG_LEN, decrypt_container, encrypt_container, padme_len,
    padded_plaintext_len, read_plaintext_range,
};
pub use header::{
    ARGON2_DEFAULT_M_KIB, ARGON2_DEFAULT_P, ARGON2_DEFAULT_T, ARGON2_MAX_M_KIB, ARGON2_MAX_P,
    ARGON2_MAX_T, ARGON2_MIN_M_KIB, ARGON2_MIN_P, ARGON2_MIN_T, Argon2Params, HEADER_LEN,
    UnlockedHeader, VaultHeader, parse_header_filename_version,
};
pub use recovery::{RecoveryKey, decode_recovery_key, encode_recovery_key};

/// Chave mestra de dados (DEK) protegida com zeroize ao sair de escopo.
pub type Dek = zeroize::Zeroizing<[u8; 32]>;

/// Chave de encapsulamento derivada da senha (KEK) protegida com zeroize.
pub type Kek = zeroize::Zeroizing<[u8; 32]>;

/// Chave derivada da Recovery Key (RKW) protegida com zeroize.
pub type Rkw = zeroize::Zeroizing<[u8; 32]>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultCryptoError {
    InvalidMagic,
    UnsupportedFormatVersion(u16),
    UnsupportedDekId(u32),
    InvalidHeaderLength(usize),
    InvalidHeaderFlags(u8),
    InvalidChunkSize(u32),
    InvalidContainerKind(u8),
    HeaderVersionMismatch { filename: u64, binary: u64 },
    HeaderVersionDowngrade { found: u64, hwm: u64 },
    InvalidArgon2Params(&'static str),
    KeyDerivationFailed,
    AuthenticationFailed,
    InvalidRecoveryKey(&'static str),
    InvalidContainerGeometry,
    InvalidPadding,
    TrailingBytes,
    Overflow,
    ObjectIdMismatch,
    RangeOutOfBounds,
}

impl fmt::Display for VaultCryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMagic => write!(f, "magic inválido"),
            Self::UnsupportedFormatVersion(v) => write!(f, "format_version não suportada: {v}"),
            Self::UnsupportedDekId(id) => write!(f, "dek_id não suportado: {id}"),
            Self::InvalidHeaderLength(n) => write!(f, "tamanho de header inválido: {n}"),
            Self::InvalidHeaderFlags(fl) => write!(f, "flags de cabeçalho inválidas: {fl}"),
            Self::InvalidChunkSize(cs) => write!(f, "chunk_size inválido: {cs}"),
            Self::InvalidContainerKind(k) => write!(f, "kind de contêiner inválido: {k}"),
            Self::HeaderVersionMismatch { filename, binary } => write!(
                f,
                "header_version do nome ({filename}) diverge do binário ({binary})"
            ),
            Self::HeaderVersionDowngrade { found, hwm } => write!(
                f,
                "header_version ({found}) menor que o high-water mark ({hwm})"
            ),
            Self::InvalidArgon2Params(msg) => write!(f, "parâmetros Argon2id inválidos: {msg}"),
            Self::KeyDerivationFailed => write!(f, "falha na derivação de chave"),
            Self::AuthenticationFailed => write!(f, "falha de autenticação criptográfica"),
            Self::InvalidRecoveryKey(msg) => write!(f, "Recovery Key inválida: {msg}"),
            Self::InvalidContainerGeometry => write!(f, "geometria de contêiner inválida"),
            Self::InvalidPadding => write!(f, "padding inválido ou não-zero"),
            Self::TrailingBytes => write!(f, "bytes extras após o final do arquivo"),
            Self::Overflow => write!(f, "overflow aritmético"),
            Self::ObjectIdMismatch => write!(f, "object_id diverge do esperado"),
            Self::RangeOutOfBounds => write!(f, "intervalo de leitura fora dos limites"),
        }
    }
}

impl std::error::Error for VaultCryptoError {}

/// Deriva `name_key` da `DEK` para nomes de catálogo/leitura desvinculados de `vault_device_id`.
pub fn derive_name_key(dek: &[u8; 32]) -> zeroize::Zeroizing<[u8; 32]> {
    zeroize::Zeroizing::new(blake3::derive_key("cerne-vault-name-key-v1", dek))
}

/// Deriva `state_key` para `vault_state.enc`.
pub fn derive_state_key(dek: &[u8; 32]) -> zeroize::Zeroizing<[u8; 32]> {
    zeroize::Zeroizing::new(blake3::derive_key("cerne-vault-state-v1", dek))
}

/// Deriva `staging_key` para arquivos locais em `vault_staging/`.
pub fn derive_staging_key(dek: &[u8; 32]) -> zeroize::Zeroizing<[u8; 32]> {
    zeroize::Zeroizing::new(blake3::derive_key("cerne-vault-staging-v1", dek))
}

/// Deriva o nome ofuscado (16 B) de `catalog/` (`is_catalog = true`) ou `reading/` (`false`).
pub fn derive_device_object_name(
    name_key: &[u8; 32],
    vault_device_id: &[u8; 16],
    is_catalog: bool,
) -> [u8; 16] {
    let ctx = if is_catalog {
        "cerne-vault-cat-name-v1"
    } else {
        "cerne-vault-read-name-v1"
    };
    let mut material = [0u8; 48];
    material[..32].copy_from_slice(name_key);
    material[32..].copy_from_slice(vault_device_id);
    let derived = blake3::derive_key(ctx, &material);
    let mut out = [0u8; 16];
    out.copy_from_slice(&derived[..16]);
    out
}

/// Deriva `entry_uuid` determinístico de conflito `EDIT_VS_EDIT` no Cofre
/// (bits UUIDv4 `0x4_` no byte 6 e variante RFC 4122/9562 `10xx` no byte 8).
pub fn derive_vault_conflict_entry_id(
    entry_uuid: &[u8; 16],
    loser_blob_uuid: &[u8; 16],
) -> [u8; 16] {
    let mut material = [0u8; 32];
    material[..16].copy_from_slice(entry_uuid);
    material[16..].copy_from_slice(loser_blob_uuid);
    let derived = blake3::derive_key("cerne-vault-conflict-id-v1", &material);
    let mut id = [0u8; 16];
    id.copy_from_slice(&derived[..16]);
    id[6] = (id[6] & 0x0F) | 0x40;
    id[8] = (id[8] & 0x3F) | 0x80;
    id
}
