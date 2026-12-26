//! Contêiner único do Cofre (construção STREAM, XChaCha20-Poly1305 + padding Padmé).
//!
//! Cabeçalho fixo de 64 bytes (todos autenticados em `AAD_i` e injetados na derivação de `file_key`):
//! `magic(4) || format_version u16(2) || kind u8(1) || flags u8(1=0)
//!  || dek_id u32(4=1) || chunk_size u32(4=65536) || nonce_base(24)
//!  || object_id(16) || seq u64(8)`

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use rand::RngCore;
use zeroize::Zeroize;

use crate::{VaultCryptoError, derive_staging_key};

pub const CONTAINER_HEADER_LEN: usize = 64;
pub const CONTAINER_FORMAT_VERSION: u16 = 1;
pub const DEFAULT_CHUNK_SIZE: u32 = 65_536;
pub const POLY1305_TAG_LEN: usize = 16;
pub const MIN_PLAINTEXT_LEN: u64 = 4_096;
pub const CHUNK_STRIDE: usize = DEFAULT_CHUNK_SIZE as usize + POLY1305_TAG_LEN; // 65 552 B
pub const MIN_CONTAINER_LEN: usize = CONTAINER_HEADER_LEN + MIN_PLAINTEXT_LEN as usize + POLY1305_TAG_LEN; // 4 176 B
const DEK_ID_V1: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ContainerKind {
    Blob = 1,
    Catalog = 2,
    Reading = 3,
    Staging = 4,
}

impl ContainerKind {
    pub fn magic(self) -> &'static [u8; 4] {
        match self {
            Self::Blob => b"CVLT",
            Self::Catalog => b"CVCT",
            Self::Reading => b"CVRD",
            Self::Staging => b"CVSG",
        }
    }

    pub fn from_u8(v: u8) -> Result<Self, VaultCryptoError> {
        match v {
            1 => Ok(Self::Blob),
            2 => Ok(Self::Catalog),
            3 => Ok(Self::Reading),
            4 => Ok(Self::Staging),
            other => Err(VaultCryptoError::InvalidContainerKind(other)),
        }
    }
}

/// Cabeçalho fixo de 64 bytes do contêiner STREAM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerHeader {
    pub kind: ContainerKind,
    pub format_version: u16,
    pub flags: u8,
    pub dek_id: u32,
    pub chunk_size: u32,
    pub nonce_base: [u8; 24],
    pub object_id: [u8; 16],
    pub seq: u64,
}

impl ContainerHeader {
    pub fn new_random(kind: ContainerKind, object_id: [u8; 16], seq: u64) -> Self {
        let mut nonce_base = [0u8; 24];
        rand::rngs::OsRng.fill_bytes(&mut nonce_base);
        Self {
            kind,
            format_version: CONTAINER_FORMAT_VERSION,
            flags: 0,
            dek_id: DEK_ID_V1,
            chunk_size: DEFAULT_CHUNK_SIZE,
            nonce_base,
            object_id,
            seq,
        }
    }

    pub fn to_bytes(&self) -> [u8; CONTAINER_HEADER_LEN] {
        let mut out = [0u8; CONTAINER_HEADER_LEN];
        out[0..4].copy_from_slice(self.kind.magic());
        out[4..6].copy_from_slice(&self.format_version.to_le_bytes());
        out[6] = self.kind as u8;
        out[7] = self.flags;
        out[8..12].copy_from_slice(&self.dek_id.to_le_bytes());
        out[12..16].copy_from_slice(&self.chunk_size.to_le_bytes());
        out[16..40].copy_from_slice(&self.nonce_base);
        out[40..56].copy_from_slice(&self.object_id);
        out[56..64].copy_from_slice(&self.seq.to_le_bytes());
        out
    }

