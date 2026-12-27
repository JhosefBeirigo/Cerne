use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};

use vault_crypto::{
    ARGON2_MAX_M_KIB, ARGON2_MAX_P, ARGON2_MAX_T, ARGON2_MIN_M_KIB, ARGON2_MIN_P, ARGON2_MIN_T,
    Argon2Params, CHUNK_STRIDE, CONTAINER_HEADER_LEN, ContainerHeader, ContainerKind,
    DEFAULT_CHUNK_SIZE, Dek, DeviceObjectKind, HEADER_LEN, Kek, MIN_PLAINTEXT_LEN,
    POLY1305_TAG_LEN, READING_MAX_PLAINTEXT_LEN, RecoveryKey, VaultCryptoError, VaultHeader,
    decode_recovery_key, decrypt_container, derive_device_object_name, derive_name_key,
    derive_staging_key, derive_state_key, derive_vault_conflict_entry_id, encode_recovery_key,
    encrypt_container, padded_plaintext_len, padme_len, parse_header_filename_version,
    read_plaintext_range,
};

fn fast_params() -> Argon2Params {
    Argon2Params {
        m_kib: ARGON2_MIN_M_KIB,
        t: ARGON2_MIN_T,
        p: ARGON2_MIN_P,
    }
}

/// Constrói um contêiner autenticado arbitrário (permitindo forjar `content_len` ou padding não-zero nos testes).
fn forge_container(
    dek: &Dek,
    kind: ContainerKind,
    object_id: [u8; 16],
    seq: u64,
    content_len_field: u64,
    logical_len: usize,
    corrupt_pad_at: Option<usize>,
) -> Vec<u8> {
    let header = ContainerHeader {
        kind,
        format_version: 1,
        flags: 0,
        dek_id: 1,
        chunk_size: DEFAULT_CHUNK_SIZE,
        nonce_base: [0x33; 24],
        object_id,
        seq,
    };
    let hb = header.to_bytes();
    let mut mat = [0u8; 32 + CONTAINER_HEADER_LEN];
    let ctx = if kind == ContainerKind::Staging {
        let sk = derive_staging_key(dek);
        mat[..32].copy_from_slice(sk.as_bytes());
        "cerne-vault-staging-container-v1"
    } else {
        mat[..32].copy_from_slice(dek.as_bytes());
        "cerne-vault-container-v1"
    };
    mat[32..].copy_from_slice(&hb);
    let fk = blake3::derive_key(ctx, &mat);
    let cipher = XChaCha20Poly1305::new(fk.as_ref().into());

    let mut logical = vec![0u8; logical_len];
    logical[0..8].copy_from_slice(&content_len_field.to_le_bytes());
    if let Some(pos) = corrupt_pad_at {
        logical[pos] = 0xAA;
    }

    let cs = DEFAULT_CHUNK_SIZE as usize;
    let chunk_count = logical.len().div_ceil(cs);
    let mut out = Vec::with_capacity(CONTAINER_HEADER_LEN + logical.len() + chunk_count * 16);
    out.extend_from_slice(&hb);
    for (idx, chunk) in logical.chunks(cs).enumerate() {
        let is_final = idx + 1 == chunk_count;
        let mut nonce = header.nonce_base;
        let idb = (idx as u64).to_le_bytes();
        for i in 0..8 {
            nonce[i] ^= idb[i];
        }
        let mut aad = [0u8; CONTAINER_HEADER_LEN + 9];
        aad[..CONTAINER_HEADER_LEN].copy_from_slice(&hb);
        aad[CONTAINER_HEADER_LEN..CONTAINER_HEADER_LEN + 8].copy_from_slice(&idb);
        aad[CONTAINER_HEADER_LEN + 8] = u8::from(is_final);
        let ct = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: chunk,
                    aad: &aad,
                },
            )
            .unwrap();
        out.extend_from_slice(&ct);
    }
    out
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn kat_deterministic_vectors() {
    let dek = Dek::from_bytes([0x01; 32]);
    let dev = [0x02; 16];
    let rk = RecoveryKey::from_bytes([0x42; 32]);
    let name_key = derive_name_key(&dek);

    assert_eq!(
        rk.encode().as_str(),
        "89144-GJ289-144GJ-28914-4GJ28-9144G-J2891-44GJ2-89144-GJ289-169FR"
    );
    assert_eq!(
        to_hex(name_key.as_bytes()),
        "284d7e9ad7b5cf79af29517aff685787b6e698c660ed917f2e092ac6d5c92418"
    );
    assert_eq!(
        to_hex(derive_state_key(&dek).as_bytes()),
        "59b6888b36b033eec50e220a8bd863e90bedcc652aeeeed2988bda5f8f54e81c"
    );
    assert_eq!(
        to_hex(derive_staging_key(&dek).as_bytes()),
        "624f74aecd6d5eedd2c4960751e211f9eab84120c5e0a100bf9b8c7f62c2b332"
    );
    assert_eq!(
        to_hex(&derive_device_object_name(
            &name_key,
            &dev,
            DeviceObjectKind::Catalog
        )),
        "e011fa1b6c69fd636768744ee744452e"
    );
    assert_eq!(
        to_hex(&derive_device_object_name(
            &name_key,
            &dev,
            DeviceObjectKind::Reading
        )),
        "84746eca7393257117337c435e83f36e"
    );
    let cid = derive_vault_conflict_entry_id(&[0xAA; 16], &[0xBB; 16]);
    assert_eq!(to_hex(&cid), "04c330f1a9784172b244eda9b38e7689");
    assert_eq!(cid[6] & 0xF0, 0x40);
    assert_eq!(cid[8] & 0xC0, 0x80);

    // Debug redigido em todos os newtypes de chave.
    assert_eq!(format!("{dek:?}"), "Dek(<redacted>)");
    assert_eq!(
        format!("{:?}", Kek::from_bytes([0x03; 32])),
        "Kek(<redacted>)"
    );
    assert_eq!(format!("{:?}", rk.derive_rkw()), "Rkw(<redacted>)");
    assert_eq!(format!("{name_key:?}"), "NameKey(<redacted>)");
    assert_eq!(
        format!("{:?}", derive_state_key(&dek)),
        "StateKey(<redacted>)"
    );
    assert_eq!(
        format!("{:?}", derive_staging_key(&dek)),
        "StagingKey(<redacted>)"
    );
}

