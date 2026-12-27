use sync_engine::{
    CatalogEntry, CatalogHlc, CatalogV1, DeletedMarker, MockSyncProvider, ReadingItem, ReadingV1,
    SyncEngineError, SyncProvider, compute_orphan_blobs, decode_catalog, decode_reading,
    encode_catalog, encode_reading, live_blob_uuids, merge_catalogs, merge_readings,
};
use vault_crypto::{Dek, DeviceObjectKind, derive_device_object_name, derive_name_key};

fn hlc(wall_ms: u64, counter: u32, node: u8) -> CatalogHlc {
    CatalogHlc::new(wall_ms, counter, [node; 16])
}

fn entry(
    id: u8,
    path: &str,
    path_t: u64,
    blob: u8,
    content_t: u64,
    history: Vec<u8>,
    deleted: Option<DeletedMarker>,
) -> CatalogEntry {
    CatalogEntry {
        entry_uuid: [id; 16],
        logical_path: path.to_string(),
        path_hlc: hlc(path_t, 0, id),
        head_blob_uuid: [blob; 16],
        head_blob_drive_id: None,
        content_hlc: hlc(content_t, 0, id),
        history: history.into_iter().map(|b| [b; 16]).collect(),
        deleted,
    }
}

#[test]
fn catalog_and_reading_codec_roundtrip_and_validations() {
    let dek = Dek::from_bytes([0x44; 32]);
    let name_key = derive_name_key(&dek);
    let dev = [0x01; 16];
    let other_dev = [0x02; 16];

    let cat = CatalogV1 {
        vault_device_id: dev,
        device_label: "Desktop".to_string(),
        entries: vec![entry(
            10,
            "livros/dom-casmurro.epub",
            100,
            1,
            100,
            vec![],
            None,
        )],
    };
    let cat_id = derive_device_object_name(&name_key, &dev, DeviceObjectKind::Catalog);
    let (hdr, ct) = encode_catalog(&dek, &name_key, 1, &cat).unwrap();
    assert_eq!(hdr.seq, 1);
    let (_, dec) = decode_catalog(&dek, &name_key, &cat_id, &ct).unwrap();
    assert_eq!(dec, cat);
    assert!(format!("{dec:?}").contains("<redacted>"));
    assert!(!format!("{dec:?}").contains("dom-casmurro.epub"));

    // Variante interna desconhecida (V2 -> discriminante 1) retorna UnsupportedCatalogVersion.
    let v2_ct = vault_crypto::encrypt_container(
        &dek,
        vault_crypto::ContainerKind::Catalog,
        cat_id,
        1,
        &[1u8, 0],
    )
    .unwrap()
    .1;
    assert!(matches!(
        decode_catalog(&dek, &name_key, &cat_id, &v2_ct),
        Err(SyncEngineError::UnsupportedCatalogVersion(1))
    ));

    // DeviceObjectIdMismatch real (contêiner válido com object_id == cat_id, mas vault_device_id interno diferente).
    let mut forged = cat.clone();
    forged.vault_device_id = other_dev;
    let forged_payload = postcard::to_allocvec(&sync_engine::CatalogEnvelope::V1(forged)).unwrap();
    let forged_ct = vault_crypto::encrypt_container(
        &dek,
        vault_crypto::ContainerKind::Catalog,
        cat_id,
        2,
        &forged_payload,
    )
    .unwrap()
    .1;
    assert!(matches!(
        decode_catalog(&dek, &name_key, &cat_id, &forged_ct),
        Err(SyncEngineError::DeviceObjectIdMismatch)
    ));

    // Validações extras: tombstone desalinhado, entry_uuid duplicado, duplicata em history.
    let mut bad_tomb = cat.clone();
    bad_tomb.entries[0].deleted = Some(DeletedMarker {
        deleted_after_blob: [99; 16],
        hlc: hlc(200, 0, 1),
    });
    assert!(matches!(
        encode_catalog(&dek, &name_key, 2, &bad_tomb),
        Err(SyncEngineError::InvalidTombstoneHead)
    ));
    let mut dup_entry = cat.clone();
    let clone_e = dup_entry.entries[0].clone();
    dup_entry.entries.push(clone_e);
    assert!(matches!(
        encode_catalog(&dek, &name_key, 2, &dup_entry),
        Err(SyncEngineError::DuplicateEntry(_))
    ));
    let mut dup_hist = cat.clone();
    dup_hist.entries[0].history = vec![[1; 16]]; // igual ao head
    assert!(matches!(
        encode_catalog(&dek, &name_key, 2, &dup_hist),
        Err(SyncEngineError::DuplicateHistoryBlob)
    ));

    // object_id de outro dispositivo falha na validação cruzada.
    let other_cat_id = derive_device_object_name(&name_key, &other_dev, DeviceObjectKind::Catalog);
    assert!(decode_catalog(&dek, &name_key, &other_cat_id, &ct).is_err());

    // history > 64 e path inválido rejeitados.
    let mut bad_hist = cat.clone();
    bad_hist.entries[0].history = vec![[9; 16]; 65];
    assert!(matches!(
        encode_catalog(&dek, &name_key, 2, &bad_hist),
        Err(SyncEngineError::HistoryTooLong(65))
    ));
    let mut bad_path = cat.clone();
    bad_path.entries[0].logical_path = "../fora.md".to_string();
    assert!(matches!(
        encode_catalog(&dek, &name_key, 2, &bad_path),
        Err(SyncEngineError::InvalidPath(_))
    ));

    // Reading roundtrip e percent > 100.
    let reading = ReadingV1 {
        vault_device_id: dev,
        items: vec![ReadingItem {
            entry_uuid: [10; 16],
            position_ref: "epubcfi(/6/4!/4/2)".to_string(),
            percent: 42,
            updated_hlc: hlc(200, 1, 1),
        }],
    };
    let read_id = derive_device_object_name(&name_key, &dev, DeviceObjectKind::Reading);
    let (_, rct) = encode_reading(&dek, &name_key, 3, &reading).unwrap();
    let (_, rdec) = decode_reading(&dek, &name_key, &read_id, &rct).unwrap();
    assert_eq!(rdec, reading);

    let mut bad_pct = reading.clone();
    bad_pct.items[0].percent = 101;
    assert!(matches!(
        encode_reading(&dek, &name_key, 4, &bad_pct),
        Err(SyncEngineError::InvalidPercent(101))
    ));
}

