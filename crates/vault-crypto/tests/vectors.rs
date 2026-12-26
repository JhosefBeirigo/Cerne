use vault_crypto::{
    ARGON2_MAX_M_KIB, ARGON2_MAX_P, ARGON2_MAX_T, ARGON2_MIN_M_KIB, ARGON2_MIN_P, ARGON2_MIN_T,
    Argon2Params, CONTAINER_HEADER_LEN, ContainerHeader, ContainerKind, DEFAULT_CHUNK_SIZE,
    HEADER_LEN, MIN_PLAINTEXT_LEN, POLY1305_TAG_LEN, RecoveryKey, VaultCryptoError, VaultHeader,
    decode_recovery_key, decrypt_container, derive_device_object_name, derive_name_key,
    derive_staging_key, derive_state_key, derive_vault_conflict_entry_id, encode_recovery_key,
    encrypt_container, padme_len, padded_plaintext_len, parse_header_filename_version,
    read_plaintext_range,
};

fn fast_params() -> Argon2Params {
    Argon2Params {
        m_kib: ARGON2_MIN_M_KIB,
        t: ARGON2_MIN_T,
        p: ARGON2_MIN_P,
    }
}

#[test]
fn recovery_key_roundtrip_and_canonicalization() {
    let rk = RecoveryKey::generate();
    assert_eq!(format!("{rk:?}"), "RecoveryKey(<redacted>)");

    let encoded = encode_recovery_key(&rk);
    let groups: Vec<&str> = encoded.split('-').collect();
    assert_eq!(groups.len(), 11);
    assert!(groups.iter().all(|g| g.len() == 5));
    assert_eq!(encoded.replace('-', "").len(), 55);

    let decoded = decode_recovery_key(&encoded).expect("decode válido");
    assert_eq!(decoded.as_bytes(), rk.as_bytes());

    // Canonicalização: minúsculas, espaços, sem hífens, O->0, I/L->1.
    let mangled = encoded
        .replace('-', " ")
        .to_lowercase()
        .replace('0', "o")
        .replace('1', "l");
    let decoded2 = decode_recovery_key(&mangled).expect("decode canonicalizado");
    assert_eq!(decoded2.as_bytes(), rk.as_bytes());

    let mangled_i = encoded.replace('-', "").replace('1', "I");
    let decoded3 = decode_recovery_key(&mangled_i).expect("decode com I->1");
    assert_eq!(decoded3.as_bytes(), rk.as_bytes());
}

#[test]
fn recovery_key_rejects_bad_checksum_padding_length_and_chars() {
    let rk = RecoveryKey::from_bytes([0x42; 32]);
    let encoded = rk.encode();

    // Caractere fora do alfabeto Crockford ('U').
    let mut chars: Vec<char> = encoded.chars().collect();
    chars[0] = 'U';
    let bad_char: String = chars.into_iter().collect();
    assert!(matches!(
        decode_recovery_key(&bad_char),
        Err(VaultCryptoError::InvalidRecoveryKey(_))
    ));

    // Comprimento incorreto.
    assert!(matches!(
        decode_recovery_key(&encoded[..encoded.len() - 1]),
        Err(VaultCryptoError::InvalidRecoveryKey(_))
    ));

    // Checksum adulterado (troca o primeiro caractere por outro válido).
    let mut chars: Vec<char> = encoded.chars().collect();
    chars[0] = if chars[0] == '0' { '2' } else { '0' };
    let bad_chk: String = chars.into_iter().collect();
    assert!(matches!(
        decode_recovery_key(&bad_chk),
        Err(VaultCryptoError::InvalidRecoveryKey("checksum inválido"))
    ));

    // 3 bits finais de padding não-zero: o 55º caractere carrega 2 bits de checksum + 3 bits de padding.
    let alphabet = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut chars: Vec<char> = encoded.chars().collect();
    let last = chars.pop().unwrap();
    let pos = alphabet.iter().position(|&b| b as char == last).unwrap();
    // Flip bit 0 (padding bit).
    chars.push(alphabet[pos ^ 1] as char);
    let bad_pad: String = chars.into_iter().collect();
    assert!(matches!(
        decode_recovery_key(&bad_pad),
        Err(VaultCryptoError::InvalidRecoveryKey(
            "bits de padding não-zero"
        ))
    ));
}