    /// Valida `magic`, `kind`, `format_version`, `flags`, `dek_id` e `chunk_size` **antes de alocar**.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, VaultCryptoError> {
        if bytes.len() < CONTAINER_HEADER_LEN {
            return Err(VaultCryptoError::InvalidHeaderLength(bytes.len()));
        }
        let kind = ContainerKind::from_u8(bytes[6])?;
        if &bytes[0..4] != kind.magic() {
            return Err(VaultCryptoError::InvalidMagic);
        }
        let format_version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if format_version != CONTAINER_FORMAT_VERSION {
            return Err(VaultCryptoError::UnsupportedFormatVersion(format_version));
        }
        let flags = bytes[7];
        if flags != 0 {
            return Err(VaultCryptoError::InvalidHeaderFlags(flags));
        }
        let dek_id = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        if dek_id != DEK_ID_V1 {
            return Err(VaultCryptoError::UnsupportedDekId(dek_id));
        }
        let chunk_size = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        if chunk_size != DEFAULT_CHUNK_SIZE {
            return Err(VaultCryptoError::InvalidChunkSize(chunk_size));
        }

        let mut nonce_base = [0u8; 24];
        nonce_base.copy_from_slice(&bytes[16..40]);
        let mut object_id = [0u8; 16];
        object_id.copy_from_slice(&bytes[40..56]);
        let seq = u64::from_le_bytes(bytes[56..64].try_into().unwrap());

        Ok(Self {
            kind,
            format_version,
            flags,
            dek_id,
            chunk_size,
            nonce_base,
            object_id,
            seq,
        })
    }
}

/// Cálculo Padmé puro (`e = floor(log2(L))`, `s = floor(log2(e)) + 1`, `lastBits = e - s`).
pub fn padme_len(len: u64) -> u64 {
    if len <= 1 {
        return len;
    }
    let e = 63 - len.leading_zeros();
    let s = 32 - e.leading_zeros();
    let last_bits = e - s;
    let bit_mask = (1u64 << last_bits) - 1;
    (len.saturating_add(bit_mask)) & !bit_mask
}

/// Tamanho do plaintext lógico preenchido: `max(Padmé(8 + content_len), 4096)`.
pub fn padded_plaintext_len(content_len: u64) -> Result<u64, VaultCryptoError> {
    let raw = content_len
        .checked_add(8)
        .ok_or(VaultCryptoError::Overflow)?;
    Ok(padme_len(raw).max(MIN_PLAINTEXT_LEN))
}

fn derive_file_key(
    dek: &[u8; 32],
    header: &ContainerHeader,
    header_bytes: &[u8; CONTAINER_HEADER_LEN],
) -> zeroize::Zeroizing<[u8; 32]> {
    let (base_key, ctx) = if header.kind == ContainerKind::Staging {
        (derive_staging_key(dek), "cerne-vault-staging-container-v1")
    } else {
        (
            zeroize::Zeroizing::new(*dek),
            "cerne-vault-container-v1",
        )
    };
    let mut material = [0u8; 32 + CONTAINER_HEADER_LEN];
    material[..32].copy_from_slice(base_key.as_ref());
    material[32..].copy_from_slice(header_bytes);
    let out = zeroize::Zeroizing::new(blake3::derive_key(ctx, &material));
    material.zeroize();
    out
}

fn chunk_nonce(nonce_base: &[u8; 24], index: u64) -> [u8; 24] {
    let mut nonce = *nonce_base;
    let idx = index.to_le_bytes();
    for i in 0..8 {
        nonce[i] ^= idx[i];
    }
    nonce
}

fn chunk_aad(
    header_bytes: &[u8; CONTAINER_HEADER_LEN],
    index: u64,
    is_final: bool,
) -> [u8; CONTAINER_HEADER_LEN + 9] {
    let mut aad = [0u8; CONTAINER_HEADER_LEN + 9];
    aad[..CONTAINER_HEADER_LEN].copy_from_slice(header_bytes);
    aad[CONTAINER_HEADER_LEN..CONTAINER_HEADER_LEN + 8].copy_from_slice(&index.to_le_bytes());
    aad[CONTAINER_HEADER_LEN + 8] = u8::from(is_final);
    aad
}

