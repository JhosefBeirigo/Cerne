//! Leitor streaming aleatório (`Read + Seek`) para contêineres STREAM do Cofre.
//!
//! Autentica sob demanda apenas o chunk tocado (com cache de 1 chunk em memória zeroizada),
//! permitindo alimentar leitores PDF/EPUB sem carregar todo o contêiner em RAM.

use std::io::{self, Read, Seek, SeekFrom};

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

use crate::container::{
    CHUNK_STRIDE, CONTAINER_HEADER_LEN, ContainerHeader, ContainerKind, DEFAULT_CHUNK_SIZE,
    POLY1305_TAG_LEN, chunk_aad, chunk_nonce, container_geometry_u64, derive_file_key,
    validate_content_len, verify_chunk_padding,
};
use crate::{Dek, VaultCryptoError};

/// Offset físico do chunk `chunk_index` no contêiner (`64 + chunk_index * 65552`).
pub fn chunk_physical_offset(chunk_index: u64) -> Result<u64, VaultCryptoError> {
    chunk_index
        .checked_mul(CHUNK_STRIDE as u64)
        .and_then(|n| n.checked_add(CONTAINER_HEADER_LEN as u64))
        .ok_or(VaultCryptoError::Overflow)
}

/// Leitor streaming autenticado (`Read + Seek`) com cache de um único chunk.
pub struct ContainerReader<R: Read + Seek> {
    inner: R,
    header: ContainerHeader,
    header_bytes: [u8; CONTAINER_HEADER_LEN],
    cipher: XChaCha20Poly1305,
    total_physical_len: u64,
    logical_len: u64,
    chunk_count: u64,
    content_len: u64,
    total_needed: u64,
    pos: u64,
    cached_chunk_idx: Option<u64>,
    cached_chunk: Zeroizing<Vec<u8>>,
}

impl<R: Read + Seek> ContainerReader<R> {
    /// Abre um contêiner validando cabeçalho, `kind`, `object_id`, limites, geometria e chunk 0.
    pub fn open(
        mut inner: R,
        dek: &Dek,
        expected_kind: ContainerKind,
        expected_object_id: &[u8; 16],
    ) -> Result<Self, VaultCryptoError> {
        let total_physical_len = inner
            .seek(SeekFrom::End(0))
            .map_err(|_| VaultCryptoError::IoError)?;
        if total_physical_len < CONTAINER_HEADER_LEN as u64 {
            return Err(VaultCryptoError::InvalidHeaderLength(
                total_physical_len as usize,
            ));
        }
        inner
            .seek(SeekFrom::Start(0))
            .map_err(|_| VaultCryptoError::IoError)?;

        let mut header_bytes = [0u8; CONTAINER_HEADER_LEN];
        inner
            .read_exact(&mut header_bytes)
            .map_err(|_| VaultCryptoError::IoError)?;
        let header = ContainerHeader::from_bytes(&header_bytes)?;
        if header.kind != expected_kind {
            return Err(VaultCryptoError::KindMismatch {
                expected: expected_kind,
                found: header.kind,
            });
        }
        if &header.object_id != expected_object_id {
            return Err(VaultCryptoError::ObjectIdMismatch);
        }
        let physical_usize = usize::try_from(total_physical_len).ok();
        if let Some(len) = physical_usize {
            header.kind.check_encrypted_limit(len)?;
        } else if matches!(header.kind, ContainerKind::Catalog | ContainerKind::Reading) {
            return Err(VaultCryptoError::ContainerTooLarge);
        }

        let (logical_len, chunk_count) = container_geometry_u64(total_physical_len)?;
        let file_key = derive_file_key(dek, &header, &header_bytes);
        let cipher = XChaCha20Poly1305::new(file_key.as_ref().into());

        let mut reader = Self {
            inner,
            header,
            header_bytes,
            cipher,
            total_physical_len,
            logical_len,
            chunk_count,
            content_len: 0,
            total_needed: 0,
            pos: 0,
            cached_chunk_idx: None,
            cached_chunk: Zeroizing::new(Vec::new()),
        };

        let chunk0 = reader.load_raw_chunk(0).map_err(from_io_or_crypto)?;
        let (content_len, total_needed) =
            validate_content_len(reader.header.kind, &chunk0, reader.logical_len)?;
        verify_chunk_padding(&chunk0, 0, total_needed)?;
        reader.content_len = content_len;
        reader.total_needed = total_needed;
        reader.cached_chunk_idx = Some(0);
        reader.cached_chunk = chunk0;
        Ok(reader)
    }

    pub fn header(&self) -> &ContainerHeader {
        &self.header
    }