#[test]
fn header_create_unlock_aad_tamper_and_rewrap() {
    let rk = RecoveryKey::generate();
    let password = b"senha-mestra-bem-forte";
    let (hdr, dek, vault_id) =
        VaultHeader::create_new(password, &rk, fast_params()).expect("create_new");

    // Bits UUIDv4 e variante RFC 4122/9562.
    assert_eq!(vault_id[6] & 0xF0, 0x40);
    assert_eq!(vault_id[8] & 0xC0, 0x80);

    let raw = hdr.to_bytes();
    assert_eq!(raw.len(), HEADER_LEN);
    assert_eq!(HEADER_LEN, 226);

    let parsed = VaultHeader::from_bytes(&raw).expect("from_bytes");
    assert_eq!(parsed, hdr);

    let unlocked_pw = parsed
        .unlock_with_password(password)
        .expect("unlock com senha");
    assert_eq!(unlocked_pw.dek.as_ref(), dek.as_ref());
    assert_eq!(unlocked_pw.vault_id, vault_id);
    assert!(unlocked_pw.session_kek.is_some());
    assert!(unlocked_pw.session_rkw.is_none());

    let unlocked_rk = parsed
        .unlock_with_recovery(&rk)
        .expect("unlock com recovery");
    assert_eq!(unlocked_rk.dek.as_ref(), dek.as_ref());
    assert_eq!(unlocked_rk.vault_id, vault_id);
    assert!(unlocked_rk.session_kek.is_none());
    let rkw = unlocked_rk.session_rkw.expect("session_rkw");
    assert!(parsed.verify_rkw(&rkw));

    // Senha/RK errada falha.
    assert!(matches!(
        parsed.unlock_with_password(b"senha-errada"),
        Err(VaultCryptoError::AuthenticationFailed)
    ));
    let other_rk = RecoveryKey::generate();
    assert!(matches!(
        parsed.unlock_with_recovery(&other_rk),
        Err(VaultCryptoError::AuthenticationFailed)
    ));
    assert!(!parsed.verify_rkw(&other_rk.derive_rkw()));

    // Adulteração em qualquer byte do prefixo AAD (0..42) falha autenticação ou parse.
    for i in 0..42 {
        let mut tampered = raw;
        tampered[i] ^= 0x01;
        if let Ok(t_hdr) = VaultHeader::from_bytes(&tampered) {
            assert!(
                t_hdr.unlock_with_password(password).is_err(),
                "byte {i} do AAD não invalidou unlock_with_password"
            );
            assert!(
                t_hdr.unlock_with_recovery(&rk).is_err(),
                "byte {i} do AAD não invalidou unlock_with_recovery"
            );
        }
    }

    // Rewrap incrementa header_version, gera nonces frescos e preserva DEK/vault_id.
    let new_password = b"nova-senha-mestra";
    let new_salt = [0x99u8; 16];
    let new_kek = fast_params().derive_kek(new_password, &new_salt).unwrap();
    let hdr2 = hdr
        .rewrap_next(&new_kek, new_salt, &rkw, fast_params(), &dek, &vault_id)
        .expect("rewrap_next");
    assert_eq!(hdr2.header_version, 2);
    assert_ne!(hdr2.nonce_kek, hdr.nonce_kek);
    assert_ne!(hdr2.nonce_rec, hdr.nonce_rec);
    assert!(hdr2.unlock_with_password(password).is_err());
    let u2 = hdr2
        .unlock_with_password(new_password)
        .expect("unlock nova senha");
    assert_eq!(u2.dek.as_ref(), dek.as_ref());
    assert_eq!(u2.vault_id, vault_id);
    assert_eq!(
        hdr2.unlock_with_recovery(&rk).unwrap().dek.as_ref(),
        dek.as_ref()
    );
}

