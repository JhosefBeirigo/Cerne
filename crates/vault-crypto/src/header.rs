//! Header imutável do Cofre (`CVHD`, 226 bytes fixos).
//!
//! Layout:
//! `magic "CVHD"(4) || format_version u16(2) || header_version u64(8) || salt(16)
//!  || m u32(4) || t u32(4) || p u32(4)
//!  || nonce_kek(24) || ct_kek(68)
//!  || nonce_rec(24) || ct_rec(68)`
//! Total = 42 + 92 + 92 = 226 bytes.
//!
//! Payload cifrado (52 B -> 68 B com tag Poly1305):
//! `dek_id u32(=1) || DEK(32) || vault_id(16)`
//! AAD (43 B): bytes `0..42` || `role u8` (1 = senha, 2 = recovery).

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use rand::RngCore;
use zeroize::Zeroize;

use crate::{Dek, Kek, RecoveryKey, Rkw, VaultCryptoError};

pub const HEADER_MAGIC: &[u8; 4] = b"CVHD";
pub const HEADER_FORMAT_VERSION: u16 = 1;
pub const DEK_ID_V1: u32 = 1;

pub const HEADER_AAD_PREFIX_LEN: usize = 42;
pub const NONCE_LEN: usize = 24;
pub const PAYLOAD_LEN: usize = 52;
pub const WRAPPED_CT_LEN: usize = PAYLOAD_LEN + 16; // 68 bytes
pub const HEADER_LEN: usize = HEADER_AAD_PREFIX_LEN + (NONCE_LEN + WRAPPED_CT_LEN) * 2; // 226 bytes

pub const ARGON2_DEFAULT_M_KIB: u32 = 65_536;
pub const ARGON2_DEFAULT_T: u32 = 3;
pub const ARGON2_DEFAULT_P: u32 = 1;

pub const ARGON2_MIN_M_KIB: u32 = 19_456;
pub const ARGON2_MAX_M_KIB: u32 = 262_144;
pub const ARGON2_MIN_T: u32 = 2;
pub const ARGON2_MAX_T: u32 = 10;
pub const ARGON2_MIN_P: u32 = 1;
pub const ARGON2_MAX_P: u32 = 4;

const ROLE_PASSWORD: u8 = 1;
const ROLE_RECOVERY: u8 = 2;

/// Parâmetros Argon2id validados dentro da faixa defensiva da arquitetura.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Argon2Params {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

impl Default for Argon2Params {
    fn default() -> Self {
        Self {
            m_kib: ARGON2_DEFAULT_M_KIB,
            t: ARGON2_DEFAULT_T,
            p: ARGON2_DEFAULT_P,
        }
    }
}

impl Argon2Params {
    pub fn validate(&self) -> Result<(), VaultCryptoError> {
        if !(ARGON2_MIN_M_KIB..=ARGON2_MAX_M_KIB).contains(&self.m_kib) {
            return Err(VaultCryptoError::InvalidArgon2Params("m fora de [19456, 262144] KiB"));
        }
        if !(ARGON2_MIN_T..=ARGON2_MAX_T).contains(&self.t) {
            return Err(VaultCryptoError::InvalidArgon2Params("t fora de [2, 10]"));
        }
        if !(ARGON2_MIN_P..=ARGON2_MAX_P).contains(&self.p) {
            return Err(VaultCryptoError::InvalidArgon2Params("p fora de [1, 4]"));
        }
        Ok(())
    }

    pub fn derive_kek(&self, password: &[u8], salt: &[u8; 16]) -> Result<Kek, VaultCryptoError> {
        self.validate()?;
        let params = Params::new(self.m_kib, self.t, self.p, Some(32))
            .map_err(|_| VaultCryptoError::InvalidArgon2Params("parâmetros rejeitados pelo argon2"))?;
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let mut kek = zeroize::Zeroizing::new([0u8; 32]);
        argon2
            .hash_password_into(password, salt, kek.as_mut())
            .map_err(|_| VaultCryptoError::KeyDerivationFailed)?;
        Ok(kek)
    }
}

/// Resultado do desbloqueio do header.
pub struct UnlockedHeader {
    pub dek_id: u32,
    pub dek: Dek,
    pub vault_id: [u8; 16],
    /// Presente apenas quando desbloqueado com senha (usado para trocar só a Recovery Key).
    pub session_kek: Option<Kek>,
    /// Presente apenas quando desbloqueado com Recovery Key.
    pub session_rkw: Option<Rkw>,
}

