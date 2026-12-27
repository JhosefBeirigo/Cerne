//! Recovery Key de 256 bits em Crockford Base32 com checksum BLAKE3 de 16 bits.
//! Total: 272 bits -> 55 caracteres Crockford Base32 (3 bits finais de padding = 0), em 11 grupos de 5.

use std::fmt;

use rand::RngCore;
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{Rkw, VaultCryptoError};

const CROCKFORD_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const RECOVERY_KEY_BYTES: usize = 32;
const CHECKSUM_BYTES: usize = 2;
const TOTAL_BITS_LEN: usize = RECOVERY_KEY_BYTES + CHECKSUM_BYTES; // 34 bytes = 272 bits
const ENCODED_CHARS: usize = 55; // ceil(272 / 5) = 55 (55 * 5 = 275 -> 3 bits de padding)
const MAX_RECOVERY_INPUT_CHARS: usize = 256;

/// Chave de recuperação de 256 bits (zeroizada no `Drop`, `Debug` redigido).
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct RecoveryKey([u8; RECOVERY_KEY_BYTES]);

impl fmt::Debug for RecoveryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryKey(<redacted>)")
    }
}

impl RecoveryKey {
    /// Gera uma nova Recovery Key com CSPRNG do SO.
    pub fn generate() -> Result<Self, VaultCryptoError> {
        let mut key = [0u8; RECOVERY_KEY_BYTES];
        rand::rngs::OsRng
            .try_fill_bytes(&mut key)
            .map_err(|_| VaultCryptoError::KeyDerivationFailed)?;
        Ok(Self(key))
    }

    /// Constrói a partir de 32 bytes crus.
    pub fn from_bytes(bytes: [u8; RECOVERY_KEY_BYTES]) -> Self {
        Self(bytes)
    }

    /// Acesso aos 32 bytes crus.
    pub fn as_bytes(&self) -> &[u8; RECOVERY_KEY_BYTES] {
        &self.0
    }

    /// Deriva `RKW` (256 bits) via BLAKE3 com separação de domínio.
    pub fn derive_rkw(&self) -> Rkw {
        let derived = Zeroizing::new(blake3::derive_key("cerne-vault-recovery-wrap-v1", &self.0));
        Rkw::from_bytes(*derived)
    }

    /// Codifica em Crockford Base32 com checksum de 16 bits (11 grupos de 5 caracteres).
    pub fn encode(&self) -> Zeroizing<String> {
        encode_recovery_key(self)
    }
}

fn recovery_checksum(key: &[u8; RECOVERY_KEY_BYTES]) -> [u8; CHECKSUM_BYTES] {
    let derived = Zeroizing::new(blake3::derive_key("cerne-vault-recovery-chk-v1", key));
    [derived[0], derived[1]]
}

fn decode_crockford_char(c: char) -> Result<u8, VaultCryptoError> {
    let val = match c.to_ascii_uppercase() {
        '0' | 'O' => 0,
        '1' | 'I' | 'L' => 1,
        '2' => 2,
        '3' => 3,
        '4' => 4,
        '5' => 5,
        '6' => 6,
        '7' => 7,
        '8' => 8,
        '9' => 9,
        'A' => 10,
        'B' => 11,
        'C' => 12,
        'D' => 13,
        'E' => 14,
        'F' => 15,
        'G' => 16,
        'H' => 17,
        'J' => 18,
        'K' => 19,
        'M' => 20,
        'N' => 21,
        'P' => 22,
        'Q' => 23,
        'R' => 24,
        'S' => 25,
        'T' => 26,
        'V' => 27,
        'W' => 28,
        'X' => 29,
        'Y' => 30,
        'Z' => 31,
        _ => return Err(VaultCryptoError::InvalidRecoveryKey("caractere inválido")),
    };
    Ok(val)
}