/// Calcula `(total_plaintext_len, chunk_count)` a partir do tamanho físico do contêiner cifrado.
fn container_geometry(total_bytes: usize) -> Result<(u64, usize), VaultCryptoError> {
    if total_bytes < MIN_CONTAINER_LEN {
        return Err(VaultCryptoError::InvalidContainerGeometry);
    }
    let body = total_bytes - CONTAINER_HEADER_LEN;
    let full_chunks = body / CHUNK_STRIDE;
    let rem = body % CHUNK_STRIDE;
    if rem == 0 {
        // Todos os chunks têm tamanho cheio (65 536 B plaintext + 16 B tag).
        let pt_len = (full_chunks as u64)
            .checked_mul(u64::from(DEFAULT_CHUNK_SIZE))
            .ok_or(VaultCryptoError::Overflow)?;
        Ok((pt_len, full_chunks))
    } else {
        // Último chunk precisa ter pelo menos 1 B de plaintext + 16 B de tag.
        if rem < 1 + POLY1305_TAG_LEN {
            return Err(VaultCryptoError::InvalidContainerGeometry);
        }
        let pt_len = (full_chunks as u64)
            .checked_mul(u64::from(DEFAULT_CHUNK_SIZE))
            .and_then(|n| n.checked_add((rem - POLY1305_TAG_LEN) as u64))
            .ok_or(VaultCryptoError::Overflow)?;
        Ok((pt_len, full_chunks + 1))
    }
}

/// Cifra `plaintext` em um novo contêiner STREAM com `nonce_base` aleatório fresco.
pub fn encrypt_container(
    dek: &[u8; 32],
    kind: ContainerKind,
    object_id: [u8; 16],
    seq: u64,
    plaintext: &[u8],
) -> Result<(ContainerHeader, Vec<u8>), VaultCryptoError> {
    let header = ContainerHeader::new_random(kind, object_id, seq);
    let header_bytes = header.to_bytes();
    let file_key = derive_file_key(dek, &header, &header_bytes);
    let cipher = XChaCha20Poly1305::new(file_key.as_ref().into());

    let content_len = plaintext.len() as u64;
    let padded_len = padded_plaintext_len(content_len)? as usize;

    let mut logical = vec![0u8; padded_len];
    logical[0..8].copy_from_slice(&content_len.to_le_bytes());
    logical[8..8 + plaintext.len()].copy_from_slice(plaintext);

    let chunk_size = DEFAULT_CHUNK_SIZE as usize;
    let chunk_count = logical.len().div_ceil(chunk_size);
    let mut out = Vec::with_capacity(CONTAINER_HEADER_LEN + logical.len() + chunk_count * POLY1305_TAG_LEN);
    out.extend_from_slice(&header_bytes);

    for (idx, chunk) in logical.chunks(chunk_size).enumerate() {
        let is_final = idx + 1 == chunk_count;
        let nonce = chunk_nonce(&header.nonce_base, idx as u64);
        let aad = chunk_aad(&header_bytes, idx as u64, is_final);
        let ct = cipher
            .encrypt(XNonce::from_slice(&nonce), Payload { msg: chunk, aad: &aad })
            .map_err(|_| VaultCryptoError::AuthenticationFailed)?;
        out.extend_from_slice(&ct);
    }
    logical.zeroize();
    Ok((header, out))
}

fn decrypt_chunk(
    cipher: &XChaCha20Poly1305,
    header: &ContainerHeader,
    header_bytes: &[u8; CONTAINER_HEADER_LEN],
    container: &[u8],
    chunk_index: usize,
    chunk_count: usize,
) -> Result<Vec<u8>, VaultCryptoError> {
    let start = CONTAINER_HEADER_LEN + chunk_index * CHUNK_STRIDE;
    let is_final = chunk_index + 1 == chunk_count;
    let end = if is_final {
        container.len()
    } else {
        start + CHUNK_STRIDE
    };
    let nonce = chunk_nonce(&header.nonce_base, chunk_index as u64);
    let aad = chunk_aad(header_bytes, chunk_index as u64, is_final);
    cipher
        .decrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &container[start..end],
                aad: &aad,
            },
        )
        .map_err(|_| VaultCryptoError::AuthenticationFailed)
}

