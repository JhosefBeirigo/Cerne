//! Estado local cifrado do Cofre (`vault_state.enc`, formato `CVST`).
//!
//! Layout:
//! `magic "CVST"(4) || format_version u16(=1)(2) || nonce(24) || AEAD(state_key, nonce, payload)`
//! `AAD = magic(4) || format_version(2)` (6 bytes).
//! Payload serializado com `postcard` dentro de `enum VaultStateEnvelope { V1(VaultStateV1) }`.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use chacha20poly1305::aead::AeadInPlace;
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{ContainerKind, Rkw, StateKey, VaultCryptoError};

pub const STATE_MAGIC: &[u8; 4] = b"CVST";
pub const STATE_FORMAT_VERSION: u16 = 1;
pub const STATE_HEADER_LEN: usize = 4 + 2 + 24; // 30 bytes
pub const STATE_AAD_LEN: usize = 4 + 2; // 6 bytes
pub const STATE_TAG_LEN: usize = 16;
pub const STATE_MAX_BYTES: usize = 16 * 1024 * 1024; // 16 MiB
const STATE_MAX_PLAINTEXT: usize = STATE_MAX_BYTES - STATE_HEADER_LEN - STATE_TAG_LEN;

/// Registro de high-water mark por `(vault_device_id, kind)`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
pub struct DeviceKindHwm {
    pub vault_device_id: [u8; 16],
    /// `2` = Catalog, `3` = Reading.
    pub kind: u8,
    pub seq: u64,
    /// BLAKE3 dos bytes cifrados completos (incl. cabeçalho de 64 B).
    pub digest: [u8; 32],
}

impl fmt::Debug for DeviceKindHwm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceKindHwm")
            .field("vault_device_id", &"<redacted>")
            .field("kind", &self.kind)
            .field("seq", &self.seq)
            .field("digest", &"<redacted>")
            .finish()
    }
}

/// Mapeamento de arquivo local `vault_staging/<random>.enc` para metadados lógicos.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
pub struct StagingEntry {
    pub staging_id: [u8; 16],
    pub entry_uuid: [u8; 16],
    pub base_blob_uuid: Option<[u8; 16]>,
    pub logical_path: String,
}

impl fmt::Debug for StagingEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StagingEntry")
            .field("staging_id", &"<redacted>")
            .field("entry_uuid", &"<redacted>")
            .field("has_base_blob", &self.base_blob_uuid.is_some())
            .field("logical_path", &"<redacted>")
            .finish()
    }
}

/// Item da fila de upload do Cofre (para retry seguro sem recifrar com mesmo `seq`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
pub struct VaultUploadItem {
    pub object_id: [u8; 16],
    /// `1` = Blob, `2` = Catalog, `3` = Reading.
    pub kind: u8,
    pub seq: u64,
    pub drive_file_id: Option<String>,
    pub local_digest: [u8; 32],
}

impl fmt::Debug for VaultUploadItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultUploadItem")
            .field("object_id", &"<redacted>")
            .field("kind", &self.kind)
            .field("seq", &self.seq)
            .field("has_drive_file_id", &self.drive_file_id.is_some())
            .field("local_digest", &"<redacted>")
            .finish()
    }
}

/// Entrada de quarentena de GC de blobs órfãos (`server_time` em ms).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize)]
pub struct OrphanEntry {
    pub blob_uuid: [u8; 16],
    pub orphan_since_ms: u64,
}

impl fmt::Debug for OrphanEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OrphanEntry")
            .field("blob_uuid", &"<redacted>")
            .field("orphan_since_ms", &self.orphan_since_ms)
            .finish()
    }
}

/// Estrutura versionada do estado local do Cofre (v1).
#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct VaultStateV1 {
    pub vault_id: [u8; 16],
    pub vault_folder_id: Option<String>,
    pub vault_device_id: [u8; 16],
    pub device_label: String,
    /// Chave derivada da Recovery Key (32 B), permitindo trocar a senha sem redigitar a Recovery Key.
    pub rkw: [u8; 32],
    pub last_vault_sync_ms: Option<u64>,
    pub next_seq_catalog: u64,
    pub next_seq_reading: u64,
    pub catalog_drive_id: Option<String>,
    pub reading_drive_id: Option<String>,
    pub hwms: Vec<DeviceKindHwm>,
    pub header_hwm_version: u64,
    pub staging_map: Vec<StagingEntry>,
    pub upload_queue: Vec<VaultUploadItem>,
    pub orphan_since: Vec<OrphanEntry>,
    pub import_progress: Option<String>,
}