#[test]
fn recovery_key_roundtrip_canonicalization_and_rejections() {
    let rk = RecoveryKey::generate().unwrap();
    assert_eq!(format!("{rk:?}"), "RecoveryKey(<redacted>)");
    assert_eq!(format!("{:?}", rk.derive_rkw()), "Rkw(<redacted>)");

    let encoded = encode_recovery_key(&rk);
    let groups: Vec<&str> = encoded.split('-').collect();
    assert_eq!(groups.len(), 11);
    assert!(groups.iter().all(|g| g.len() == 5));
    assert_eq!(encoded.replace('-', "").len(), 55);

    let decoded = decode_recovery_key(&encoded).expect("decode válido");
    assert_eq!(decoded.as_bytes(), rk.as_bytes());

    let mangled = encoded
        .replace('-', " ")
        .to_lowercase()
        .replace('0', "o")
        .replace('1', "l");
    assert_eq!(
        decode_recovery_key(&mangled).unwrap().as_bytes(),
        rk.as_bytes()
    );

    let mangled_i = encoded.replace('-', "").replace('1', "I");
    assert_eq!(
        decode_recovery_key(&mangled_i).unwrap().as_bytes(),
        rk.as_bytes()
    );

    // Caractere fora do alfabeto Crockford ('U').
    let mut chars: Vec<char> = encoded.chars().collect();
    chars[0] = 'U';
    assert!(matches!(
        decode_recovery_key(&chars.into_iter().collect::<String>()),
        Err(VaultCryptoError::InvalidRecoveryKey(_))
    ));

    // Curta e longa demais (incluindo entrada gigante).
    assert!(matches!(
        decode_recovery_key(&encoded[..encoded.len() - 1]),
        Err(VaultCryptoError::InvalidRecoveryKey("comprimento inválido"))
    ));
    let too_long = format!("{}0", encoded.as_str());
    assert!(matches!(
        decode_recovery_key(&too_long),
        Err(VaultCryptoError::InvalidRecoveryKey("comprimento inválido"))
    ));
    let huge = "0".repeat(10_000);
    assert!(matches!(
        decode_recovery_key(&huge),
        Err(VaultCryptoError::InvalidRecoveryKey("comprimento inválido"))
    ));
    let many_hyphens = "-".repeat(300);
    assert!(matches!(
        decode_recovery_key(&many_hyphens),
        Err(VaultCryptoError::InvalidRecoveryKey("comprimento inválido"))
    ));

    // Checksum adulterado.
    let mut chars: Vec<char> = encoded.chars().collect();
    chars[0] = if chars[0] == '0' { '2' } else { '0' };
    assert!(matches!(
        decode_recovery_key(&chars.into_iter().collect::<String>()),
        Err(VaultCryptoError::InvalidRecoveryKey("checksum inválido"))
    ));

    // 3 bits finais de padding não-zero.
    let alphabet = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut chars: Vec<char> = encoded.chars().collect();
    let last = chars.pop().unwrap();
    let pos = alphabet.iter().position(|&b| b as char == last).unwrap();
    chars.push(alphabet[pos ^ 1] as char);
    assert!(matches!(
        decode_recovery_key(&chars.into_iter().collect::<String>()),
        Err(VaultCryptoError::InvalidRecoveryKey(
            "bits de padding não-zero"
        ))
    ));
}