/// Decifra integralmente um contêiner, conferindo `object_id`, geometria, `content_len`,
/// `Padmé` exato, zeros de padding e ausência de bytes extras após `is_final`.
pub fn decrypt_container(
    dek: &[u8; 32],
    expected_object_id: &[u8; 16],
    container: &[u8],
) -> Result<(ContainerHeader, Vec<u8>), VaultCryptoError> {
    let header = ContainerHeader::from_bytes(container)?;
    if &header.object_id != expected_object_id {
        return Err(VaultCryptoError::ObjectIdMismatch);
    }
    let (logical_len, chunk_count) = container_geometry(container.len())?;
    let header_bytes = header.to_bytes();
    let file_key = derive_file_key(dek, &header, &header_bytes);
    let cipher = XChaCha20Poly1305::new(file_key.as_ref().into());

    let mut logical = Vec::with_capacity(logical_len as usize);
    for idx in 0..chunk_count {
        let mut pt = decrypt_chunk(&cipher, &header, &header_bytes, container, idx, chunk_count)?;
        logical.extend_from_slice(&pt);
        pt.zeroize();
    }

    let content_len = u64::from_le_bytes(logical[0..8].try_into().unwrap());
    let total_needed = match content_len.checked_add(8) {
        Some(n) => n,
        None => {
            logical.zeroize();
            return Err(VaultCryptoError::Overflow);
        }
    };
    if total_needed > logical_len || padded_plaintext_len(content_len)? != logical_len {
        logical.zeroize();
        return Err(VaultCryptoError::InvalidPadding);
    }
    if logical[total_needed as usize..].iter().any(|&b| b != 0) {
        logical.zeroize();
        return Err(VaultCryptoError::InvalidPadding);
    }

    let content = logical[8..total_needed as usize].to_vec();
    logical.zeroize();
    Ok((header, content))
}

/// Leitura aleatória `[begin, end)` autenticando apenas os chunks tocados (e o chunk 0 para `content_len`).
pub fn read_plaintext_range(
    dek: &[u8; 32],
    expected_object_id: &[u8; 16],
    container: &[u8],
    begin: u64,
    end: u64,
) -> Result<Vec<u8>, VaultCryptoError> {
    if begin > end {
        return Err(VaultCryptoError::RangeOutOfBounds);
    }
    let header = ContainerHeader::from_bytes(container)?;
    if &header.object_id != expected_object_id {
        return Err(VaultCryptoError::ObjectIdMismatch);
    }
    let (logical_len, chunk_count) = container_geometry(container.len())?;
    let header_bytes = header.to_bytes();
    let file_key = derive_file_key(dek, &header, &header_bytes);
    let cipher = XChaCha20Poly1305::new(file_key.as_ref().into());

    let mut chunk0 = decrypt_chunk(&cipher, &header, &header_bytes, container, 0, chunk_count)?;
    let content_len = u64::from_le_bytes(chunk0[0..8].try_into().unwrap());
    let total_needed = match content_len.checked_add(8) {
        Some(n) => n,
        None => {
            chunk0.zeroize();
            return Err(VaultCryptoError::Overflow);
        }
    };
    if total_needed > logical_len || padded_plaintext_len(content_len)? != logical_len {
        chunk0.zeroize();
        return Err(VaultCryptoError::InvalidPadding);
    }
    if end > content_len {
        chunk0.zeroize();
        return Err(VaultCryptoError::RangeOutOfBounds);
    }
    if begin == end {
        chunk0.zeroize();
        return Ok(Vec::new());
    }

    let abs_begin = (begin + 8) as usize;
    let abs_end = (end + 8) as usize;
    let cs = DEFAULT_CHUNK_SIZE as usize;
    let first_chunk = abs_begin / cs;
    let last_chunk = (abs_end - 1) / cs;

    let mut out = Vec::with_capacity(abs_end - abs_begin);
    for idx in first_chunk..=last_chunk {
        let mut owned = None;
        let pt: &[u8] = if idx == 0 {
            &chunk0
        } else {
            owned = Some(decrypt_chunk(
                &cipher,
                &header,
                &header_bytes,
                container,
                idx,
                chunk_count,
            )?);
            owned.as_deref().unwrap()
        };

        let chunk_start = idx * cs;
        let slice_start = abs_begin.saturating_sub(chunk_start);
        let slice_end = (abs_end - chunk_start).min(pt.len());
        out.extend_from_slice(&pt[slice_start..slice_end]);

        if let Some(mut v) = owned {
            v.zeroize();
        }
    }
    chunk0.zeroize();
    Ok(out)
}
