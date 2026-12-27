use std::io::{Cursor, Read, Seek, SeekFrom};

use vault_crypto::{
    ContainerKind, ContainerReader, Dek, DeviceKindHwm, STATE_MAGIC, STATE_MAX_BYTES, StagingEntry,
    VaultCryptoError, VaultStateEnvelope, VaultStateV1, chunk_physical_offset, decrypt_state,
    derive_state_key, encrypt_container, encrypt_state, load_state, save_state_atomic,
};

struct TempDir(std::path::PathBuf);
impl TempDir {
    fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sample_state() -> VaultStateV1 {
    VaultStateV1 {
        vault_id: [0x11; 16],
        vault_folder_id: Some("folder-1".to_string()),
        vault_device_id: [0x22; 16],
        device_label: "Linux Desktop".to_string(),
        rkw: [0x33; 32],
        last_vault_sync_ms: Some(1_700_000_000_000),
        next_seq_catalog: 2,
        next_seq_reading: 1,
        catalog_drive_id: Some("cat-1".to_string()),
        reading_drive_id: None,
        hwms: vec![DeviceKindHwm {
            vault_device_id: [0x22; 16],
            kind: 2,
            seq: 1,
            digest: [0xAA; 32],
        }],
        header_hwm_version: 2,
        staging_map: vec![StagingEntry {
            staging_id: [0x44; 16],
            entry_uuid: [0x55; 16],
            base_blob_uuid: None,
            logical_path: "notas/segredo.md".to_string(),
        }],
        upload_queue: Vec::new(),
        orphan_since: Vec::new(),
        import_progress: None,
    }
}

#[test]
fn state_roundtrip_tamper_hwm_and_atomic_io() {
    let dek = Dek::from_bytes([0x09; 32]);
    let state_key = derive_state_key(&dek);
    let mut state = sample_state();
    assert!(format!("{state:?}").contains("<redacted>"));
    assert!(!format!("{:?}", state.staging_map[0]).contains("segredo.md"));

    // reserve_next_seq pula qualquer seq <= HWM existente para (vault_device_id, kind).
    state.next_seq_catalog = 1; // mesmo com next_seq atrasado, não reutiliza 1!
    assert_eq!(state.reserve_next_seq(ContainerKind::Catalog).unwrap(), 2);
    assert_eq!(state.next_seq_catalog, 3);
    assert_eq!(state.reserve_next_seq(ContainerKind::Reading).unwrap(), 1);
    assert_eq!(state.next_seq_reading, 2);
    assert!(matches!(
        state.reserve_next_seq(ContainerKind::Blob),
        Err(VaultCryptoError::InvalidContainerKind(1))
    ));

    // header_hwm_version monotônico.
    assert!(matches!(
        state.check_and_update_header_hwm(1),
        Err(VaultCryptoError::HeaderVersionDowngrade { found: 1, hwm: 2 })
    ));
    state.check_and_update_header_hwm(3).unwrap();
    assert_eq!(state.header_hwm_version, 3);

    // HWM: idempotente para (seq, digest) igual, rejeita rollback e equívoco.
    state
        .check_and_update_hwm([0x22; 16], ContainerKind::Catalog, 1, [0xAA; 32])
        .unwrap();
    assert!(matches!(
        state.check_and_update_hwm([0x22; 16], ContainerKind::Catalog, 0, [0xBB; 32]),
        Err(VaultCryptoError::SequenceRollback { found: 0, hwm: 1 })
    ));
    assert!(matches!(
        state.check_and_update_hwm([0x22; 16], ContainerKind::Catalog, 1, [0xCC; 32]),
        Err(VaultCryptoError::SequenceEquivocation { seq: 1 })
    ));
    state
        .check_and_update_hwm([0x22; 16], ContainerKind::Catalog, 2, [0xDD; 32])
        .unwrap();
    state
        .check_and_update_hwm([0x22; 16], ContainerKind::Reading, 0, [0xEE; 32])
        .unwrap();

    // Duplicata em hwms e kind inválido rejeitados por validate_invariants.
    let mut bad_state = sample_state();
    bad_state.hwms.push(bad_state.hwms[0].clone());
    assert!(matches!(
        bad_state.validate_invariants(),
        Err(VaultCryptoError::InvalidStateFormat)
    ));
    let mut bad_kind = sample_state();
    bad_kind.hwms[0].kind = 9;
    assert!(matches!(
        bad_kind.validate_invariants(),
        Err(VaultCryptoError::InvalidContainerKind(9))
    ));

    let env = VaultStateEnvelope::V1(state);
    let enc = encrypt_state(&state_key, &env).unwrap();
    assert_eq!(&enc[0..4], STATE_MAGIC);
    let VaultStateEnvelope::V1(dec) = decrypt_state(&state_key, &enc).unwrap();
    assert_eq!(dec.device_label, "Linux Desktop");
    assert_eq!(dec.header_hwm_version, 3);
    assert_eq!(dec.rkw, [0x33; 32]);

    // Chave errada, truncado, magic, format_version, tamanho > 16 MiB.
    let other_key = derive_state_key(&Dek::from_bytes([0x08; 32]));
    assert!(matches!(
        decrypt_state(&other_key, &enc),
        Err(VaultCryptoError::AuthenticationFailed)
    ));
    assert!(matches!(
        decrypt_state(&state_key, &enc[..20]),
        Err(VaultCryptoError::InvalidHeaderLength(20))
    ));
    assert!(matches!(
        decrypt_state(&state_key, &enc[..40]),
        Err(VaultCryptoError::InvalidContainerGeometry)
    ));
    let mut bad_ver = enc.to_vec();
    bad_ver[4] = 2;
    assert!(matches!(
        decrypt_state(&state_key, &bad_ver),
        Err(VaultCryptoError::UnsupportedFormatVersion(2))
    ));
    let mut bad_magic = enc.to_vec();
    bad_magic[0] = b'X';
    assert!(matches!(
        decrypt_state(&state_key, &bad_magic),
        Err(VaultCryptoError::InvalidMagic)
    ));
    let mut tampered = enc.to_vec();
    *tampered.last_mut().unwrap() ^= 0x01;
    assert!(matches!(
        decrypt_state(&state_key, &tampered),
        Err(VaultCryptoError::AuthenticationFailed)
    ));
    let huge = vec![0u8; STATE_MAX_BYTES + 1];
    assert!(matches!(
        decrypt_state(&state_key, &huge),
        Err(VaultCryptoError::StateTooLarge)
    ));

    // Escrita atômica + leitura + permissão 0600 em Unix (com TempDir RAII).
    let dir = TempDir::new("cerne-state-test");
    let path = dir.0.join("vault_state.enc");
    save_state_atomic(&path, &state_key, &env).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let VaultStateEnvelope::V1(loaded) = load_state(&path, &state_key).unwrap();
    assert_eq!(loaded.header_hwm_version, 3);
}

#[test]
fn streaming_container_reader_read_and_seek() {
    assert_eq!(chunk_physical_offset(0).unwrap(), 64);
    assert_eq!(chunk_physical_offset(1).unwrap(), 64 + 65_552);
    assert!(matches!(
        chunk_physical_offset(u64::MAX),
        Err(VaultCryptoError::Overflow)
    ));

    let dek = Dek::from_bytes([0x5A; 32]);
    let object_id = [0x12; 16];

    // Arquivo de 0 bytes.
    let (_h0, ct0) = encrypt_container(&dek, ContainerKind::Blob, object_id, 0, &[]).unwrap();
    let mut r0 =
        ContainerReader::open(Cursor::new(&ct0), &dek, ContainerKind::Blob, &object_id).unwrap();
    assert_eq!(r0.content_len(), 0);
    let mut buf0 = [0u8; 8];
    assert_eq!(r0.read(&mut buf0).unwrap(), 0);

    // Multi-chunk.
    let data: Vec<u8> = (0..150_000usize)
        .map(|i| (i.wrapping_mul(17) ^ 0x3C) as u8)
        .collect();
    let (hdr, ct) = encrypt_container(&dek, ContainerKind::Blob, object_id, 0, &data).unwrap();

    let mut reader =
        ContainerReader::open(Cursor::new(&ct), &dek, ContainerKind::Blob, &object_id).unwrap();
    assert_eq!(reader.header(), &hdr);
    assert_eq!(reader.content_len(), data.len() as u64);

    let mut full = Vec::new();
    let mut scratch = [0u8; 4099];
    loop {
        let n = reader.read(&mut scratch).unwrap();
        if n == 0 {
            break;
        }
        full.extend_from_slice(&scratch[..n]);
    }
    assert_eq!(full, data);

    assert_eq!(
        reader.seek(SeekFrom::End(-10)).unwrap(),
        (data.len() - 10) as u64
    );
    let mut tail = [0u8; 10];
    reader.read_exact(&mut tail).unwrap();
    assert_eq!(&tail, &data[data.len() - 10..]);

    assert_eq!(reader.seek(SeekFrom::Start(65_520)).unwrap(), 65_520);
    let mut cross = [0u8; 32];
    reader.read_exact(&mut cross).unwrap();
    assert_eq!(&cross, &data[65_520..65_552]);

    assert!(reader.seek(SeekFrom::Current(-70_000)).is_err());
    assert_eq!(reader.seek(SeekFrom::Start(u64::MAX)).unwrap(), u64::MAX);
    assert_eq!(reader.read(&mut tail).unwrap(), 0);
    assert!(reader.seek(SeekFrom::Current(i64::MAX)).is_err());

    // Kind/object_id/DEK errados e cabeçalho curto.
    assert!(matches!(
        ContainerReader::open(Cursor::new(&ct), &dek, ContainerKind::Catalog, &object_id),
        Err(VaultCryptoError::KindMismatch { .. })
    ));
    assert!(matches!(
        ContainerReader::open(Cursor::new(&ct), &dek, ContainerKind::Blob, &[0x99; 16]),
        Err(VaultCryptoError::ObjectIdMismatch)
    ));
    assert!(matches!(
        ContainerReader::open(
            Cursor::new(&ct),
            &Dek::from_bytes([0x99; 32]),
            ContainerKind::Blob,
            &object_id
        ),
        Err(VaultCryptoError::AuthenticationFailed)
    ));
    assert!(matches!(
        ContainerReader::open(
            Cursor::new(&ct[..32]),
            &dek,
            ContainerKind::Blob,
            &object_id
        ),
        Err(VaultCryptoError::InvalidHeaderLength(32))
    ));
}