/// Header imutável do Cofre parseado e validado em tamanho/parâmetros.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultHeader {
    pub format_version: u16,
    pub header_version: u64,
    pub salt: [u8; 16],
    pub params: Argon2Params,
    pub nonce_kek: [u8; NONCE_LEN],
    pub ct_kek: [u8; WRAPPED_CT_LEN],
    pub nonce_rec: [u8; NONCE_LEN],
    pub ct_rec: [u8; WRAPPED_CT_LEN],
}

fn build_aad(prefix: &[u8; HEADER_AAD_PREFIX_LEN], role: u8) -> [u8; HEADER_AAD_PREFIX_LEN + 1] {
    let mut aad = [0u8; HEADER_AAD_PREFIX_LEN + 1];
    aad[..HEADER_AAD_PREFIX_LEN].copy_from_slice(prefix);
    aad[HEADER_AAD_PREFIX_LEN] = role;
    aad
}

fn encode_prefix(
    format_version: u16,
    header_version: u64,
    salt: &[u8; 16],
    params: Argon2Params,
) -> [u8; HEADER_AAD_PREFIX_LEN] {
    let mut p = [0u8; HEADER_AAD_PREFIX_LEN];
    p[0..4].copy_from_slice(HEADER_MAGIC);
    p[4..6].copy_from_slice(&format_version.to_le_bytes());
    p[6..14].copy_from_slice(&header_version.to_le_bytes());
    p[14..30].copy_from_slice(salt);
    p[30..34].copy_from_slice(&params.m_kib.to_le_bytes());
    p[34..38].copy_from_slice(&params.t.to_le_bytes());
    p[38..42].copy_from_slice(&params.p.to_le_bytes());
    p
}

fn wrap_payload(
    key: &[u8; 32],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8; HEADER_AAD_PREFIX_LEN + 1],
    dek: &[u8; 32],
    vault_id: &[u8; 16],
) -> Result<[u8; WRAPPED_CT_LEN], VaultCryptoError> {
    let mut payload = [0u8; PAYLOAD_LEN];
    payload[0..4].copy_from_slice(&DEK_ID_V1.to_le_bytes());
    payload[4..36].copy_from_slice(dek);
    payload[36..52].copy_from_slice(vault_id);

    let cipher = XChaCha20Poly1305::new(key.into());
    let ct = cipher
        .encrypt(XNonce::from_slice(nonce), Payload { msg: &payload, aad })
        .map_err(|_| VaultCryptoError::AuthenticationFailed)?;
    payload.zeroize();

    let mut out = [0u8; WRAPPED_CT_LEN];
    out.copy_from_slice(&ct);
    Ok(out)
}

fn unwrap_payload(
    key: &[u8; 32],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8; HEADER_AAD_PREFIX_LEN + 1],
    ct: &[u8; WRAPPED_CT_LEN],
) -> Result<(u32, Dek, [u8; 16]), VaultCryptoError> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut pt = cipher
        .decrypt(XNonce::from_slice(nonce), Payload { msg: ct, aad })
        .map_err(|_| VaultCryptoError::AuthenticationFailed)?;
    if pt.len() != PAYLOAD_LEN {
        pt.zeroize();
        return Err(VaultCryptoError::AuthenticationFailed);
    }
    let dek_id = u32::from_le_bytes([pt[0], pt[1], pt[2], pt[3]]);
    if dek_id != DEK_ID_V1 {
        pt.zeroize();
        return Err(VaultCryptoError::UnsupportedDekId(dek_id));
    }
    let mut dek = zeroize::Zeroizing::new([0u8; 32]);
    dek.copy_from_slice(&pt[4..36]);
    let mut vault_id = [0u8; 16];
    vault_id.copy_from_slice(&pt[36..52]);
    pt.zeroize();
    Ok((dek_id, dek, vault_id))
}

/// Extrai o `header_version` (20 dígitos decimais) de `<header_version:020>_<rand8>.hdr`.
pub fn parse_header_filename_version(filename: &str) -> Result<u64, VaultCryptoError> {
    let stem = filename
        .strip_suffix(".hdr")
        .ok_or(VaultCryptoError::InvalidHeaderLength(0))?;
    let (ver_str, rand_part) = stem
        .split_once('_')
        .ok_or(VaultCryptoError::InvalidHeaderLength(0))?;
    if ver_str.len() != 20
        || !ver_str.bytes().all(|b| b.is_ascii_digit())
        || rand_part.len() != 8
        || !rand_part
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(VaultCryptoError::InvalidHeaderLength(0));
    }
    ver_str
        .parse::<u64>()
        .map_err(|_| VaultCryptoError::Overflow)
}

