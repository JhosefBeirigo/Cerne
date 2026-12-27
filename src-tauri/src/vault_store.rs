//! Armazenamento local cifrado do Cofre E2EE (`vault_local/`).
//!
//! Invariantes de segurança:
//! - Nenhum metadado ou conteúdo do Cofre é gravado em `library.db`.
//! - Todo arquivo no disco é cifrado em formato `CVLT` (`STREAM` XChaCha20-Poly1305 + Padmé)
//!   e nomeado exclusivamente por UUID hexadecimal (nunca nome original em texto claro).
//! - O catálogo local do dispositivo é cifrado em `CVCT` (`sync-engine::encode_catalog`) com
//!   reserva write-ahead de `next_seq_catalog` em `vault_state.enc`.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use core_domain::{normalize_logical_path_nfc, validate_logical_path};
use rand::RngCore;
use sync_engine::{
    CatalogEntry, CatalogHlc, CatalogV1, DeletedMarker, decode_catalog, encode_catalog,
};
use vault_crypto::{
    ContainerKind, Dek, DeviceObjectKind, NameKey, StateKey, VaultStateEnvelope, VaultStateV1,
    decrypt_container, derive_device_object_name, encrypt_container, save_state_atomic,
};
use zeroize::Zeroizing;

use crate::{
    MAX_IMPORT_BYTES, ensure_private_dir, now_ms, open_readonly_safe, state_file_path,
    write_private_file_atomic,
};

pub fn hex16(bytes: &[u8; 16]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn parse_hex16(s: &str) -> Result<[u8; 16], String> {
    if s.len() != 32 {
        return Err("identificador do Cofre inválido".to_string());
    }
    let mut out = [0u8; 16];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)
            .map_err(|_| "identificador do Cofre inválido".to_string())?;
    }
    Ok(out)
}

fn vault_local_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("vault_local")
}

fn vault_blobs_dir(data_dir: &Path) -> PathBuf {
    vault_local_dir(data_dir).join("blobs")
}

fn catalog_file_path(data_dir: &Path, name_key: &NameKey, device_id: &[u8; 16]) -> PathBuf {
    let name = derive_device_object_name(name_key, device_id, DeviceObjectKind::Catalog);
    vault_local_dir(data_dir).join(format!("{}.cvct", hex16(&name)))
}

fn blob_file_path(data_dir: &Path, blob_uuid: &[u8; 16]) -> PathBuf {
    vault_blobs_dir(data_dir).join(format!("{}.cvlt", hex16(blob_uuid)))
}

fn random_uuid16() -> Result<[u8; 16], String> {
    let mut id = [0u8; 16];
    rand::rngs::OsRng
        .try_fill_bytes(&mut id)
        .map_err(|_| "falha ao obter entropia".to_string())?;
    // RFC 4122 UUIDv4 version/variant bits.
    id[6] = (id[6] & 0x0f) | 0x40;
    id[8] = (id[8] & 0x3f) | 0x80;
    Ok(id)
}

/// Carrega e decifra o catálogo local `CVCT` do dispositivo (ou retorna catálogo vazio se ainda não existir).
pub fn load_local_catalog(
    data_dir: &Path,
    dek: &Dek,
    name_key: &NameKey,
    vstate: &VaultStateV1,
) -> Result<CatalogV1, String> {
    let path = catalog_file_path(data_dir, name_key, &vstate.vault_device_id);
    let file = match open_readonly_safe(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(CatalogV1 {
                vault_device_id: vstate.vault_device_id,
                device_label: vstate.device_label.clone(),
                entries: Vec::new(),
            });
        }
        Err(_) => return Err("falha ao abrir catálogo cifrado do Cofre".to_string()),
    };
    let meta = file
        .metadata()
        .map_err(|_| "falha ao ler metadados do catálogo".to_string())?;
    if !meta.is_file() {
        return Err("catálogo do Cofre inválido".to_string());
    }
    let mut raw = Vec::new();
    const CATALOG_MAX_READ: u64 = 32 * 1024 * 1024 + 16 * 1024 + 1;
    file.take(CATALOG_MAX_READ)
        .read_to_end(&mut raw)
        .map_err(|_| "falha ao ler catálogo cifrado".to_string())?;
    let expected_obj_id =
        derive_device_object_name(name_key, &vstate.vault_device_id, DeviceObjectKind::Catalog);
    let (_hdr, catalog) = decode_catalog(dek, name_key, &expected_obj_id, &raw)
        .map_err(|_| "falha ao decifrar/validar catálogo do Cofre".to_string())?;
    Ok(catalog)
}