#[test]
fn header_filename_hwm_and_argon2_bounds() {
    let rk = RecoveryKey::generate();
    let (hdr, _, _) = VaultHeader::create_new(b"pw", &rk, fast_params()).unwrap();
    let raw = hdr.to_bytes();

    let fname = hdr.canonical_filename();
    assert_eq!(parse_header_filename_version(&fname).unwrap(), 1);
    assert!(VaultHeader::from_bytes_checked(&fname, &raw, Some(1)).is_ok());
    assert!(matches!(
        VaultHeader::from_bytes_checked(&fname, &raw, Some(2)),
        Err(VaultCryptoError::HeaderVersionDowngrade { found: 1, hwm: 2 })
    ));

    let wrong_name = "00000000000000000002_deadbeef.hdr";
    assert!(matches!(
        VaultHeader::from_bytes_checked(wrong_name, &raw, None),
        Err(VaultCryptoError::HeaderVersionMismatch {
            filename: 2,
            binary: 1
        })
    ));

    assert!(parse_header_filename_version("1_deadbeef.hdr").is_err());
    assert!(parse_header_filename_version("00000000000000000001_DEADBEEF.hdr").is_err());

    // Limites Argon2id.
    for bad in [
        Argon2Params {
            m_kib: ARGON2_MIN_M_KIB - 1,
            t: 2,
            p: 1,
        },
        Argon2Params {
            m_kib: ARGON2_MAX_M_KIB + 1,
            t: 2,
            p: 1,
        },
        Argon2Params {
            m_kib: ARGON2_MIN_M_KIB,
            t: ARGON2_MIN_T - 1,
            p: 1,
        },
        Argon2Params {
            m_kib: ARGON2_MIN_M_KIB,
            t: ARGON2_MAX_T + 1,
            p: 1,
        },
        Argon2Params {
            m_kib: ARGON2_MIN_M_KIB,
            t: 2,
            p: 0,
        },
        Argon2Params {
            m_kib: ARGON2_MIN_M_KIB,
            t: 2,
            p: ARGON2_MAX_P + 1,
        },
    ] {
        assert!(matches!(
            bad.validate(),
            Err(VaultCryptoError::InvalidArgon2Params(_))
        ));
    }
}

#[test]
fn padme_exact_vectors() {
    assert_eq!(padme_len(0), 0);
    assert_eq!(padme_len(1), 1);

    let cases = [
        (0u64, MIN_PLAINTEXT_LEN),
        (96, 4096),
        (97, 4096),
        (4088, 4096),
        (4089, 4352),
        (10_232, 10_240),
        (10_233, 10_752),
        (32_760, 32_768),
        (32_761, 34_816),
        (65_528, 65_536),
        (65_529, 67_584),
        (67_576, 67_584),
        (67_577, 69_632),
    ];
    for (content_len, expected_padded) in cases {
        assert_eq!(
            padded_plaintext_len(content_len).unwrap(),
            expected_padded,
            "content_len={content_len}"
        );
    }
    assert!(matches!(
        padded_plaintext_len(u64::MAX),
        Err(VaultCryptoError::Overflow)
    ));
}