    pub fn content_len(&self) -> u64 {
        self.content_len
    }

    fn load_raw_chunk(&mut self, chunk_index: u64) -> io::Result<Zeroizing<Vec<u8>>> {
        if chunk_index >= self.chunk_count {
            return Err(to_io_err(VaultCryptoError::InvalidContainerGeometry));
        }
        let offset = chunk_physical_offset(chunk_index).map_err(to_io_err)?;
        let is_final = chunk_index
            .checked_add(1)
            .ok_or_else(|| to_io_err(VaultCryptoError::Overflow))?
            == self.chunk_count;
        let ct_len = if is_final {
            self.total_physical_len
                .checked_sub(offset)
                .ok_or_else(|| to_io_err(VaultCryptoError::InvalidContainerGeometry))?
        } else {
            CHUNK_STRIDE as u64
        };
        let ct_len_usize = usize::try_from(ct_len)
            .map_err(|_| to_io_err(VaultCryptoError::InvalidContainerGeometry))?;
        if ct_len_usize < 1 + POLY1305_TAG_LEN {
            return Err(to_io_err(VaultCryptoError::InvalidContainerGeometry));
        }

        self.inner.seek(SeekFrom::Start(offset))?;
        let mut ct = Vec::new();
        ct.try_reserve_exact(ct_len_usize)
            .map_err(|_| to_io_err(VaultCryptoError::AllocationFailed))?;
        ct.resize(ct_len_usize, 0);
        self.inner.read_exact(&mut ct)?;

        let nonce = chunk_nonce(&self.header.nonce_base, chunk_index);
        let aad = chunk_aad(&self.header_bytes, chunk_index, is_final);
        let pt = self
            .cipher
            .decrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &ct,
                    aad: &aad,
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| to_io_err(VaultCryptoError::AuthenticationFailed))?;
        Ok(pt)
    }

    fn ensure_chunk(&mut self, chunk_index: u64) -> io::Result<()> {
        if self.cached_chunk_idx == Some(chunk_index) {
            return Ok(());
        }
        let chunk = self.load_raw_chunk(chunk_index)?;
        verify_chunk_padding(&chunk, chunk_index, self.total_needed).map_err(to_io_err)?;
        self.cached_chunk_idx = Some(chunk_index);
        self.cached_chunk = chunk;
        Ok(())
    }
}

fn from_io_or_crypto(err: io::Error) -> VaultCryptoError {
    if let Some(inner) = err
        .get_ref()
        .and_then(|e| e.downcast_ref::<VaultCryptoError>())
    {
        return inner.clone();
    }
    VaultCryptoError::IoError
}

fn to_io_err(err: VaultCryptoError) -> io::Error {
    let kind = match err {
        VaultCryptoError::AuthenticationFailed
        | VaultCryptoError::InvalidPadding
        | VaultCryptoError::InvalidMagic
        | VaultCryptoError::InvalidContainerGeometry
        | VaultCryptoError::Overflow
        | VaultCryptoError::KindMismatch { .. }
        | VaultCryptoError::ObjectIdMismatch => io::ErrorKind::InvalidData,
        VaultCryptoError::AllocationFailed => io::ErrorKind::OutOfMemory,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, err)
}

impl<R: Read + Seek> Read for ContainerReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.pos >= self.content_len {
            return Ok(0);
        }
        let abs_pos = self
            .pos
            .checked_add(8)
            .ok_or_else(|| to_io_err(VaultCryptoError::Overflow))?;
        let cs = u64::from(DEFAULT_CHUNK_SIZE);
        let chunk_idx = abs_pos / cs;
        let offset_in_chunk = (abs_pos % cs) as usize;

        self.ensure_chunk(chunk_idx)?;
        let remaining_content = self.content_len - self.pos;
        let available_in_chunk = (self.cached_chunk.len().saturating_sub(offset_in_chunk) as u64)
            .min(remaining_content) as usize;
        let to_copy = buf.len().min(available_in_chunk);
        buf[..to_copy]
            .copy_from_slice(&self.cached_chunk[offset_in_chunk..offset_in_chunk + to_copy]);
        self.pos += to_copy as u64;
        Ok(to_copy)
    }
}

impl<R: Read + Seek> Seek for ContainerReader<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target: i128 = match pos {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::End(delta) => i128::from(self.content_len) + i128::from(delta),
            SeekFrom::Current(delta) => i128::from(self.pos) + i128::from(delta),
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek antes do início do arquivo",
            ));
        }
        let target_u64 = u64::try_from(target)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek overflow"))?;
        self.pos = target_u64;
        Ok(self.pos)
    }
}