impl fmt::Debug for VaultStateV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultStateV1")
            .field("vault_id", &"<redacted>")
            .field("vault_device_id", &"<redacted>")
            .field("rkw", &"<redacted>")
            .field("header_hwm_version", &self.header_hwm_version)
            .field("next_seq_catalog", &self.next_seq_catalog)
            .field("next_seq_reading", &self.next_seq_reading)
            .field("hwms_len", &self.hwms.len())
            .field("staging_len", &self.staging_map.len())
            .field("upload_queue_len", &self.upload_queue.len())
            .field("orphan_since_len", &self.orphan_since.len())
            .finish()
    }
}

impl VaultStateV1 {
    pub fn rkw(&self) -> Rkw {
        Rkw::from_bytes(self.rkw)
    }

    pub fn set_rkw(&mut self, rkw: &Rkw) {
        self.rkw.copy_from_slice(rkw.as_bytes());
    }

    /// Valida invariantes estruturais de `hwms` (kind em `{2, 3}`, sem duplicatas) e `upload_queue` (`kind` em `{1, 2, 3}`).
    pub fn validate_invariants(&self) -> Result<(), VaultCryptoError> {
        if self.device_label.len() > 256 || self.device_label.chars().any(|c| c.is_control()) {
            return Err(VaultCryptoError::InvalidStateFormat);
        }
        for opt_id in [
            self.vault_folder_id.as_deref(),
            self.catalog_drive_id.as_deref(),
            self.reading_drive_id.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if opt_id.is_empty()
                || opt_id.len() > 256
                || opt_id.chars().any(|c| c.is_control())
            {
                return Err(VaultCryptoError::InvalidStateFormat);
            }
        }
        for (i, h) in self.hwms.iter().enumerate() {
            if !matches!(h.kind, 2 | 3) {
                return Err(VaultCryptoError::InvalidContainerKind(h.kind));
            }
            if self.hwms[..i]
                .iter()
                .any(|prev| prev.vault_device_id == h.vault_device_id && prev.kind == h.kind)
            {
                return Err(VaultCryptoError::InvalidStateFormat);
            }
        }
        for item in &self.upload_queue {
            if !matches!(item.kind, 1..=3) {
                return Err(VaultCryptoError::InvalidContainerKind(item.kind));
            }
        }
        Ok(())
    }

    /// Valida e avança `header_hwm_version` monotonicamente.
    pub fn check_and_update_header_hwm(&mut self, version: u64) -> Result<(), VaultCryptoError> {
        if version == 0 {
            return Err(VaultCryptoError::InvalidHeaderVersion);
        }
        if version < self.header_hwm_version {
            return Err(VaultCryptoError::HeaderVersionDowngrade {
                found: version,
                hwm: self.header_hwm_version,
            });
        }
        self.header_hwm_version = version;
        Ok(())
    }

    /// Valida e avança o HWM de `(vault_device_id, kind)` com proteção anti-rollback e anti-equívoco.
    /// - Rejeita `seq < hwm.seq` (`SequenceRollback`)
    /// - Rejeita `seq == hwm.seq && digest != hwm.digest` (`SequenceEquivocation`)
    /// - Idempotente se `seq == hwm.seq && digest == hwm.digest`.
    pub fn check_and_update_hwm(
        &mut self,
        vault_device_id: [u8; 16],
        kind: ContainerKind,
        seq: u64,
        digest: [u8; 32],
    ) -> Result<(), VaultCryptoError> {
        let kind_u8 = match kind {
            ContainerKind::Catalog => 2,
            ContainerKind::Reading => 3,
            other => return Err(VaultCryptoError::InvalidContainerKind(other as u8)),
        };

        if let Some(existing) = self
            .hwms
            .iter_mut()
            .find(|h| h.vault_device_id == vault_device_id && h.kind == kind_u8)
        {
            if seq < existing.seq {
                return Err(VaultCryptoError::SequenceRollback {
                    found: seq,
                    hwm: existing.seq,
                });
            }
            if seq == existing.seq {
                if digest != existing.digest {
                    return Err(VaultCryptoError::SequenceEquivocation { seq });
                }
                return Ok(());
            }
            existing.seq = seq;
            existing.digest = digest;
        } else {
            self.hwms.push(DeviceKindHwm {
                vault_device_id,
                kind: kind_u8,
                seq,
                digest,
            });
        }
        Ok(())
    }