#[test]
fn container_roundtrip_range_and_tamper_checks() {
    let dek = [0x5Au8; 32];
    let object_id = [0x11u8; 16];

    for size in [0usize, 4088, 4089, 65_535, 65_536, 65_537, 140_000] {
        let data: Vec<u8> = (0..size).map(|i| (i.wrapping_mul(31) ^ 0xA5) as u8).collect();
        let (hdr, ct) = encrypt_container(&dek, ContainerKind::Blob, object_id, 7, &data)
            .expect("encrypt_container");
        assert_eq!(hdr.kind, ContainerKind::Blob);
        assert_eq!(hdr.object_id, object_id);
        assert_eq!(hdr.seq, 7);

        let expected_padded = padded_plaintext_len(size as u64).unwrap() as usize;
        let expected_chunks = expected_padded.div_ceil(DEFAULT_CHUNK_SIZE as usize);
        assert_eq!(
            ct.len(),
            CONTAINER_HEADER_LEN + expected_padded + expected_chunks * POLY1305_TAG_LEN
        );

        let (hdr2, pt) = decrypt_container(&dek, &object_id, &ct).expect("decrypt_container");
        assert_eq!(hdr2, hdr);
        assert_eq!(pt, data);

        // Leitura aleatória: vazio, início, fim e cruzando fronteira de chunk.
        assert_eq!(
            read_plaintext_range(&dek, &object_id, &ct, 0, 0).unwrap(),
            Vec::<u8>::new()
        );
        if size > 0 {
            let begin = (size / 3) as u64;
            let end = ((size * 2) / 3).max(begin as usize + 1) as u64;
            let slice = read_plaintext_range(&dek, &object_id, &ct, begin, end).unwrap();
            assert_eq!(slice, &data[begin as usize..end as usize]);
        }
        assert!(matches!(
            read_plaintext_range(&dek, &object_id, &ct, size as u64, size as u64 + 1),
            Err(VaultCryptoError::RangeOutOfBounds)
        ));
    }

    // Troca de object_id falha.
    let (_hdr, ct) = encrypt_container(&dek, ContainerKind::Blob, object_id, 1, b"segredo").unwrap();
    let wrong_id = [0x22u8; 16];
    assert!(matches!(
        decrypt_container(&dek, &wrong_id, &ct),
        Err(VaultCryptoError::ObjectIdMismatch)
    ));

    // Bytes extras / truncamento / adulteração de tag ou header.
    let mut with_extra = ct.clone();
    with_extra.push(0x00);
    assert!(decrypt_container(&dek, &object_id, &with_extra).is_err());

    let mut truncated = ct.clone();
    truncated.pop();
    assert!(decrypt_container(&dek, &object_id, &truncated).is_err());

    let mut bad_tag = ct.clone();
    *bad_tag.last_mut().unwrap() ^= 0x01;
    assert!(matches!(
        decrypt_container(&dek, &object_id, &bad_tag),
        Err(VaultCryptoError::AuthenticationFailed)
    ));

    let mut bad_hdr = ct.clone();
    bad_hdr[7] = 1; // flags != 0
    assert!(matches!(
        ContainerHeader::from_bytes(&bad_hdr),
        Err(VaultCryptoError::InvalidHeaderFlags(1))
    ));

    // Staging usa domínio de chave distinto de Blob.
    let (_h_stg, ct_stg) =
        encrypt_container(&dek, ContainerKind::Staging, object_id, 1, b"staging").unwrap();
    let mut forged = ct_stg.clone();
    forged[0..4].copy_from_slice(ContainerKind::Blob.magic());
    forged[6] = ContainerKind::Blob as u8;
    assert!(matches!(
        decrypt_container(&dek, &object_id, &forged),
        Err(VaultCryptoError::AuthenticationFailed)
    ));
}

#[test]
fn domain_separated_key_derivations() {
    let dek = [0x77u8; 32];
    let dev = [0x33u8; 16];
    let name_key = derive_name_key(&dek);
    let state_key = derive_state_key(&dek);
    let staging_key = derive_staging_key(&dek);
    assert_ne!(name_key.as_ref(), state_key.as_ref());
    assert_ne!(name_key.as_ref(), staging_key.as_ref());
    assert_ne!(state_key.as_ref(), staging_key.as_ref());

    let cat = derive_device_object_name(&name_key, &dev, true);
    let read = derive_device_object_name(&name_key, &dev, false);
    assert_ne!(cat, read);

    let entry = [0xAAu8; 16];
    let loser = [0xBBu8; 16];
    let cid1 = derive_vault_conflict_entry_id(&entry, &loser);
    let cid2 = derive_vault_conflict_entry_id(&entry, &loser);
    assert_eq!(cid1, cid2);
    assert_eq!(cid1[6] & 0xF0, 0x40);
    assert_eq!(cid1[8] & 0xC0, 0x80);
}
