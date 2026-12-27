//! Criptografia do Cofre E2EE do Cerne (v1).
//!
//! - Header `CVHD` (226 bytes, imutável, versionado)
//! - Recovery Key de 256 bits em Crockford Base32 com checksum de 16 bits (55 chars, 11×5)
//! - Contêiner STREAM (`CVLT`/`CVCT`/`CVRD`/`CVSG`, cabeçalho fixo de 64 B, XChaCha20-Poly1305)
//! - Padding Padmé com piso de 4096 bytes e `content_len` cifrado no chunk 0

pub mod container;
pub mod header;
pub mod reader;
pub mod recovery;
pub mod state;

use std::fmt;

use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

pub use container::{
    CATALOG_MAX_ENCRYPTED_LEN, CATALOG_MAX_PLAINTEXT_LEN, CHUNK_STRIDE, CONTAINER_FORMAT_VERSION,
    CONTAINER_HEADER_LEN, ContainerHeader, ContainerKind, DEFAULT_CHUNK_SIZE, MIN_CONTAINER_LEN,
    MIN_PLAINTEXT_LEN, POLY1305_TAG_LEN, READING_MAX_ENCRYPTED_LEN, READING_MAX_PLAINTEXT_LEN,
    decrypt_container, encrypt_container, padded_plaintext_len, padme_len, read_plaintext_range,
};
pub use header::{
    ARGON2_DEFAULT_M_KIB, ARGON2_DEFAULT_P, ARGON2_DEFAULT_T, ARGON2_MAX_M_KIB, ARGON2_MAX_P,
    ARGON2_MAX_T, ARGON2_MIN_M_KIB, ARGON2_MIN_P, ARGON2_MIN_T, Argon2Params, DEK_ID_V1,
    HEADER_FORMAT_VERSION, HEADER_LEN, UnlockedHeader, VaultHeader, parse_header_filename_version,
};
pub use reader::{ContainerReader, chunk_physical_offset};
pub use recovery::{RecoveryKey, decode_recovery_key, encode_recovery_key};
pub use state::{
    DeviceKindHwm, OrphanEntry, STATE_AAD_LEN, STATE_FORMAT_VERSION, STATE_HEADER_LEN, STATE_MAGIC,
    STATE_MAX_BYTES, STATE_TAG_LEN, StagingEntry, VaultStateEnvelope, VaultStateV1,
    VaultUploadItem, decrypt_state, encrypt_state, load_state, save_state_atomic,
};

macro_rules! define_secret_key {
    ($name:ident, $doc:expr) => {
        #[doc = $doc]
        #[derive(Zeroize, ZeroizeOnDrop)]
        pub struct $name([u8; 32]);

        impl $name {
            pub fn from_bytes(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }

            pub fn as_bytes(&self) -> &[u8; 32] {
                &self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "(<redacted>)"))
            }
        }
    };
}