/// Persiste o catálogo cifrado `CVCT` com reserva write-ahead de `next_seq_catalog` em `vault_state.enc`.
pub fn save_local_catalog(
    data_dir: &Path,
    dek: &Dek,
    name_key: &NameKey,
    state_key: &StateKey,
    vstate: &mut VaultStateV1,
    catalog: &CatalogV1,
) -> Result<(), String> {
    ensure_private_dir(&vault_local_dir(data_dir))?;
    let seq = vstate
        .reserve_next_seq(ContainerKind::Catalog)
        .map_err(|_| "falha ao reservar sequência do catálogo".to_string())?;
    // Write-ahead: persiste o estado com o `next_seq` avançado ANTES de gravar o container.
    let st_path = state_file_path(data_dir);
    let snapshot = VaultStateV1 {
        vault_id: vstate.vault_id,
        vault_folder_id: vstate.vault_folder_id.clone(),
        vault_device_id: vstate.vault_device_id,
        device_label: vstate.device_label.clone(),
        rkw: vstate.rkw,
        last_vault_sync_ms: vstate.last_vault_sync_ms,
        next_seq_catalog: vstate.next_seq_catalog,
        next_seq_reading: vstate.next_seq_reading,
        catalog_drive_id: vstate.catalog_drive_id.clone(),
        reading_drive_id: vstate.reading_drive_id.clone(),
        hwms: vstate.hwms.clone(),
        header_hwm_version: vstate.header_hwm_version,
        staging_map: vstate.staging_map.clone(),
        upload_queue: vstate.upload_queue.clone(),
        orphan_since: vstate.orphan_since.clone(),
        import_progress: vstate.import_progress.clone(),
    };
    save_state_atomic(&st_path, state_key, &VaultStateEnvelope::V1(snapshot))
        .map_err(|_| "falha ao persistir estado do Cofre".to_string())?;

    let (_hdr, encoded) = encode_catalog(dek, name_key, seq, catalog)
        .map_err(|_| "falha ao cifrar catálogo do Cofre".to_string())?;
    let cat_path = catalog_file_path(data_dir, name_key, &vstate.vault_device_id);
    write_private_file_atomic(&cat_path, &encoded)
}

/// Cifra e grava um blob (`CVLT` STREAM + Padmé) sob `vault_local/blobs/<uuid>.cvlt`.
pub fn put_vault_blob(
    data_dir: &Path,
    dek: &Dek,
    blob_uuid: [u8; 16],
    plaintext: &[u8],
) -> Result<(), String> {
    if plaintext.len() > MAX_IMPORT_BYTES {
        return Err("arquivo do Cofre excede 64 MiB".to_string());
    }
    ensure_private_dir(&vault_blobs_dir(data_dir))?;
    let (_hdr, encrypted) = encrypt_container(dek, ContainerKind::Blob, blob_uuid, 0, plaintext)
        .map_err(|_| "falha ao cifrar arquivo do Cofre".to_string())?;
    let path = blob_file_path(data_dir, &blob_uuid);
    write_private_file_atomic(&path, &encrypted)
}

/// Lê e decifra um blob `CVLT` do Cofre em memória (`Zeroizing<Vec<u8>>`).
pub fn read_vault_blob(
    data_dir: &Path,
    dek: &Dek,
    blob_uuid: [u8; 16],
) -> Result<Zeroizing<Vec<u8>>, String> {
    let path = blob_file_path(data_dir, &blob_uuid);
    let file = open_readonly_safe(&path)
        .map_err(|_| "arquivo cifrado do Cofre não encontrado".to_string())?;
    let meta = file
        .metadata()
        .map_err(|_| "falha ao ler metadados do blob".to_string())?;
    if !meta.is_file() {
        return Err("blob do Cofre inválido".to_string());
    }
    // Margem para cabeçalho STREAM + tags AEAD + padding Padmé sobre MAX_IMPORT_BYTES.
    let max_ct = (MAX_IMPORT_BYTES as u64) + 8 * 1024 * 1024;
    let mut raw = Vec::new();
    file.take(max_ct + 1)
        .read_to_end(&mut raw)
        .map_err(|_| "falha ao ler blob cifrado".to_string())?;
    if raw.len() as u64 > max_ct {
        return Err("blob do Cofre excede o limite permitido".to_string());
    }
    let (_hdr, plain) = decrypt_container(dek, ContainerKind::Blob, &blob_uuid, &raw)
        .map_err(|_| "falha ao decifrar/autenticar blob do Cofre".to_string())?;
    Ok(plain)
}