impl VaultHeader {
    /// Cria um novo header `header_version = 1` com `DEK`, `vault_id`, `salt` e nonces frescos.
    pub fn create_new(
        password: &[u8],
        recovery_key: &RecoveryKey,
        params: Argon2Params,
    ) -> Result<(Self, Dek, [u8; 16]), VaultCryptoError> {
        let mut dek = zeroize::Zeroizing::new([0u8; 32]);
        let mut vault_id = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(dek.as_mut());
        rand::rngs::OsRng.fill_bytes(&mut vault_id);
        vault_id[6] = (vault_id[6] & 0x0F) | 0x40;
        vault_id[8] = (vault_id[8] & 0x3F) | 0x80;

        let hdr = Self::seal_with_fresh_random(1, password, &recovery_key.derive_rkw(), params, &dek, &vault_id)?;
        Ok((hdr, dek, vault_id))
    }

    /// Emite um novo header `header_version + 1` com `salt`, `nonce_kek` e `nonce_rec` **frescos**.
    /// Deve ser chamado após validar que `rkw` realmente decifra o `ct_rec` vigente (quando trocando só a senha).
    pub fn rewrap_next(
        &self,
        new_password_kek: &Kek,
        new_salt: [u8; 16],
        rkw: &Rkw,
        params: Argon2Params,
        dek: &Dek,
        vault_id: &[u8; 16],
    ) -> Result<Self, VaultCryptoError> {
        params.validate()?;
        let next_ver = self
            .header_version
            .checked_add(1)
            .ok_or(VaultCryptoError::Overflow)?;
        let mut nonce_kek = [0u8; NONCE_LEN];
        let mut nonce_rec = [0u8; NONCE_LEN];
        rand::rngs::OsRng.fill_bytes(&mut nonce_kek);
        rand::rngs::OsRng.fill_bytes(&mut nonce_rec);

        let prefix = encode_prefix(HEADER_FORMAT_VERSION, next_ver, &new_salt, params);
        let ct_kek = wrap_payload(
            new_password_kek,
            &nonce_kek,
            &build_aad(&prefix, ROLE_PASSWORD),
            dek,
            vault_id,
        )?;
        let ct_rec = wrap_payload(
            rkw,
            &nonce_rec,
            &build_aad(&prefix, ROLE_RECOVERY),
            dek,
            vault_id,
        )?;

        Ok(Self {
            format_version: HEADER_FORMAT_VERSION,
            header_version: next_ver,
            salt: new_salt,
            params,
            nonce_kek,
            ct_kek,
            nonce_rec,
            ct_rec,
        })
    }

    fn seal_with_fresh_random(
        header_version: u64,
        password: &[u8],
        rkw: &Rkw,
        params: Argon2Params,
        dek: &Dek,
        vault_id: &[u8; 16],
    ) -> Result<Self, VaultCryptoError> {
        params.validate()?;
        let mut salt = [0u8; 16];
        let mut nonce_kek = [0u8; NONCE_LEN];
        let mut nonce_rec = [0u8; NONCE_LEN];
        rand::rngs::OsRng.fill_bytes(&mut salt);
        rand::rngs::OsRng.fill_bytes(&mut nonce_kek);
        rand::rngs::OsRng.fill_bytes(&mut nonce_rec);

        let kek = params.derive_kek(password, &salt)?;
        let prefix = encode_prefix(HEADER_FORMAT_VERSION, header_version, &salt, params);
        let ct_kek = wrap_payload(&kek, &nonce_kek, &build_aad(&prefix, ROLE_PASSWORD), dek, vault_id)?;
        let ct_rec = wrap_payload(rkw, &nonce_rec, &build_aad(&prefix, ROLE_RECOVERY), dek, vault_id)?;

        Ok(Self {
            format_version: HEADER_FORMAT_VERSION,
            header_version,
            salt,
            params,
            nonce_kek,
            ct_kek,
            nonce_rec,
            ct_rec,
        })
    }

    /// Serializa para exatamente `226` bytes.
    pub fn to_bytes(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        let prefix = encode_prefix(self.format_version, self.header_version, &self.salt, self.params);
        out[0..42].copy_from_slice(&prefix);
        out[42..66].copy_from_slice(&self.nonce_kek);
        out[66..134].copy_from_slice(&self.ct_kek);
        out[134..158].copy_from_slice(&self.nonce_rec);
        out[158..226].copy_from_slice(&self.ct_rec);
        out
    }