    /// Aloca o próximo `seq` para `Catalog` ou `Reading`, garantindo que nunca reutiliza
    /// um `seq <= hwm.seq` já registrado para `(self.vault_device_id, kind)`.
    /// O chamador deve persistir via `save_state_atomic` antes do upload.
    pub fn reserve_next_seq(&mut self, kind: ContainerKind) -> Result<u64, VaultCryptoError> {
        let (kind_u8, slot) = match kind {
            ContainerKind::Catalog => (2u8, &mut self.next_seq_catalog),
            ContainerKind::Reading => (3u8, &mut self.next_seq_reading),
            other => return Err(VaultCryptoError::InvalidContainerKind(other as u8)),
        };

        let mut candidate = *slot;
        if let Some(hwm) = self
            .hwms
            .iter()
            .find(|h| h.vault_device_id == self.vault_device_id && h.kind == kind_u8)
        {
            if candidate <= hwm.seq {
                candidate = hwm.seq.checked_add(1).ok_or(VaultCryptoError::Overflow)?;
            }
        }
        *slot = candidate.checked_add(1).ok_or(VaultCryptoError::Overflow)?;
        Ok(candidate)
    }
}

/// Envelope versionado serializado em `postcard`.
#[derive(Debug, Serialize, Deserialize, Zeroize)]
pub enum VaultStateEnvelope {
    V1(VaultStateV1),
}