/// Codifica `RecoveryKey` em 55 chars Crockford Base32 agrupados como `11 × 5`.
pub fn encode_recovery_key(key: &RecoveryKey) -> Zeroizing<String> {
    let chk = recovery_checksum(&key.0);
    let mut payload = Zeroizing::new([0u8; TOTAL_BITS_LEN]);
    payload[..RECOVERY_KEY_BYTES].copy_from_slice(&key.0);
    payload[RECOVERY_KEY_BYTES..].copy_from_slice(&chk);

    let mut raw_chars = Zeroizing::new([0u8; ENCODED_CHARS]);
    let mut out_idx = 0usize;
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &b in payload.iter() {
        acc = (acc << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            let idx = ((acc >> bits) & 0x1F) as usize;
            raw_chars[out_idx] = CROCKFORD_ALPHABET[idx];
            out_idx += 1;
        }
    }
    if bits > 0 {
        let idx = ((acc << (5 - bits)) & 0x1F) as usize;
        raw_chars[out_idx] = CROCKFORD_ALPHABET[idx];
        out_idx += 1;
    }
    acc.zeroize();

    debug_assert_eq!(out_idx, ENCODED_CHARS);
    let mut formatted = Zeroizing::new(String::with_capacity(ENCODED_CHARS + 10));
    for (i, &ch) in raw_chars.iter().enumerate() {
        if i > 0 && i % 5 == 0 {
            formatted.push('-');
        }
        formatted.push(ch as char);
    }
    formatted
}

/// Decodifica uma string Crockford Base32 (ignora hífens `'-'`, espaços ASCII e caixa; mapeia `O->0`, `I/L->1`).
/// Não aloca memória proporcional à entrada e limita o comprimento total contra strings gigantes de separadores.
/// Valida os 3 bits finais de padding (zero) e checksum em tempo constante.
pub fn decode_recovery_key(input: &str) -> Result<RecoveryKey, VaultCryptoError> {
    if input.len() > MAX_RECOVERY_INPUT_CHARS {
        return Err(VaultCryptoError::InvalidRecoveryKey("comprimento inválido"));
    }
    let mut symbols = Zeroizing::new([0u8; ENCODED_CHARS]);
    let mut count = 0usize;
    for c in input.chars() {
        if c == '-' || c.is_ascii_whitespace() {
            continue;
        }
        if count == ENCODED_CHARS {
            return Err(VaultCryptoError::InvalidRecoveryKey("comprimento inválido"));
        }
        symbols[count] = decode_crockford_char(c)?;
        count += 1;
    }
    if count != ENCODED_CHARS {
        return Err(VaultCryptoError::InvalidRecoveryKey("comprimento inválido"));
    }

    let mut bytes = Zeroizing::new([0u8; TOTAL_BITS_LEN]);
    let mut b_idx = 0usize;
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &s in symbols.iter() {
        acc = (acc << 5) | u32::from(s);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            if b_idx == TOTAL_BITS_LEN {
                acc.zeroize();
                return Err(VaultCryptoError::InvalidRecoveryKey("payload inválido"));
            }
            bytes[b_idx] = ((acc >> bits) & 0xFF) as u8;
            b_idx += 1;
        }
    }
    // Os 3 bits remanescentes de padding devem ser obrigatoriamente zero.
    let bad_pad = bits != 3 || (acc & 0x07) != 0;
    acc.zeroize();
    if bad_pad {
        return Err(VaultCryptoError::InvalidRecoveryKey(
            "bits de padding não-zero",
        ));
    }
    if b_idx != TOTAL_BITS_LEN {
        return Err(VaultCryptoError::InvalidRecoveryKey("payload inválido"));
    }

    let mut key = [0u8; RECOVERY_KEY_BYTES];
    key.copy_from_slice(&bytes[..RECOVERY_KEY_BYTES]);
    let expected_chk = recovery_checksum(&key);
    if !bool::from(expected_chk.ct_eq(&bytes[RECOVERY_KEY_BYTES..])) {
        key.zeroize();
        return Err(VaultCryptoError::InvalidRecoveryKey("checksum inválido"));
    }
    Ok(RecoveryKey(key))
}
