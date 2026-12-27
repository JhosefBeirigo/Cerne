//! Contêiner único do Cofre (construção STREAM, XChaCha20-Poly1305 + padding Padmé).
//!
//! Cabeçalho fixo de 64 bytes (todos autenticados em `AAD_i` e injetados na derivação de `file_key`):
//! `magic(4) || format_version u16(2) || kind u8(1) || flags u8(1=0)
//!  || dek_id u32(4=1) || chunk_size u32(4=65536) || nonce_base(24)
//!  || object_id(16) || seq u64(8)`

use chacha20poly1305::aead::{Aead, AeadInPlace, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use rand::RngCore;
use zeroize::Zeroizing;

use crate::{DEK_ID_V1, Dek, VaultCryptoError, derive_staging_key};

pub const CONTAINER_HEADER_LEN: usize = 64;
pub const CONTAINER_FORMAT_VERSION: u16 = 1;
pub const DEFAULT_CHUNK_SIZE: u32 = 65_536;
pub const POLY1305_TAG_LEN: usize = 16;
pub const MIN_PLAINTEXT_LEN: u64 = 4_096;
pub const CHUNK_STRIDE: usize = DEFAULT_CHUNK_SIZE as usize + POLY1305_TAG_LEN; // 65 552 B
pub const MIN_CONTAINER_LEN: usize =
    CONTAINER_HEADER_LEN + MIN_PLAINTEXT_LEN as usize + POLY1305_TAG_LEN; // 4 176 B

/// Tetos da Seção 7.5 para `Catalog` e `Reading`.
pub const CATALOG_MAX_PLAINTEXT_LEN: u64 = 30 * 1024 * 1024;
pub const CATALOG_MAX_ENCRYPTED_LEN: usize = 32 * 1024 * 1024 + 16 * 1024;
pub const READING_MAX_PLAINTEXT_LEN: u64 = (38 * 1024 * 1024) / 10; // ~3,8 MiB
pub const READING_MAX_ENCRYPTED_LEN: usize = 4 * 1024 * 1024 + 4 * 1024;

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

    fn check_plaintext_limit(self, content_len: u64) -> Result<(), VaultCryptoError> {
        match self {
            Self::Catalog if content_len > CATALOG_MAX_PLAINTEXT_LEN => {
                Err(VaultCryptoError::ContainerTooLarge)
            }
            Self::Reading if content_len > READING_MAX_PLAINTEXT_LEN => {
                Err(VaultCryptoError::ContainerTooLarge)
            }
            _ => Ok(()),
        }
    }

    pub(crate) fn check_encrypted_limit(
        self,
        encrypted_len: usize,
    ) -> Result<(), VaultCryptoError> {
        match self {
            Self::Catalog if encrypted_len > CATALOG_MAX_ENCRYPTED_LEN => {
                Err(VaultCryptoError::ContainerTooLarge)
            }
            Self::Reading if encrypted_len > READING_MAX_ENCRYPTED_LEN => {
                Err(VaultCryptoError::ContainerTooLarge)
            }
            _ => Ok(()),
        }
    }

    fn check_seq(self, seq: u64) -> Result<(), VaultCryptoError> {
        match self {
            Self::Blob | Self::Staging if seq != 0 => Err(VaultCryptoError::InvalidSequence(seq)),
            _ => Ok(()),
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
    pub fn new_random(
        kind: ContainerKind,
        object_id: [u8; 16],
        seq: u64,
    ) -> Result<Self, VaultCryptoError> {
        kind.check_seq(seq)?;
        let mut nonce_base = [0u8; 24];
        rand::rngs::OsRng
            .try_fill_bytes(&mut nonce_base)
            .map_err(|_| VaultCryptoError::KeyDerivationFailed)?;
        Ok(Self {
            kind,
            format_version: CONTAINER_FORMAT_VERSION,
            flags: 0,
            dek_id: DEK_ID_V1,
            chunk_size: DEFAULT_CHUNK_SIZE,
            nonce_base,
            object_id,
            seq,
        })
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

    /// Valida `magic`, `kind`, `format_version`, `flags`, `dek_id`, `chunk_size` e `seq` **antes de alocar**.
    /// Aceita `bytes.len() >= 64` para permitir validação do prefixo de um contêiner completo.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, VaultCryptoError> {
        if bytes.len() < CONTAINER_HEADER_LEN {
            return Err(VaultCryptoError::InvalidHeaderLength(bytes.len()));
        }
        let magic = &bytes[0..4];
        if !matches!(magic, b"CVLT" | b"CVCT" | b"CVRD" | b"CVSG") {
            return Err(VaultCryptoError::InvalidMagic);
        }
        let kind = ContainerKind::from_u8(bytes[6])?;
        if magic != kind.magic() {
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
        kind.check_seq(seq)?;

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
/// Retorna `Err(Overflow)` se o arredondamento exceder `u64::MAX`.
pub fn padme_len(len: u64) -> Result<u64, VaultCryptoError> {
    if len <= 1 {
        return Ok(len);
    }
    let e = 63 - len.leading_zeros();
    let s = 32 - e.leading_zeros();
    let last_bits = e - s;
    let bit_mask = (1u64 << last_bits) - 1;
    let rounded = len
        .checked_add(bit_mask)
        .ok_or(VaultCryptoError::Overflow)?;
    Ok(rounded & !bit_mask)
}

/// Tamanho do plaintext lógico preenchido: `max(Padmé(8 + content_len), 4096)`.
pub fn padded_plaintext_len(content_len: u64) -> Result<u64, VaultCryptoError> {
    let raw = content_len
        .checked_add(8)
        .ok_or(VaultCryptoError::Overflow)?;
    Ok(padme_len(raw)?.max(MIN_PLAINTEXT_LEN))
}

pub(crate) fn derive_file_key(
    dek: &Dek,
    header: &ContainerHeader,
    header_bytes: &[u8; CONTAINER_HEADER_LEN],
) -> Zeroizing<[u8; 32]> {
    let mut material = Zeroizing::new([0u8; 32 + CONTAINER_HEADER_LEN]);
    let ctx = if header.kind == ContainerKind::Staging {
        let staging_key = derive_staging_key(dek);
        material[..32].copy_from_slice(staging_key.as_bytes());
        "cerne-vault-staging-container-v1"
    } else {
        material[..32].copy_from_slice(dek.as_bytes());
        "cerne-vault-container-v1"
    };
    material[32..].copy_from_slice(header_bytes);
    Zeroizing::new(blake3::derive_key(ctx, material.as_ref()))
}

pub(crate) fn chunk_nonce(nonce_base: &[u8; 24], index: u64) -> [u8; 24] {
    let mut nonce = *nonce_base;
    let idx = index.to_le_bytes();
    for i in 0..8 {
        nonce[i] ^= idx[i];
    }
    nonce
}

pub(crate) fn chunk_aad(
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

pub(crate) fn container_geometry_u64(total_bytes: u64) -> Result<(u64, u64), VaultCryptoError> {
    if total_bytes < MIN_CONTAINER_LEN as u64 {
        return Err(VaultCryptoError::InvalidContainerGeometry);
    }
    let body = total_bytes - CONTAINER_HEADER_LEN as u64;
    let stride = CHUNK_STRIDE as u64;
    let full_chunks = body / stride;
    let rem = body % stride;
    if rem == 0 {
        let pt_len = full_chunks
            .checked_mul(u64::from(DEFAULT_CHUNK_SIZE))
            .ok_or(VaultCryptoError::Overflow)?;
        Ok((pt_len, full_chunks))
    } else {
        if rem < 1 + POLY1305_TAG_LEN as u64 {
            return Err(VaultCryptoError::InvalidContainerGeometry);
        }
        let pt_len = full_chunks
            .checked_mul(u64::from(DEFAULT_CHUNK_SIZE))
            .and_then(|n| n.checked_add(rem - POLY1305_TAG_LEN as u64))
            .ok_or(VaultCryptoError::Overflow)?;
        let chunk_count = full_chunks
            .checked_add(1)
            .ok_or(VaultCryptoError::Overflow)?;
        Ok((pt_len, chunk_count))
    }
}

/// Calcula `(total_plaintext_len, chunk_count)` a partir do tamanho físico do contêiner cifrado.
fn container_geometry(total_bytes: usize) -> Result<(u64, usize), VaultCryptoError> {
    let (pt_len, chunk_count) = container_geometry_u64(total_bytes as u64)?;
    let count = usize::try_from(chunk_count).map_err(|_| VaultCryptoError::Overflow)?;
    Ok((pt_len, count))
}

/// Garante que todos os bytes de padding contidos neste chunk são zero.
pub(crate) fn verify_chunk_padding(
    chunk: &[u8],
    chunk_index: u64,
    total_needed: u64,
) -> Result<(), VaultCryptoError> {
    let chunk_start = chunk_index
        .checked_mul(u64::from(DEFAULT_CHUNK_SIZE))
        .ok_or(VaultCryptoError::Overflow)?;
    let chunk_end = chunk_start
        .checked_add(chunk.len() as u64)
        .ok_or(VaultCryptoError::Overflow)?;
    if chunk_end <= total_needed {
        return Ok(());
    }
    let pad_offset = total_needed.saturating_sub(chunk_start) as usize;
    if chunk[pad_offset..].iter().any(|&b| b != 0) {
        return Err(VaultCryptoError::InvalidPadding);
    }
    Ok(())
}

/// Cifra `plaintext` em um novo contêiner STREAM com `nonce_base` aleatório fresco.
pub fn encrypt_container(
    dek: &Dek,
    kind: ContainerKind,
    object_id: [u8; 16],
    seq: u64,
    plaintext: &[u8],
) -> Result<(ContainerHeader, Vec<u8>), VaultCryptoError> {
    let content_len = plaintext.len() as u64;
    kind.check_plaintext_limit(content_len)?;
    let header = ContainerHeader::new_random(kind, object_id, seq)?;

    let padded_u64 = padded_plaintext_len(content_len)?;
    let padded_len = usize::try_from(padded_u64).map_err(|_| VaultCryptoError::Overflow)?;
    let chunk_size = DEFAULT_CHUNK_SIZE as usize;
    let chunk_count = padded_len.div_ceil(chunk_size);
    let total_out = chunk_count
        .checked_mul(POLY1305_TAG_LEN)
        .and_then(|tags| tags.checked_add(padded_len))
        .and_then(|n| n.checked_add(CONTAINER_HEADER_LEN))
        .ok_or(VaultCryptoError::Overflow)?;
    kind.check_encrypted_limit(total_out)?;

    let header_bytes = header.to_bytes();
    let file_key = derive_file_key(dek, &header, &header_bytes);
    let cipher = XChaCha20Poly1305::new(file_key.as_ref().into());

    let mut out = Vec::new();
    out.try_reserve_exact(total_out)
        .map_err(|_| VaultCryptoError::AllocationFailed)?;
    out.extend_from_slice(&header_bytes);

    let total_needed = content_len
        .checked_add(8)
        .ok_or(VaultCryptoError::Overflow)?;
    let mut chunk_vec = Vec::new();
    chunk_vec
        .try_reserve_exact(chunk_size)
        .map_err(|_| VaultCryptoError::AllocationFailed)?;
    chunk_vec.resize(chunk_size, 0);
    let mut chunk_buf = Zeroizing::new(chunk_vec);

    for idx in 0..chunk_count {
        let logical_start = idx * chunk_size;
        let logical_end = (logical_start + chunk_size).min(padded_len);
        let chunk_len = logical_end - logical_start;
        chunk_buf[..chunk_len].fill(0);

        if idx == 0 {
            chunk_buf[0..8].copy_from_slice(&content_len.to_le_bytes());
            let copy_len = plaintext.len().min(chunk_len - 8);
            chunk_buf[8..8 + copy_len].copy_from_slice(&plaintext[..copy_len]);
        } else if (logical_start as u64) < total_needed {
            let pt_start = logical_start - 8;
            let pt_end = plaintext.len().min(pt_start + chunk_len);
            let copy_len = pt_end - pt_start;
            chunk_buf[..copy_len].copy_from_slice(&plaintext[pt_start..pt_end]);
        }

        let is_final = idx + 1 == chunk_count;
        let nonce = chunk_nonce(&header.nonce_base, idx as u64);
        let aad = chunk_aad(&header_bytes, idx as u64, is_final);
        let tag = cipher
            .encrypt_in_place_detached(
                XNonce::from_slice(&nonce),
                &aad,
                &mut chunk_buf[..chunk_len],
            )
            .map_err(|_| VaultCryptoError::AuthenticationFailed)?;
        out.extend_from_slice(&chunk_buf[..chunk_len]);
        out.extend_from_slice(&tag);
    }
    Ok((header, out))
}

fn decrypt_chunk(
    cipher: &XChaCha20Poly1305,
    header: &ContainerHeader,
    header_bytes: &[u8; CONTAINER_HEADER_LEN],
    container: &[u8],
    chunk_index: usize,
    chunk_count: usize,
) -> Result<Zeroizing<Vec<u8>>, VaultCryptoError> {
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
        .map(Zeroizing::new)
        .map_err(|_| VaultCryptoError::AuthenticationFailed)
}

fn parse_and_validate_header(
    expected_kind: ContainerKind,
    expected_object_id: &[u8; 16],
    container: &[u8],
) -> Result<(ContainerHeader, [u8; CONTAINER_HEADER_LEN], u64, usize), VaultCryptoError> {
    let header = ContainerHeader::from_bytes(container)?;
    if header.kind != expected_kind {
        return Err(VaultCryptoError::KindMismatch {
            expected: expected_kind,
            found: header.kind,
        });
    }
    if &header.object_id != expected_object_id {
        return Err(VaultCryptoError::ObjectIdMismatch);
    }
    header.kind.check_encrypted_limit(container.len())?;
    let (logical_len, chunk_count) = container_geometry(container.len())?;
    let header_bytes = header.to_bytes();
    Ok((header, header_bytes, logical_len, chunk_count))
}

pub(crate) fn validate_content_len(
    kind: ContainerKind,
    chunk0: &[u8],
    logical_len: u64,
) -> Result<(u64, u64), VaultCryptoError> {
    if chunk0.len() < 8 {
        return Err(VaultCryptoError::InvalidContainerGeometry);
    }
    let content_len = u64::from_le_bytes(chunk0[0..8].try_into().unwrap());
    kind.check_plaintext_limit(content_len)?;
    let total_needed = content_len
        .checked_add(8)
        .ok_or(VaultCryptoError::Overflow)?;
    if total_needed > logical_len || padded_plaintext_len(content_len)? != logical_len {
        return Err(VaultCryptoError::InvalidPadding);
    }
    Ok((content_len, total_needed))
}

/// Decifra integralmente um contêiner, conferindo `kind`, `object_id`, limites, geometria,
/// `content_len` (antes de alocar o buffer completo), `Padmé` exato e zeros de padding em cada chunk.
pub fn decrypt_container(
    dek: &Dek,
    expected_kind: ContainerKind,
    expected_object_id: &[u8; 16],
    container: &[u8],
) -> Result<(ContainerHeader, Zeroizing<Vec<u8>>), VaultCryptoError> {
    let (header, header_bytes, logical_len, chunk_count) =
        parse_and_validate_header(expected_kind, expected_object_id, container)?;
    let file_key = derive_file_key(dek, &header, &header_bytes);
    let cipher = XChaCha20Poly1305::new(file_key.as_ref().into());

    // Autentica o chunk 0 e valida content_len/Padmé antes de alocar o restante.
    let chunk0 = decrypt_chunk(&cipher, &header, &header_bytes, container, 0, chunk_count)?;
    let (content_len, total_needed) = validate_content_len(header.kind, &chunk0, logical_len)?;
    verify_chunk_padding(&chunk0, 0, total_needed)?;

    let content_cap = usize::try_from(content_len).map_err(|_| VaultCryptoError::Overflow)?;
    let total_needed_usize =
        usize::try_from(total_needed).map_err(|_| VaultCryptoError::Overflow)?;
    let mut content_buf = Vec::new();
    content_buf
        .try_reserve_exact(content_cap)
        .map_err(|_| VaultCryptoError::AllocationFailed)?;
    let mut content = Zeroizing::new(content_buf);
    let c0_end = total_needed_usize.min(chunk0.len());
    content.extend_from_slice(&chunk0[8..c0_end]);

    for idx in 1..chunk_count {
        let pt = decrypt_chunk(&cipher, &header, &header_bytes, container, idx, chunk_count)?;
        verify_chunk_padding(&pt, idx as u64, total_needed)?;
        let chunk_start = (idx as u64)
            .checked_mul(u64::from(DEFAULT_CHUNK_SIZE))
            .ok_or(VaultCryptoError::Overflow)?;
        if chunk_start < total_needed {
            let take = (total_needed - chunk_start).min(pt.len() as u64) as usize;
            content.extend_from_slice(&pt[..take]);
        }
    }

    Ok((header, content))
}

/// Leitura aleatória `[begin, end)` autenticando apenas os chunks tocados (e o chunk 0 para `content_len`).
/// Confere `kind`, `object_id`, limites, `Padmé` exato e zeros de padding em todo chunk decifrado.
pub fn read_plaintext_range(
    dek: &Dek,
    expected_kind: ContainerKind,
    expected_object_id: &[u8; 16],
    container: &[u8],
    begin: u64,
    end: u64,
) -> Result<(ContainerHeader, Zeroizing<Vec<u8>>), VaultCryptoError> {
    if begin > end {
        return Err(VaultCryptoError::RangeOutOfBounds);
    }
    let (header, header_bytes, logical_len, chunk_count) =
        parse_and_validate_header(expected_kind, expected_object_id, container)?;
    let file_key = derive_file_key(dek, &header, &header_bytes);
    let cipher = XChaCha20Poly1305::new(file_key.as_ref().into());

    let chunk0 = decrypt_chunk(&cipher, &header, &header_bytes, container, 0, chunk_count)?;
    let (content_len, total_needed) = validate_content_len(header.kind, &chunk0, logical_len)?;
    verify_chunk_padding(&chunk0, 0, total_needed)?;
    if end > content_len {
        return Err(VaultCryptoError::RangeOutOfBounds);
    }
    if begin == end {
        return Ok((header, Zeroizing::new(Vec::new())));
    }

    let abs_begin = usize::try_from(begin.checked_add(8).ok_or(VaultCryptoError::Overflow)?)
        .map_err(|_| VaultCryptoError::Overflow)?;
    let abs_end = usize::try_from(end.checked_add(8).ok_or(VaultCryptoError::Overflow)?)
        .map_err(|_| VaultCryptoError::Overflow)?;
    let cs = DEFAULT_CHUNK_SIZE as usize;
    let first_chunk = abs_begin / cs;
    let last_chunk = (abs_end - 1) / cs;

    let mut out_buf = Vec::new();
    out_buf
        .try_reserve_exact(abs_end - abs_begin)
        .map_err(|_| VaultCryptoError::AllocationFailed)?;
    let mut out = Zeroizing::new(out_buf);
    for idx in first_chunk..=last_chunk {
        let owned;
        let pt: &[u8] = if idx == 0 {
            &chunk0
        } else {
            owned = decrypt_chunk(&cipher, &header, &header_bytes, container, idx, chunk_count)?;
            verify_chunk_padding(&owned, idx as u64, total_needed)?;
            &owned
        };

        let chunk_start = idx * cs;
        let slice_start = abs_begin.saturating_sub(chunk_start);
        let slice_end = (abs_end - chunk_start).min(pt.len());
        out.extend_from_slice(&pt[slice_start..slice_end]);
    }
    Ok((header, out))
}