fn next_catalog_hlc(catalog: &CatalogV1, wall_ms: u64, device_id: [u8; 16]) -> CatalogHlc {
    let mut max_wall = wall_ms;
    let mut max_counter = 0u32;
    let mut saw_at_max = false;
    for e in &catalog.entries {
        for h in [e.path_hlc, e.content_hlc] {
            if h.wall_ms > max_wall {
                max_wall = h.wall_ms;
                max_counter = h.counter;
                saw_at_max = true;
            } else if h.wall_ms == max_wall {
                max_counter = max_counter.max(h.counter);
                saw_at_max = true;
            }
        }
        if let Some(ref d) = e.deleted {
            let h = d.hlc;
            if h.wall_ms > max_wall {
                max_wall = h.wall_ms;
                max_counter = h.counter;
                saw_at_max = true;
            } else if h.wall_ms == max_wall {
                max_counter = max_counter.max(h.counter);
                saw_at_max = true;
            }
        }
    }
    let counter = if saw_at_max {
        max_counter.saturating_add(1)
    } else {
        0
    };
    CatalogHlc::new(max_wall, counter, device_id)
}

/// Insere ou atualiza um arquivo cifrado no Cofre, atualizando blob + `CVCT` + `vault_state.enc`.
#[allow(clippy::too_many_arguments)]
pub fn upsert_vault_entry(
    data_dir: &Path,
    dek: &Dek,
    name_key: &NameKey,
    state_key: &StateKey,
    vstate: &mut VaultStateV1,
    existing_entry_id: Option<&str>,
    logical_path: &str,
    plaintext: &[u8],
) -> Result<CatalogEntry, String> {
    let normalized = normalize_logical_path_nfc(logical_path.trim());
    validate_logical_path(&normalized)
        .map_err(|_| "caminho lógico inválido no Cofre".to_string())?;

    let mut catalog = load_local_catalog(data_dir, dek, name_key, vstate)?;
    let entry_uuid = match existing_entry_id {
        Some(hex_id) => parse_hex16(hex_id)?,
        None => random_uuid16()?,
    };
    if catalog
        .entries
        .iter()
        .any(|e| e.deleted.is_none() && e.entry_uuid != entry_uuid && e.logical_path == normalized)
    {
        return Err("já existe outro arquivo ativo com este caminho no Cofre".to_string());
    }
    if existing_entry_id.is_some()
        && !catalog
            .entries
            .iter()
            .any(|e| e.entry_uuid == entry_uuid && e.deleted.is_none())
    {
        return Err("entrada do Cofre não encontrada para atualização".to_string());
    }

    let new_blob_uuid = random_uuid16()?;
    put_vault_blob(data_dir, dek, new_blob_uuid, plaintext)?;

    let wall = u64::try_from(now_ms()).unwrap_or(0);
    let hlc = next_catalog_hlc(&catalog, wall, vstate.vault_device_id);

    let updated_entry = if let Some(existing) = catalog
        .entries
        .iter_mut()
        .find(|e| e.entry_uuid == entry_uuid && e.deleted.is_none())
    {
        let prev_blob = existing.head_blob_uuid;
        if !existing.history.contains(&prev_blob) {
            existing.history.insert(0, prev_blob);
            existing.history.truncate(64);
        }
        existing.logical_path = normalized;
        existing.path_hlc = hlc;
        existing.head_blob_uuid = new_blob_uuid;
        existing.content_hlc = hlc;
        existing.clone()
    } else {
        let entry = CatalogEntry {
            entry_uuid,
            logical_path: normalized,
            path_hlc: hlc,
            head_blob_uuid: new_blob_uuid,
            head_blob_drive_id: None,
            content_hlc: hlc,
            history: Vec::new(),
            deleted: None,
        };
        catalog.entries.push(entry.clone());
        entry
    };

    if let Err(err) = save_local_catalog(data_dir, dek, name_key, state_key, vstate, &catalog) {
        let _ = fs::remove_file(blob_file_path(data_dir, &new_blob_uuid));
        return Err(err);
    }

    Ok(updated_entry)
}