fn state_aad(format_version: u16) -> [u8; STATE_AAD_LEN] {
    let mut aad = [0u8; STATE_AAD_LEN];
    aad[0..4].copy_from_slice(STATE_MAGIC);
    aad[4..6].copy_from_slice(&format_version.to_le_bytes());
    aad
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

/// Cifra `VaultStateEnvelope` no formato `CVST` em buffer único limitado a 16 MiB (in-place AEAD).
pub fn encrypt_state(
    state_key: &StateKey,
    envelope: &VaultStateEnvelope,
) -> Result<Zeroizing<Vec<u8>>, VaultCryptoError> {
    let VaultStateEnvelope::V1(v1) = envelope;
    v1.validate_invariants()?;

    let ser_len = postcard::experimental::serialized_size(envelope)
        .map_err(|_| VaultCryptoError::InvalidStateFormat)?;
    if ser_len > STATE_MAX_PLAINTEXT {
        return Err(VaultCryptoError::StateTooLarge);
    }

    let total_len = STATE_HEADER_LEN
        .checked_add(ser_len)
        .and_then(|n| n.checked_add(STATE_TAG_LEN))
        .ok_or(VaultCryptoError::Overflow)?;
    if total_len > STATE_MAX_BYTES {
        return Err(VaultCryptoError::StateTooLarge);
    }

    let mut out_buf = Vec::new();
    out_buf
        .try_reserve_exact(total_len)
        .map_err(|_| VaultCryptoError::AllocationFailed)?;
    out_buf.resize(STATE_HEADER_LEN + ser_len, 0);
    let mut out = Zeroizing::new(out_buf);

    let aad = state_aad(STATE_FORMAT_VERSION);
    let mut nonce = [0u8; 24];
    rand::rngs::OsRng
        .try_fill_bytes(&mut nonce)
        .map_err(|_| VaultCryptoError::RandomFailed)?;

    out[0..STATE_AAD_LEN].copy_from_slice(&aad);
    out[STATE_AAD_LEN..STATE_HEADER_LEN].copy_from_slice(&nonce);

    let written = postcard::to_slice(envelope, &mut out[STATE_HEADER_LEN..])
        .map_err(|_| VaultCryptoError::InvalidStateFormat)?
        .len();
    out.truncate(STATE_HEADER_LEN + written);

    let cipher = XChaCha20Poly1305::new(state_key.as_bytes().into());
    let tag = cipher
        .encrypt_in_place_detached(
            XNonce::from_slice(&nonce),
            &aad,
            &mut out[STATE_HEADER_LEN..],
        )
        .map_err(|_| VaultCryptoError::EncryptionFailed)?;
    out.extend_from_slice(&tag);
    Ok(out)
}

/// Decifra e valida `vault_state.enc` (`CVST`), checando teto de 16 MiB antes de alocar/decifrar.
pub fn decrypt_state(
    state_key: &StateKey,
    bytes: &[u8],
) -> Result<VaultStateEnvelope, VaultCryptoError> {
    if bytes.len() > STATE_MAX_BYTES {
        return Err(VaultCryptoError::StateTooLarge);
    }
    if bytes.len() < STATE_HEADER_LEN {
        return Err(VaultCryptoError::InvalidHeaderLength(bytes.len()));
    }
    if bytes.len() < STATE_HEADER_LEN + STATE_TAG_LEN {
        return Err(VaultCryptoError::InvalidContainerGeometry);
    }
    if &bytes[0..4] != STATE_MAGIC {
        return Err(VaultCryptoError::InvalidMagic);
    }
    let format_version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if format_version != STATE_FORMAT_VERSION {
        return Err(VaultCryptoError::UnsupportedFormatVersion(format_version));
    }

    let aad = state_aad(format_version);
    let nonce = &bytes[6..30];
    let ct = &bytes[30..];
    let pt_len = ct.len() - STATE_TAG_LEN;
    let mut pt_buf = Vec::new();
    pt_buf
        .try_reserve_exact(pt_len)
        .map_err(|_| VaultCryptoError::AllocationFailed)?;
    pt_buf.extend_from_slice(&ct[..pt_len]);
    let mut pt = Zeroizing::new(pt_buf);

    let cipher = XChaCha20Poly1305::new(state_key.as_bytes().into());
    cipher
        .decrypt_in_place_detached(
            XNonce::from_slice(nonce),
            &aad,
            &mut pt,
            ct[pt_len..].into(),
        )
        .map_err(|_| VaultCryptoError::AuthenticationFailed)?;

    if let Some(disc) = decode_varint_u64(pt.as_ref()) {
        if disc != 0 {
            return Err(VaultCryptoError::UnsupportedStateVersion(disc));
        }
    }

    let (env, rest) = postcard::take_from_bytes::<VaultStateEnvelope>(pt.as_ref())
        .map_err(|_| VaultCryptoError::InvalidStateFormat)?;
    if !rest.is_empty() {
        return Err(VaultCryptoError::InvalidStateFormat);
    }
    let VaultStateEnvelope::V1(ref v1) = env;
    v1.validate_invariants()?;
    Ok(env)
}

/// Grava `vault_state.enc` de forma atômica (temporário `0600` + `fsync` + `rename` + `fsync` do diretório).
pub fn save_state_atomic(
    path: &Path,
    state_key: &StateKey,
    envelope: &VaultStateEnvelope,
) -> Result<(), VaultCryptoError> {
    let encoded = encrypt_state(state_key, envelope)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    match fs::symlink_metadata(parent) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(VaultCryptoError::IoError);
            }
        }
        Err(_) => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(parent).map_err(|_| VaultCryptoError::IoError)?;
        }
    }

    let mut rand_suffix = [0u8; 8];
    rand::rngs::OsRng
        .try_fill_bytes(&mut rand_suffix)
        .map_err(|_| VaultCryptoError::RandomFailed)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("vault_state.enc");
    let tmp_name = format!(
        ".{file_name}.{}.tmp",
        rand_suffix
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let tmp_path = parent.join(tmp_name);

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp_path)?;
        f.write_all(encoded.as_ref())?;
        f.sync_all()?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err(VaultCryptoError::IoError);
    }

    if fs::rename(&tmp_path, path).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err(VaultCryptoError::IoError);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(parent)
            .map_err(|_| VaultCryptoError::IoError)?;
        dir.sync_all().map_err(|_| VaultCryptoError::IoError)?;
    }
    Ok(())
}

/// Lê e decifra `vault_state.enc` abrindo uma única vez (`libc::O_NOFOLLOW` em Unix),
/// exigindo arquivo regular e limitando a leitura a `STATE_MAX_BYTES + 1` bytes.
pub fn load_state(
    path: &Path,
    state_key: &StateKey,
) -> Result<VaultStateEnvelope, VaultCryptoError> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }

    let file = opts.open(path).map_err(|_| VaultCryptoError::IoError)?;
    let meta = file.metadata().map_err(|_| VaultCryptoError::IoError)?;
    if !meta.is_file() {
        return Err(VaultCryptoError::IoError);
    }
    if meta.len() > STATE_MAX_BYTES as u64 {
        return Err(VaultCryptoError::StateTooLarge);
    }

    let cap = (meta.len() as usize).min(STATE_MAX_BYTES);
    let mut raw = Vec::new();
    raw.try_reserve_exact(cap)
        .map_err(|_| VaultCryptoError::AllocationFailed)?;
    file.take(STATE_MAX_BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|_| VaultCryptoError::IoError)?;
    if raw.len() > STATE_MAX_BYTES {
        return Err(VaultCryptoError::StateTooLarge);
    }
    decrypt_state(state_key, &raw)
}