#[test]
fn header_create_unlock_aad_tamper_and_rotations() {
    let rk = RecoveryKey::generate().unwrap();
    let password = b"senha-mestra-bem-forte";
    let (hdr, dek, vault_id) =
        VaultHeader::create_new(password, &rk, fast_params()).expect("create_new");

    assert_eq!(vault_id[6] & 0xF0, 0x40);
    assert_eq!(vault_id[8] & 0xC0, 0x80);

    let raw = hdr.to_bytes();
    assert_eq!(raw.len(), HEADER_LEN);
    assert_eq!(HEADER_LEN, 226);

    let parsed = VaultHeader::from_bytes(&raw).expect("from_bytes");
    assert_eq!(parsed, hdr);

    // Tamanho != 226 (curto e longo), magic, format_version, header_version == 0.
    assert!(matches!(
        VaultHeader::from_bytes(&raw[..225]),
        Err(VaultCryptoError::InvalidHeaderLength(225))
    ));
    let mut too_long_hdr = raw.to_vec();
    too_long_hdr.push(0);
    assert!(matches!(
        VaultHeader::from_bytes(&too_long_hdr),
        Err(VaultCryptoError::InvalidHeaderLength(227))
    ));
    let mut bad_magic = raw;
    bad_magic[0] = b'X';
    assert!(matches!(
        VaultHeader::from_bytes(&bad_magic),
        Err(VaultCryptoError::InvalidMagic)
    ));
    let mut bad_fv = raw;
    bad_fv[4] = 2;
    assert!(matches!(
        VaultHeader::from_bytes(&bad_fv),
        Err(VaultCryptoError::UnsupportedFormatVersion(2))
    ));
    let mut zero_ver = raw;
    zero_ver[6..14].fill(0);
    assert!(matches!(
        VaultHeader::from_bytes(&zero_ver),
        Err(VaultCryptoError::InvalidHeaderVersion)
    ));

    let unlocked_pw = parsed
        .unlock_with_password(password)
        .expect("unlock com senha");
    assert_eq!(unlocked_pw.dek.as_bytes(), dek.as_bytes());
    assert_eq!(unlocked_pw.vault_id, vault_id);
    assert!(unlocked_pw.session_kek.is_some());
    assert!(unlocked_pw.session_rkw.is_none());
    assert!(format!("{unlocked_pw:?}").contains("<redacted>"));

    let unlocked_rk = parsed
        .unlock_with_recovery(&rk)
        .expect("unlock com recovery");
    assert_eq!(unlocked_rk.dek.as_bytes(), dek.as_bytes());
    assert_eq!(unlocked_rk.vault_id, vault_id);
    let rkw = unlocked_rk.session_rkw.as_ref().expect("session_rkw");
    assert!(parsed.verify_rkw(rkw));

    // Swap ct_kek <-> ct_rec deve falhar (role no AAD) em ambos senha e recovery.
    let mut swapped = parsed.clone();
    swapped.nonce_kek = parsed.nonce_rec;
    swapped.ct_kek = parsed.ct_rec;
    swapped.nonce_rec = parsed.nonce_kek;
    swapped.ct_rec = parsed.ct_kek;
    assert!(matches!(
        swapped.unlock_with_recovery(&rk),
        Err(VaultCryptoError::AuthenticationFailed)
    ));
    assert!(matches!(
        swapped.unlock_with_password(password),
        Err(VaultCryptoError::AuthenticationFailed)
    ));

    // Senha/RK errada falha.
    assert!(matches!(
        parsed.unlock_with_password(b"senha-errada"),
        Err(VaultCryptoError::AuthenticationFailed)
    ));
    let other_rk = RecoveryKey::generate().unwrap();
    assert!(matches!(
        parsed.unlock_with_recovery(&other_rk),
        Err(VaultCryptoError::AuthenticationFailed)
    ));
    assert!(!parsed.verify_rkw(&other_rk.derive_rkw()));

    // Adulteração em qualquer byte do prefixo AAD (0..42).
    for i in 0..42 {
        let mut tampered = raw;
        tampered[i] ^= 0x01;
        if let Ok(t_hdr) = VaultHeader::from_bytes(&tampered) {
            assert!(
                t_hdr.unlock_with_password(password).is_err(),
                "byte {i} não invalidou unlock_with_password"
            );
            assert!(
                t_hdr.unlock_with_recovery(&rk).is_err(),
                "byte {i} não invalidou unlock_with_recovery"
            );
        }
    }

    // rotate_password rejeita rkw errado; com rkw válido gera salt e nonces frescos.
    assert!(matches!(
        hdr.rotate_password(
            &unlocked_pw,
            b"nova-senha",
            &other_rk.derive_rkw(),
            fast_params()
        ),
        Err(VaultCryptoError::AuthenticationFailed)
    ));
    let hdr2 = hdr
        .rotate_password(&unlocked_pw, b"nova-senha", rkw, fast_params())
        .expect("rotate_password");
    assert_eq!(hdr2.header_version, 2);
    assert_ne!(hdr2.salt, hdr.salt);
    assert_ne!(hdr2.nonce_kek, hdr.nonce_kek);
    assert_ne!(hdr2.nonce_rec, hdr.nonce_rec);
    assert!(hdr2.unlock_with_password(password).is_err());
    let u2 = hdr2.unlock_with_password(b"nova-senha").unwrap();
    assert_eq!(u2.dek.as_bytes(), dek.as_bytes());
    assert_eq!(
        hdr2.unlock_with_recovery(&rk).unwrap().dek.as_bytes(),
        dek.as_bytes()
    );

    // rotate_recovery_key exige session_kek e mantém salt/params consistentes com session_kek.
    assert!(matches!(
        hdr.rotate_recovery_key(&unlocked_rk, &other_rk),
        Err(VaultCryptoError::MissingSessionKek)
    ));
    let hdr3 = hdr2
        .rotate_recovery_key(&u2, &other_rk)
        .expect("rotate_recovery_key");
    assert_eq!(hdr3.header_version, 3);
    assert_eq!(hdr3.salt, hdr2.salt);
    assert_eq!(hdr3.params, hdr2.params);
    assert_ne!(hdr3.nonce_kek, hdr2.nonce_kek);
    assert_ne!(hdr3.nonce_rec, hdr2.nonce_rec);
    assert!(hdr3.unlock_with_recovery(&rk).is_err());
    assert_eq!(
        hdr3.unlock_with_recovery(&other_rk).unwrap().dek.as_bytes(),
        dek.as_bytes()
    );
    assert_eq!(
        hdr3.unlock_with_password(b"nova-senha")
            .unwrap()
            .dek
            .as_bytes(),
        dek.as_bytes()
    );
}