    /// Faz parse defensivo exigindo exatamente `226` bytes e parâmetros Argon2id dentro do limite.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, VaultCryptoError> {
        if bytes.len() != HEADER_LEN {
            return Err(VaultCryptoError::InvalidHeaderLength(bytes.len()));
        }
        if &bytes[0..4] != HEADER_MAGIC {
            return Err(VaultCryptoError::InvalidMagic);
        }
        let format_version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if format_version != HEADER_FORMAT_VERSION {
            return Err(VaultCryptoError::UnsupportedFormatVersion(format_version));
        }
        let header_version = u64::from_le_bytes(bytes[6..14].try_into().unwrap());
        let salt: [u8; 16] = bytes[14..30].try_into().unwrap();
        let params = Argon2Params {
            m_kib: u32::from_le_bytes(bytes[30..34].try_into().unwrap()),
            t: u32::from_le_bytes(bytes[34..38].try_into().unwrap()),
            p: u32::from_le_bytes(bytes[38..42].try_into().unwrap()),
        };
        params.validate()?;

        Ok(Self {
            format_version,
            header_version,
            salt,
            params,
            nonce_kek: bytes[42..66].try_into().unwrap(),
            ct_kek: bytes[66..134].try_into().unwrap(),
            nonce_rec: bytes[134..158].try_into().unwrap(),
            ct_rec: bytes[158..226].try_into().unwrap(),
        })
    }

    /// Faz parse conferindo `header_version` contra o nome do arquivo e o *high-water mark*.
    pub fn from_bytes_checked(
        filename: &str,
        bytes: &[u8],
        hwm_version: Option<u64>,
    ) -> Result<Self, VaultCryptoError> {
        let name_ver = parse_header_filename_version(filename)?;
        let hdr = Self::from_bytes(bytes)?;
        if hdr.header_version != name_ver {
            return Err(VaultCryptoError::HeaderVersionMismatch {
                filename: name_ver,
                binary: hdr.header_version,
            });
        }
        if let Some(hwm) = hwm_version {
            if hdr.header_version < hwm {
                return Err(VaultCryptoError::HeaderVersionDowngrade {
                    found: hdr.header_version,
                    hwm,
                });
            }
        }
        Ok(hdr)
    }

    fn prefix_bytes(&self) -> [u8; HEADER_AAD_PREFIX_LEN] {
        encode_prefix(self.format_version, self.header_version, &self.salt, self.params)
    }

    /// Destranca com senha-mestra.
    pub fn unlock_with_password(&self, password: &[u8]) -> Result<UnlockedHeader, VaultCryptoError> {
        let kek = self.params.derive_kek(password, &self.salt)?;
        let aad = build_aad(&self.prefix_bytes(), ROLE_PASSWORD);
        let (dek_id, dek, vault_id) = unwrap_payload(&kek, &self.nonce_kek, &aad, &self.ct_kek)?;
        Ok(UnlockedHeader {
            dek_id,
            dek,
            vault_id,
            session_kek: Some(kek),
            session_rkw: None,
        })
    }

    /// Destranca com Recovery Key.
    pub fn unlock_with_recovery(
        &self,
        recovery_key: &RecoveryKey,
    ) -> Result<UnlockedHeader, VaultCryptoError> {
        let rkw = recovery_key.derive_rkw();
        let (dek_id, dek, vault_id) = self.unlock_with_rkw(&rkw)?;
        Ok(UnlockedHeader {
            dek_id,
            dek,
            vault_id,
            session_kek: None,
            session_rkw: Some(rkw),
        })
    }

    /// Verifica se um `rkw` em cache decifra o `ct_rec` do header atual.
    pub fn verify_rkw(&self, rkw: &Rkw) -> bool {
        self.unlock_with_rkw(rkw).is_ok()
    }

    fn unlock_with_rkw(&self, rkw: &Rkw) -> Result<(u32, Dek, [u8; 16]), VaultCryptoError> {
        let aad = build_aad(&self.prefix_bytes(), ROLE_RECOVERY);
        unwrap_payload(rkw, &self.nonce_rec, &aad, &self.ct_rec)
    }

    /// Nome canônico do arquivo: `<header_version:020>_<rand8>.hdr`.
    pub fn canonical_filename(&self) -> String {
        let mut r = [0u8; 4];
        rand::rngs::OsRng.fill_bytes(&mut r);
        format!(
            "{:020}_{:02x}{:02x}{:02x}{:02x}.hdr",
            self.header_version, r[0], r[1], r[2], r[3]
        )
    }
}