/// Marca uma entrada do Cofre como excluída (`DeletedMarker` tombstone) e remove o blob local.
pub fn delete_vault_entry(
    data_dir: &Path,
    dek: &Dek,
    name_key: &NameKey,
    state_key: &StateKey,
    vstate: &mut VaultStateV1,
    entry_id: &str,
) -> Result<(), String> {
    let target_uuid = parse_hex16(entry_id)?;
    let mut catalog = load_local_catalog(data_dir, dek, name_key, vstate)?;
    let wall = u64::try_from(now_ms()).unwrap_or(0);
    let hlc = next_catalog_hlc(&catalog, wall, vstate.vault_device_id);

    let entry = catalog
        .entries
        .iter_mut()
        .find(|e| e.entry_uuid == target_uuid && e.deleted.is_none())
        .ok_or_else(|| "entrada do Cofre não encontrada".to_string())?;
    let blob_to_remove = entry.head_blob_uuid;
    entry.deleted = Some(DeletedMarker {
        deleted_after_blob: blob_to_remove,
        hlc,
    });

    save_local_catalog(data_dir, dek, name_key, state_key, vstate, &catalog)?;
    let _ = fs::remove_file(blob_file_path(data_dir, &blob_to_remove));
    Ok(())
}

/// Retorna tamanho aproximado do blob cifrado em disco (sem decifrar tudo na listagem).
pub fn blob_ciphertext_size(data_dir: &Path, blob_uuid: &[u8; 16]) -> i64 {
    let path = blob_file_path(data_dir, blob_uuid);
    open_readonly_safe(&path)
        .and_then(|f| f.metadata())
        .map(|m| i64::try_from(m.len()).unwrap_or(0))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_crypto::{Argon2Params, RecoveryKey, VaultHeader, derive_name_key, derive_state_key};

    #[test]
    fn vault_store_encrypts_persists_reloads_and_hides_plaintext_on_disk() {
        let dir = std::env::temp_dir().join(format!(
            "cerne-vault-store-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        ensure_private_dir(&dir).unwrap();

        let rk = RecoveryKey::generate().unwrap();
        let (header, dek, vault_id) =
            VaultHeader::create_new(b"senha-mestra-muito-forte", &rk, Argon2Params::default())
                .unwrap();
        let name_key = derive_name_key(&dek);
        let state_key = derive_state_key(&dek);
        let mut vstate = VaultStateV1 {
            vault_id,
            vault_folder_id: None,
            vault_device_id: [7u8; 16],
            device_label: "Test".to_string(),
            rkw: *rk.derive_rkw().as_bytes(),
            last_vault_sync_ms: None,
            next_seq_catalog: 1,
            next_seq_reading: 1,
            catalog_drive_id: None,
            reading_drive_id: None,
            hwms: Vec::new(),
            header_hwm_version: header.header_version,
            staging_map: Vec::new(),
            upload_queue: Vec::new(),
            orphan_since: Vec::new(),
            import_progress: None,
        };

        let secret_text = b"SEGREDO_ULTRA_CONFIDENCIAL_CERNE_2026";
        let entry = upsert_vault_entry(
            &dir,
            &dek,
            &name_key,
            &state_key,
            &mut vstate,
            None,
            "Documentos/imposto-2026.md",
            secret_text,
        )
        .unwrap();

        // Verifica que nem o conteúdo nem o nome do arquivo aparecem em claro no disco!
        let blob_raw = fs::read(blob_file_path(&dir, &entry.head_blob_uuid)).unwrap();
        assert!(
            !blob_raw
                .windows(secret_text.len())
                .any(|w| w == secret_text)
        );
        assert!(!blob_raw.windows(7).any(|w| w == b"imposto"));

        // Recarrega catálogo e decifra blob.
        let reloaded = load_local_catalog(&dir, &dek, &name_key, &vstate).unwrap();
        assert_eq!(reloaded.entries.len(), 1);
        assert_eq!(
            reloaded.entries[0].logical_path,
            "Documentos/imposto-2026.md"
        );
        let plain = read_vault_blob(&dir, &dek, reloaded.entries[0].head_blob_uuid).unwrap();
        assert_eq!(plain.as_slice(), secret_text);

        // Exclui entrada (tombstone) e confirma remoção do blob.
        delete_vault_entry(
            &dir,
            &dek,
            &name_key,
            &state_key,
            &mut vstate,
            &hex16(&entry.entry_uuid),
        )
        .unwrap();
        let after_del = load_local_catalog(&dir, &dek, &name_key, &vstate).unwrap();
        assert!(after_del.entries[0].deleted.is_some());
        assert!(!blob_file_path(&dir, &entry.head_blob_uuid).exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