#[test]
fn header_filename_hwm_and_argon2_confirmation_gate() {
    let rk = RecoveryKey::generate().unwrap();
    let (hdr, _, _) = VaultHeader::create_new(b"pw", &rk, fast_params()).unwrap();
    let raw = hdr.to_bytes();

    let fname = hdr.canonical_filename().unwrap();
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

    assert!(matches!(
        parse_header_filename_version("1_deadbeef.hdr"),
        Err(VaultCryptoError::InvalidHeaderFilename)
    ));
    assert!(matches!(
        parse_header_filename_version("00000000000000000001_DEADBEEF.hdr"),
        Err(VaultCryptoError::InvalidHeaderFilename)
    ));
    assert!(matches!(
        parse_header_filename_version("00000000000000000000_deadbeef.hdr"),
        Err(VaultCryptoError::InvalidHeaderVersion)
    ));
    assert_eq!(
        parse_header_filename_version(&format!("{:020}_deadbeef.hdr", u64::MAX)).unwrap(),
        u64::MAX
    );
    assert!(matches!(
        parse_header_filename_version("99999999999999999999_deadbeef.hdr"),
        Err(VaultCryptoError::Overflow)
    ));
    assert!(matches!(
        parse_header_filename_version("00000000000000000001_deadbeef.hdr\n"),
        Err(VaultCryptoError::InvalidHeaderFilename)
    ));
    assert!(matches!(
        parse_header_filename_version("../00000000000000000001_deadbeef.hdr"),
        Err(VaultCryptoError::InvalidHeaderFilename)
    ));

    // unlock_with_password e confirmed validam estrutura antes do Argon2id / gate.
    let mut bad_m = hdr.clone();
    bad_m.params.m_kib = u32::MAX;
    assert!(matches!(
        bad_m.unlock_with_password(b"pw"),
        Err(VaultCryptoError::InvalidArgon2Params(_))
    ));
    let mut bad_fv = hdr.clone();
    bad_fv.format_version = 2;
    assert!(matches!(
        bad_fv.unlock_with_password_confirmed(b"pw"),
        Err(VaultCryptoError::UnsupportedFormatVersion(2))
    ));

    // Gate de confirmação para m > 64 MiB ou t > 5.
    let high_m = Argon2Params {
        m_kib: 65_537,
        t: 2,
        p: 1,
    };
    assert!(high_m.requires_confirmation());
    let boundary_ok = Argon2Params {
        m_kib: 65_536,
        t: 5,
        p: 4,
    };
    assert!(!boundary_ok.requires_confirmation());
    let high_t = Argon2Params {
        m_kib: ARGON2_MIN_M_KIB,
        t: 6,
        p: 1,
    };
    assert!(high_t.requires_confirmation());
    assert!(!fast_params().requires_confirmation());
    let (hdr_hi, dek_hi, _) = VaultHeader::create_new(b"pw", &rk, high_t).unwrap();
    assert!(matches!(
        hdr_hi.unlock_with_password(b"pw"),
        Err(VaultCryptoError::Argon2ConfirmationRequired {
            m_kib: ARGON2_MIN_M_KIB,
            t: 6
        })
    ));
    assert_eq!(
        hdr_hi
            .unlock_with_password_confirmed(b"pw")
            .unwrap()
            .dek
            .as_bytes(),
        dek_hi.as_bytes()
    );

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
fn padme_exact_vectors_and_overflow() {
    assert_eq!(padme_len(0).unwrap(), 0);
    assert_eq!(padme_len(1).unwrap(), 1);
    assert!(matches!(
        padme_len(u64::MAX),
        Err(VaultCryptoError::Overflow)
    ));
    assert!(matches!(
        padded_plaintext_len(u64::MAX),
        Err(VaultCryptoError::Overflow)
    ));
    assert!(matches!(
        padded_plaintext_len(u64::MAX - 8),
        Err(VaultCryptoError::Overflow)
    ));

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
}

#[test]
fn container_roundtrip_range_and_security_checks() {
    let dek = Dek::from_bytes([0x5A; 32]);
    let object_id = [0x11; 16];

    for size in [
        0usize, 4088, 4089, 65_528, 65_535, 65_536, 65_537, 131_064, 140_000,
    ] {
        let data: Vec<u8> = (0..size)
            .map(|i| (i.wrapping_mul(31) ^ 0xA5) as u8)
            .collect();
        let (hdr, ct) = encrypt_container(&dek, ContainerKind::Blob, object_id, 0, &data)
            .expect("encrypt_container");
        assert_eq!(hdr.kind, ContainerKind::Blob);
        assert_eq!(hdr.object_id, object_id);
        assert_eq!(hdr.seq, 0);

        let expected_padded = padded_plaintext_len(size as u64).unwrap() as usize;
        let expected_chunks = expected_padded.div_ceil(DEFAULT_CHUNK_SIZE as usize);
        assert_eq!(
            ct.len(),
            CONTAINER_HEADER_LEN + expected_padded + expected_chunks * POLY1305_TAG_LEN
        );

        let (hdr2, pt) = decrypt_container(&dek, ContainerKind::Blob, &object_id, &ct)
            .expect("decrypt_container");
        assert_eq!(hdr2, hdr);
        assert_eq!(pt.as_slice(), data.as_slice());

        let (hdr3, empty) =
            read_plaintext_range(&dek, ContainerKind::Blob, &object_id, &ct, 0, 0).unwrap();
        assert_eq!(hdr3, hdr);
        assert_eq!(empty.as_slice(), &[] as &[u8]);
        if size > 0 {
            let begin = (size / 3) as u64;
            let end = ((size * 2) / 3).max(begin as usize + 1) as u64;
            let (_, slice) =
                read_plaintext_range(&dek, ContainerKind::Blob, &object_id, &ct, begin, end)
                    .unwrap();
            assert_eq!(slice.as_slice(), &data[begin as usize..end as usize]);
        }
        assert!(matches!(
            read_plaintext_range(
                &dek,
                ContainerKind::Blob,
                &object_id,
                &ct,
                size as u64,
                size as u64 + 1
            ),
            Err(VaultCryptoError::RangeOutOfBounds)
        ));
    }

    // seq != 0 rejeitado para Blob e Staging.
    assert!(matches!(
        encrypt_container(&dek, ContainerKind::Blob, object_id, 1, b"x"),
        Err(VaultCryptoError::InvalidSequence(1))
    ));
    assert!(matches!(
        encrypt_container(&dek, ContainerKind::Staging, object_id, 1, b"x"),
        Err(VaultCryptoError::InvalidSequence(1))
    ));

    // Tetos de Reading.
    let too_big_reading = vec![0u8; READING_MAX_PLAINTEXT_LEN as usize + 1];
    assert!(matches!(
        encrypt_container(&dek, ContainerKind::Reading, object_id, 1, &too_big_reading),
        Err(VaultCryptoError::ContainerTooLarge)
    ));

    // Troca de object_id e kind.
    let (_hdr, ct) =
        encrypt_container(&dek, ContainerKind::Blob, object_id, 0, b"segredo").unwrap();
    assert!(matches!(
        decrypt_container(&dek, ContainerKind::Blob, &[0x22; 16], &ct),
        Err(VaultCryptoError::ObjectIdMismatch)
    ));
    assert!(matches!(
        decrypt_container(&dek, ContainerKind::Catalog, &object_id, &ct),
        Err(VaultCryptoError::KindMismatch {
            expected: ContainerKind::Catalog,
            found: ContainerKind::Blob
        })
    ));
    assert!(matches!(
        read_plaintext_range(&dek, ContainerKind::Reading, &object_id, &ct, 0, 1),
        Err(VaultCryptoError::KindMismatch {
            expected: ContainerKind::Reading,
            found: ContainerKind::Blob
        })
    ));

    // read_plaintext_range com begin > end e object_id divergente.
    assert!(matches!(
        read_plaintext_range(&dek, ContainerKind::Blob, &object_id, &ct, 2, 1),
        Err(VaultCryptoError::RangeOutOfBounds)
    ));
    assert!(matches!(
        read_plaintext_range(&dek, ContainerKind::Blob, &[0x22; 16], &ct, 0, 1),
        Err(VaultCryptoError::ObjectIdMismatch)
    ));

    // Reordenação de chunks e chunk extra.
    let multi_data = vec![0x7Eu8; 140_000];
    let (_hm, ct_multi) =
        encrypt_container(&dek, ContainerKind::Blob, object_id, 0, &multi_data).unwrap();
    let mut reordered = ct_multi.clone();
    let c0_range = CONTAINER_HEADER_LEN..CONTAINER_HEADER_LEN + CHUNK_STRIDE;
    let c1_range = CONTAINER_HEADER_LEN + CHUNK_STRIDE..CONTAINER_HEADER_LEN + 2 * CHUNK_STRIDE;
    let c0_copy = reordered[c0_range.clone()].to_vec();
    let c1_copy = reordered[c1_range.clone()].to_vec();
    reordered[c0_range].copy_from_slice(&c1_copy);
    reordered[c1_range].copy_from_slice(&c0_copy);
    assert!(matches!(
        decrypt_container(&dek, ContainerKind::Blob, &object_id, &reordered),
        Err(VaultCryptoError::AuthenticationFailed)
    ));
    let mut with_extra_chunk = ct_multi.clone();
    with_extra_chunk.extend_from_slice(&vec![0u8; CHUNK_STRIDE]);
    assert!(matches!(
        decrypt_container(&dek, ContainerKind::Blob, &object_id, &with_extra_chunk),
        Err(VaultCryptoError::InvalidPadding)
    ));

    // Geometria inválida (< MIN_CONTAINER_LEN, chunk final vazio e resto 1..=15).
    assert!(matches!(
        decrypt_container(&dek, ContainerKind::Blob, &object_id, &ct[..4175]),
        Err(VaultCryptoError::InvalidContainerGeometry)
    ));
    let empty_final = vec![0u8; CONTAINER_HEADER_LEN + CHUNK_STRIDE + POLY1305_TAG_LEN];
    let mut empty_final_buf = ct[..CONTAINER_HEADER_LEN].to_vec();
    empty_final_buf.extend_from_slice(&empty_final[CONTAINER_HEADER_LEN..]);
    assert!(matches!(
        decrypt_container(&dek, ContainerKind::Blob, &object_id, &empty_final_buf),
        Err(VaultCryptoError::InvalidContainerGeometry)
    ));

    // Fronteiras exatas de read_plaintext_range em contêiner multi-chunk.
    let (_, r1) = read_plaintext_range(
        &dek,
        ContainerKind::Blob,
        &object_id,
        &ct_multi,
        65_528,
        65_536,
    )
    .unwrap();
    assert_eq!(r1.as_slice(), &multi_data[65_528..65_536]);
    let (_, r2) = read_plaintext_range(
        &dek,
        ContainerKind::Blob,
        &object_id,
        &ct_multi,
        65_536,
        65_544,
    )
    .unwrap();
    assert_eq!(r2.as_slice(), &multi_data[65_536..65_544]);
    let (_, r3) = read_plaintext_range(
        &dek,
        ContainerKind::Blob,
        &object_id,
        &ct_multi,
        65_520,
        65_540,
    )
    .unwrap();
    assert_eq!(r3.as_slice(), &multi_data[65_520..65_540]);
    let (_, r4) = read_plaintext_range(
        &dek,
        ContainerKind::Blob,
        &object_id,
        &ct_multi,
        multi_data.len() as u64,
        multi_data.len() as u64,
    )
    .unwrap();
    assert!(r4.is_empty());

    // Validação direta de ContainerHeader::from_bytes (curto, flags, dek_id, chunk_size, kind, format_version, seq).
    assert!(matches!(
        ContainerHeader::from_bytes(&ct[..63]),
        Err(VaultCryptoError::InvalidHeaderLength(63))
    ));
    let mut bad_h = [0u8; CONTAINER_HEADER_LEN];
    bad_h.copy_from_slice(&ct[..CONTAINER_HEADER_LEN]);
    bad_h[0] = b'X';
    assert!(matches!(
        ContainerHeader::from_bytes(&bad_h),
        Err(VaultCryptoError::InvalidMagic)
    ));
    bad_h.copy_from_slice(&ct[..CONTAINER_HEADER_LEN]);
    bad_h[4] = 2;
    assert!(matches!(
        ContainerHeader::from_bytes(&bad_h),
        Err(VaultCryptoError::UnsupportedFormatVersion(2))
    ));
    bad_h.copy_from_slice(&ct[..CONTAINER_HEADER_LEN]);
    bad_h[6] = 5;
    assert!(matches!(
        ContainerHeader::from_bytes(&bad_h),
        Err(VaultCryptoError::InvalidContainerKind(5))
    ));
    bad_h.copy_from_slice(&ct[..CONTAINER_HEADER_LEN]);
    bad_h[7] = 1;
    assert!(matches!(
        ContainerHeader::from_bytes(&bad_h),
        Err(VaultCryptoError::InvalidHeaderFlags(1))
    ));
    bad_h.copy_from_slice(&ct[..CONTAINER_HEADER_LEN]);
    bad_h[8] = 2;
    assert!(matches!(
        ContainerHeader::from_bytes(&bad_h),
        Err(VaultCryptoError::UnsupportedDekId(2))
    ));
    bad_h.copy_from_slice(&ct[..CONTAINER_HEADER_LEN]);
    bad_h[12] = 1;
    assert!(matches!(
        ContainerHeader::from_bytes(&bad_h),
        Err(VaultCryptoError::InvalidChunkSize(_))
    ));
    bad_h.copy_from_slice(&ct[..CONTAINER_HEADER_LEN]);
    bad_h[56] = 1;
    assert!(matches!(
        ContainerHeader::from_bytes(&bad_h),
        Err(VaultCryptoError::InvalidSequence(1))
    ));

    // Padding não-zero (1 chunk e multi-chunk) rejeitado tanto em decrypt_container quanto read_plaintext_range.
    let bad_pad_1 = forge_container(&dek, ContainerKind::Blob, object_id, 0, 10, 4096, Some(100));
    assert!(matches!(
        decrypt_container(&dek, ContainerKind::Blob, &object_id, &bad_pad_1),
        Err(VaultCryptoError::InvalidPadding)
    ));
    assert!(matches!(
        read_plaintext_range(&dek, ContainerKind::Blob, &object_id, &bad_pad_1, 0, 5),
        Err(VaultCryptoError::InvalidPadding)
    ));

    let bad_pad_2 = forge_container(
        &dek,
        ContainerKind::Blob,
        object_id,
        0,
        65_529,
        67_584,
        Some(66_000),
    );
    assert!(matches!(
        decrypt_container(&dek, ContainerKind::Blob, &object_id, &bad_pad_2),
        Err(VaultCryptoError::InvalidPadding)
    ));
    assert!(matches!(
        read_plaintext_range(
            &dek,
            ContainerKind::Blob,
            &object_id,
            &bad_pad_2,
            65_520,
            65_529
        ),
        Err(VaultCryptoError::InvalidPadding)
    ));

    // content_len forjado (> logical_len, u64::MAX, incompatível com Padmé).
    for (forged_len, log_len, expected) in [
        (5000u64, 4096usize, VaultCryptoError::InvalidPadding),
        (u64::MAX, 4096usize, VaultCryptoError::Overflow),
        (10u64, 4352usize, VaultCryptoError::InvalidPadding),
    ] {
        let ct_forged = forge_container(
            &dek,
            ContainerKind::Blob,
            object_id,
            0,
            forged_len,
            log_len,
            None,
        );
        let err = decrypt_container(&dek, ContainerKind::Blob, &object_id, &ct_forged).unwrap_err();
        assert_eq!(err, expected, "forged_len={forged_len}");
    }

    // Staging usa domínio de chave distinto de Blob.
    let (_h_stg, ct_stg) =
        encrypt_container(&dek, ContainerKind::Staging, object_id, 0, b"staging").unwrap();
    let mut forged = ct_stg.clone();
    forged[0..4].copy_from_slice(ContainerKind::Blob.magic());
    forged[6] = ContainerKind::Blob as u8;
    assert!(matches!(
        decrypt_container(&dek, ContainerKind::Blob, &object_id, &forged),
        Err(VaultCryptoError::AuthenticationFailed)
    ));

    // Roundtrips felizes de Catalog, Reading e Staging.
    for (kind, seq) in [
        (ContainerKind::Catalog, 1u64),
        (ContainerKind::Reading, 42u64),
        (ContainerKind::Staging, 0u64),
    ] {
        let (_kh, kct) = encrypt_container(&dek, kind, object_id, seq, b"payload").unwrap();
        let (kh2, kpt) = decrypt_container(&dek, kind, &object_id, &kct).unwrap();
        assert_eq!(kh2.kind, kind);
        assert_eq!(kh2.seq, seq);
        assert_eq!(kpt.as_slice(), b"payload");
    }

    // Adulteração em qualquer byte do cabeçalho de 64 B falha parse ou autenticação.
    for i in 0..CONTAINER_HEADER_LEN {
        let mut tampered = ct.clone();
        tampered[i] ^= 0x01;
        let ok = decrypt_container(&dek, ContainerKind::Blob, &object_id, &tampered).is_ok();
        assert!(!ok, "byte {i} do ContainerHeader não foi rejeitado");
    }

    // Truncamento.
    let mut truncated = ct.clone();
    truncated.pop();
    assert!(decrypt_container(&dek, ContainerKind::Blob, &object_id, &truncated).is_err());
}