#[test]
fn merge_edit_vs_delete_rules() {
    // Tombstone após X=2 vence versão viva em ancestral 1.
    let a = CatalogV1 {
        vault_device_id: [1; 16],
        device_label: "A".to_string(),
        entries: vec![entry(
            1,
            "doc.pdf",
            100,
            2,
            200,
            vec![1],
            Some(DeletedMarker {
                deleted_after_blob: [2; 16],
                hlc: hlc(300, 0, 1),
            }),
        )],
    };
    let b = CatalogV1 {
        vault_device_id: [2; 16],
        device_label: "B".to_string(),
        entries: vec![entry(1, "doc.pdf", 100, 1, 100, vec![], None)],
    };
    let merged = merge_catalogs(&[a, b]);
    assert_eq!(merged.len(), 1);
    assert!(merged[0].deleted.is_some());

    // Edição concorrente 3 vence tombstone após 2 (item ressuscitado).
    let a2 = CatalogV1 {
        vault_device_id: [1; 16],
        device_label: "A".to_string(),
        entries: vec![entry(
            1,
            "doc.pdf",
            100,
            2,
            200,
            vec![1],
            Some(DeletedMarker {
                deleted_after_blob: [2; 16],
                hlc: hlc(300, 0, 1),
            }),
        )],
    };
    let b2 = CatalogV1 {
        vault_device_id: [2; 16],
        device_label: "B".to_string(),
        entries: vec![entry(1, "doc.pdf", 100, 3, 250, vec![1], None)],
    };
    let merged2 = merge_catalogs(&[a2, b2]);
    assert_eq!(merged2.len(), 1);
    assert!(merged2[0].deleted.is_none());
    assert_eq!(merged2[0].head_blob_uuid, [3; 16]);
}