define_secret_key!(
    Dek,
    "Chave mestra de dados (DEK) zeroizada no drop e sem Copy/Clone."
);
define_secret_key!(
    Kek,
    "Chave de encapsulamento derivada da senha (KEK) zeroizada no drop e sem Copy/Clone."
);
define_secret_key!(
    Rkw,
    "Chave derivada da Recovery Key (RKW) zeroizada no drop e sem Copy/Clone."
);
define_secret_key!(
    NameKey,
    "Chave derivada da DEK para ofuscação de nomes de catálogo/leitura."
);
define_secret_key!(StateKey, "Chave derivada da DEK para `vault_state.enc`.");
define_secret_key!(
    StagingKey,
    "Chave derivada da DEK para arquivos locais em `vault_staging/`."
);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultCryptoError {
    InvalidMagic,
    UnsupportedFormatVersion(u16),
    UnsupportedDekId(u32),
    InvalidHeaderLength(usize),
    InvalidHeaderFilename,
    InvalidHeaderVersion,
    InvalidHeaderFlags(u8),
    InvalidChunkSize(u32),
    InvalidContainerKind(u8),
    KindMismatch {
        expected: ContainerKind,
        found: ContainerKind,
    },
    InvalidSequence(u64),
    ContainerTooLarge,
    HeaderVersionMismatch {
        filename: u64,
        binary: u64,
    },
    HeaderVersionDowngrade {
        found: u64,
        hwm: u64,
    },
    InvalidArgon2Params(&'static str),
    Argon2ConfirmationRequired {
        m_kib: u32,
        t: u32,
    },
    MissingSessionKek,
    KeyDerivationFailed,
    AuthenticationFailed,
    InvalidRecoveryKey(&'static str),
    InvalidContainerGeometry,
    InvalidPadding,
    Overflow,
    ObjectIdMismatch,
    RangeOutOfBounds,
    AllocationFailed,
    StateTooLarge,
    InvalidStateFormat,
    UnsupportedStateVersion(u64),
    RandomFailed,
    EncryptionFailed,
    SequenceRollback {
        found: u64,
        hwm: u64,
    },
    SequenceEquivocation {
        seq: u64,
    },
    IoError,
}

impl fmt::Display for VaultCryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMagic => write!(f, "magic inválido"),
            Self::UnsupportedFormatVersion(v) => write!(f, "format_version não suportada: {v}"),
            Self::UnsupportedDekId(id) => write!(f, "dek_id não suportado: {id}"),
            Self::InvalidHeaderLength(n) => write!(f, "tamanho de header inválido: {n}"),
            Self::InvalidHeaderFilename => write!(f, "nome de arquivo de header inválido"),
            Self::InvalidHeaderVersion => write!(f, "header_version inválida (esperado >= 1)"),
            Self::InvalidHeaderFlags(fl) => write!(f, "flags de cabeçalho inválidas: {fl}"),
            Self::InvalidChunkSize(cs) => write!(f, "chunk_size inválido: {cs}"),
            Self::InvalidContainerKind(k) => write!(f, "kind de contêiner inválido: {k}"),
            Self::KindMismatch { expected, found } => {
                write!(
                    f,
                    "kind de contêiner divergente: esperado {expected:?}, encontrado {found:?}"
                )
            }
            Self::InvalidSequence(seq) => write!(f, "seq inválida para o kind do contêiner: {seq}"),
            Self::ContainerTooLarge => write!(f, "contêiner excede o teto permitido para seu kind"),
            Self::HeaderVersionMismatch { filename, binary } => write!(
                f,
                "header_version do nome ({filename}) diverge do binário ({binary})"
            ),
            Self::HeaderVersionDowngrade { found, hwm } => write!(
                f,
                "header_version ({found}) menor que o high-water mark ({hwm})"
            ),
            Self::InvalidArgon2Params(msg) => write!(f, "parâmetros Argon2id inválidos: {msg}"),
            Self::Argon2ConfirmationRequired { m_kib, t } => write!(
                f,
                "parâmetros Argon2id acima do teto automático (m={m_kib} KiB, t={t}); confirmação exigida"
            ),
            Self::MissingSessionKek => {
                write!(
                    f,
                    "sessão não possui KEK de senha para rotacionar a Recovery Key"
                )
            }
            Self::KeyDerivationFailed => write!(f, "falha na derivação de chave"),
            Self::AuthenticationFailed => write!(f, "falha de autenticação criptográfica"),
            Self::InvalidRecoveryKey(msg) => write!(f, "Recovery Key inválida: {msg}"),
            Self::InvalidContainerGeometry => write!(f, "geometria de contêiner inválida"),
            Self::InvalidPadding => write!(f, "padding inválido ou não-zero"),
            Self::Overflow => write!(f, "overflow aritmético"),
            Self::ObjectIdMismatch => write!(f, "object_id diverge do esperado"),
            Self::RangeOutOfBounds => write!(f, "intervalo de leitura fora dos limites"),
            Self::AllocationFailed => write!(f, "falha ao alocar memória"),
            Self::StateTooLarge => write!(f, "vault_state.enc excede o teto de 16 MiB"),
            Self::InvalidStateFormat => write!(f, "formato inválido de vault_state.enc"),
            Self::UnsupportedStateVersion(v) => {
                write!(f, "versão interna desconhecida de vault_state.enc: {v}")
            }
            Self::RandomFailed => write!(f, "falha ao obter entropia do sistema operacional"),
            Self::EncryptionFailed => write!(f, "falha ao cifrar dados"),
            Self::SequenceRollback { found, hwm } => {
                write!(f, "rollback de seq detectado: {found} < {hwm}")
            }
            Self::SequenceEquivocation { seq } => {
                write!(
                    f,
                    "equívoco de seq detectado: seq={seq} com digest divergente"
                )
            }
            Self::IoError => write!(f, "erro de E/S ao acessar arquivo do cofre"),
        }
    }
}

impl std::error::Error for VaultCryptoError {}

/// Deriva `NameKey` da `DEK` para nomes de catálogo/leitura desvinculados de `vault_device_id`.
pub fn derive_name_key(dek: &Dek) -> NameKey {
    let derived = Zeroizing::new(blake3::derive_key(
        "cerne-vault-name-key-v1",
        dek.as_bytes(),
    ));
    NameKey::from_bytes(*derived)
}

/// Deriva `StateKey` para `vault_state.enc`.
pub fn derive_state_key(dek: &Dek) -> StateKey {
    let derived = Zeroizing::new(blake3::derive_key("cerne-vault-state-v1", dek.as_bytes()));
    StateKey::from_bytes(*derived)
}

/// Deriva `StagingKey` para arquivos locais em `vault_staging/`.
pub fn derive_staging_key(dek: &Dek) -> StagingKey {
    let derived = Zeroizing::new(blake3::derive_key("cerne-vault-staging-v1", dek.as_bytes()));
    StagingKey::from_bytes(*derived)
}

/// Tipo de objeto ofuscado derivado de `name_key` + `vault_device_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceObjectKind {
    Catalog,
    Reading,
}

/// Deriva o nome ofuscado (16 B) de `catalog/` ou `reading/`.
pub fn derive_device_object_name(
    name_key: &NameKey,
    vault_device_id: &[u8; 16],
    kind: DeviceObjectKind,
) -> [u8; 16] {
    let ctx = match kind {
        DeviceObjectKind::Catalog => "cerne-vault-cat-name-v1",
        DeviceObjectKind::Reading => "cerne-vault-read-name-v1",
    };
    let mut material = Zeroizing::new([0u8; 48]);
    material[..32].copy_from_slice(name_key.as_bytes());
    material[32..].copy_from_slice(vault_device_id);
    let derived = Zeroizing::new(blake3::derive_key(ctx, material.as_ref()));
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
    let mut material = Zeroizing::new([0u8; 32]);
    material[..16].copy_from_slice(entry_uuid);
    material[16..].copy_from_slice(loser_blob_uuid);
    let derived = Zeroizing::new(blake3::derive_key(
        "cerne-vault-conflict-id-v1",
        material.as_ref(),
    ));
    let mut id = [0u8; 16];
    id.copy_from_slice(&derived[..16]);
    id[6] = (id[6] & 0x0F) | 0x40;
    id[8] = (id[8] & 0x3F) | 0x80;
    id
}