#[test]
fn merge_edit_vs_edit_rename_create_vs_create_and_commutativity() {
    let cat_a = CatalogV1 {
        vault_device_id: [1; 16],
        device_label: "A".to_string(),
        entries: vec![
            entry(1, "nota.md", 100, 2, 200, vec![1], None),
            entry(2, "mesmo.txt", 100, 20, 100, vec![], None),
        ],
    };
    let cat_b = CatalogV1 {
        vault_device_id: [2; 16],
        device_label: "B".to_string(),
        entries: vec![
            entry(1, "nota-renomeada.md", 150, 3, 250, vec![1], None),
            entry(3, "mesmo.txt", 120, 30, 120, vec![], None),
        ],
    };
    let cat_c = CatalogV1 {
        vault_device_id: [3; 16],
        device_label: "C".to_string(),
        entries: vec![entry(1, "nota.md", 90, 4, 180, vec![1], None)],
    };

    let perms = [
        [&cat_a, &cat_b, &cat_c],
        [&cat_a, &cat_c, &cat_b],
        [&cat_b, &cat_a, &cat_c],
        [&cat_b, &cat_c, &cat_a],
        [&cat_c, &cat_a, &cat_b],
        [&cat_c, &cat_b, &cat_a],
    ];
    let baseline = merge_catalogs(&[cat_a.clone(), cat_b.clone(), cat_c.clone()]);
    for perm in perms {
        let m = merge_catalogs(&[perm[0].clone(), perm[1].clone(), perm[2].clone()]);
        assert_eq!(m, baseline, "merge não convergiu em permutação");
    }

    // Entrada 1 tem vencedor 3 (content_hlc=250) + rename "nota-renomeada.md" + 2 conflitos (2 e 4).
    let main_entry = baseline.iter().find(|e| e.entry_uuid == [1; 16]).unwrap();
    assert_eq!(main_entry.head_blob_uuid, [3; 16]);
    assert_eq!(main_entry.logical_path, "nota-renomeada.md");
    // CRÍTICO: history do vencedor NÃO pode conter os heads concorrentes perdedores (2 e 4)!
    assert_eq!(main_entry.history, vec![[1; 16]]);
    assert!(
        baseline
            .iter()
            .any(|e| e.head_blob_uuid == [2; 16] && e.logical_path.contains("conflito-02020202"))
    );
    assert!(
        baseline
            .iter()
            .any(|e| e.head_blob_uuid == [4; 16] && e.logical_path.contains("conflito-04040404"))
    );

    // Associatividade: merge(merge(A, B), C) == merge(A, merge(B, C))!
    let ab = CatalogV1 {
        vault_device_id: [1; 16],
        device_label: "AB".to_string(),
        entries: merge_catalogs(&[cat_a.clone(), cat_b.clone()]),
    };
    let bc = CatalogV1 {
        vault_device_id: [2; 16],
        device_label: "BC".to_string(),
        entries: merge_catalogs(&[cat_b.clone(), cat_c.clone()]),
    };
    assert_eq!(
        merge_catalogs(&[ab, cat_c.clone()]),
        merge_catalogs(&[cat_a.clone(), bc])
    );

    // Ciclo no grafo não causa panic nem deleção vacua!
    let cyc_a = CatalogV1 {
        vault_device_id: [1; 16],
        device_label: "A".to_string(),
        entries: vec![entry(1, "c.md", 100, 1, 100, vec![2], None)],
    };
    let cyc_b = CatalogV1 {
        vault_device_id: [2; 16],
        device_label: "B".to_string(),
        entries: vec![entry(1, "c.md", 100, 2, 200, vec![1], None)],
    };
    let cyc_t = CatalogV1 {
        vault_device_id: [3; 16],
        device_label: "T".to_string(),
        entries: vec![entry(
            1,
            "c.md",
            100,
            99,
            300,
            vec![],
            Some(DeletedMarker {
                deleted_after_blob: [99; 16],
                hlc: hlc(400, 0, 3),
            }),
        )],
    };
    let cyc_merged = merge_catalogs(&[cyc_a, cyc_b, cyc_t]);
    assert!(
        cyc_merged
            .iter()
            .any(|e| e.deleted.is_none() && e.head_blob_uuid == [2; 16])
    );

    // Múltiplos tombstones sob clock skew: tombstone descendente (2, hlc=200) vence ancestral (1, hlc=500).
    let skew_old = CatalogV1 {
        vault_device_id: [1; 16],
        device_label: "A".to_string(),
        entries: vec![entry(
            1,
            "d.md",
            100,
            1,
            100,
            vec![],
            Some(DeletedMarker {
                deleted_after_blob: [1; 16],
                hlc: hlc(500, 0, 1),
            }),
        )],
    };
    let skew_new = CatalogV1 {
        vault_device_id: [2; 16],
        device_label: "B".to_string(),
        entries: vec![entry(
            1,
            "d.md",
            100,
            2,
            200,
            vec![1],
            Some(DeletedMarker {
                deleted_after_blob: [2; 16],
                hlc: hlc(200, 0, 2),
            }),
        )],
    };
    let skew_live = CatalogV1 {
        vault_device_id: [3; 16],
        device_label: "C".to_string(),
        entries: vec![entry(1, "d.md", 100, 2, 200, vec![1], None)],
    };
    let skew_merged = merge_catalogs(&[skew_old, skew_new, skew_live]);
    assert_eq!(skew_merged.len(), 1);
    assert_eq!(
        skew_merged[0].deleted.as_ref().unwrap().deleted_after_blob,
        [2; 16]
    );

    // Create-vs-Create: entry 2 (path_hlc=100) vence "mesmo.txt"; entry 3 recebe sufixo.
    let e2 = baseline.iter().find(|e| e.entry_uuid == [2; 16]).unwrap();
    let e3 = baseline.iter().find(|e| e.entry_uuid == [3; 16]).unwrap();
    assert_eq!(e2.logical_path, "mesmo.txt");
    assert!(e3.logical_path.contains("conflito-03030303"));
}

#[test]
fn reading_lww_gc_boundary_and_mock_provider() {
    let r1 = ReadingV1 {
        vault_device_id: [1; 16],
        items: vec![ReadingItem {
            entry_uuid: [7; 16],
            position_ref: "p10".to_string(),
            percent: 10,
            updated_hlc: hlc(100, 0, 1),
        }],
    };
    let r2 = ReadingV1 {
        vault_device_id: [2; 16],
        items: vec![ReadingItem {
            entry_uuid: [7; 16],
            position_ref: "p50".to_string(),
            percent: 50,
            updated_hlc: hlc(200, 0, 2),
        }],
    };
    let merged_r = merge_readings(&[r1, r2]);
    assert_eq!(merged_r.len(), 1);
    assert_eq!(merged_r[0].percent, 50);

    // GC: mantém head + 5 versões mais recentes do history; 6ª é órfã!
    let e = entry(1, "livro.pdf", 100, 10, 100, vec![9, 8, 7, 6, 5, 4], None);
    let live = live_blob_uuids(&[e]);
    for keep in [10u8, 9, 8, 7, 6, 5] {
        assert!(live.contains(&[keep; 16]));
    }
    assert!(!live.contains(&[4; 16]));
    let orphans = compute_orphan_blobs(&[[10; 16], [5; 16], [4; 16], [99; 16]], &live);
    assert_eq!(orphans, vec![[4; 16], [99; 16]]);

    // MockSyncProvider smoke test.
    let mut mock = MockSyncProvider::new(1_000);
    let m = mock.upload_bytes("blobs", None, "a.enc", b"abc").unwrap();
    assert_eq!(mock.list_children("blobs").unwrap().len(), 1);
    assert_eq!(mock.download_bytes(&m.id).unwrap(), b"abc");
    mock.upload_bytes("blobs", Some(&m.id), "a.enc", b"defg")
        .unwrap();
    assert_eq!(mock.download_bytes(&m.id).unwrap(), b"defg");
    mock.advance_clock_ms(500);
    assert_eq!(mock.server_time_ms().unwrap(), 1_500);
    mock.trash_file(&m.id).unwrap();
    assert!(mock.list_children("blobs").unwrap().is_empty());
    assert_eq!(mock.is_trashed(&m.id), Some(true));
    assert!(mock.download_bytes(&m.id).is_err());
    assert!(
        mock.upload_bytes("blobs", Some(&m.id), "a.enc", b"x")
            .is_err()
    );
}
