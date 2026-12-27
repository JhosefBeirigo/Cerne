//! Merge determinístico do Cofre (Seção 7.6) e descoberta de blobs vivos/órfãos (Seção 7.8).
//!
//! Ordem determinística das regras:
//! 1. Edit-vs-Delete
//! 2. Edit-vs-Edit
//! 3. Rename
//! 4. Create-vs-Create (com resolução recursiva de colisão de caminho)

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use core_domain::{MAX_PATH_BYTES, MAX_SEGMENT_BYTES};
use vault_crypto::derive_vault_conflict_entry_id;

use crate::catalog::{
    CatalogEntry, CatalogHlc, CatalogV1, DeletedMarker, GC_KEPT_HISTORY_LEN, MAX_HISTORY_LEN,
    ReadingItem, ReadingV1,
};

fn hex8(bytes: &[u8; 16]) -> String {
    bytes[..4].iter().map(|b| format!("{b:02x}")).collect()
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Aplica sufixo determinístico ` (conflito-<tag>)` antes da última extensão (ou ao final em dotfiles/sem extensão),
/// garantindo **sempre** `<= MAX_SEGMENT_BYTES` (255 B) e `<= MAX_PATH_BYTES` (4096 B).
/// Se o diretório pai não deixar espaço suficiente para o nome + sufixo, rebaixa o conflito para a raiz.
fn vault_conflict_path(logical_path: &str, tag: &str) -> String {
    let suffix = format!(" (conflito-{tag})");
    let (dir, name) = match logical_path.rsplit_once('/') {
        Some((d, n)) => (Some(d), n),
        None => (None, logical_path),
    };
    let dir_overhead = dir.map_or(0, |d| d.len() + 1);
    let remaining_in_dir = MAX_PATH_BYTES.saturating_sub(dir_overhead);

    // Se o diretório atual não comporta nem 1 byte de nome + sufixo, rebaixa para a raiz.
    let (effective_dir, max_total_name) = if remaining_in_dir > suffix.len() {
        (dir, MAX_SEGMENT_BYTES.min(remaining_in_dir))
    } else {
        (None, MAX_SEGMENT_BYTES)
    };

    let renamed = match name.rsplit_once('.') {
        Some(("", _)) | Some((_, "")) | None => {
            let max_name = max_total_name.saturating_sub(suffix.len());
            let base = truncate_utf8(name, max_name);
            if base.is_empty() {
                format!("conflito-{tag}")
            } else {
                format!("{base}{suffix}")
            }
        }
        Some((stem, ext)) => {
            let tail_len = suffix.len() + 1 + ext.len();
            if tail_len >= max_total_name {
                let max_name = max_total_name.saturating_sub(suffix.len());
                let base = truncate_utf8(name, max_name);
                if base.is_empty() {
                    format!("conflito-{tag}")
                } else {
                    format!("{base}{suffix}")
                }
            } else {
                let max_stem = max_total_name - tail_len;
                let trunc_stem = truncate_utf8(stem, max_stem);
                if trunc_stem.is_empty() {
                    let max_name = max_total_name.saturating_sub(suffix.len());
                    let base = truncate_utf8(name, max_name);
                    if base.is_empty() {
                        format!("conflito-{tag}")
                    } else {
                        format!("{base}{suffix}")
                    }
                } else {
                    format!("{trunc_stem}{suffix}.{ext}")
                }
            }
        }
    };
    let out = match effective_dir {
        Some(d) => format!("{d}/{renamed}"),
        None => renamed,
    };
    debug_assert!(out.len() <= MAX_PATH_BYTES);
    out
}

/// Verifica se `x` descende de `y` (existe caminho dirigido `x -> ... -> y` no grafo de ancestralidade).
/// Seguro contra ciclos.
fn descends_from(
    x: [u8; 16],
    y: [u8; 16],
    edges: &BTreeMap<[u8; 16], BTreeSet<[u8; 16]>>,
) -> bool {
    if x == y {
        return false;
    }
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(x);
    visited.insert(x);
    while let Some(cur) = queue.pop_front() {
        if let Some(parents) = edges.get(&cur) {
            for &p in parents {
                if p == y {
                    return true;
                }
                if visited.insert(p) {
                    queue.push_back(p);
                }
            }
        }
    }
    false
}

/// Dominância estrita: `other` descende de `candidate` e `candidate` NÃO descende de `other`.
/// Garante que nós em um ciclo nunca se eliminem mutuamente.
fn strictly_dominates(
    other: [u8; 16],
    candidate: [u8; 16],
    edges: &BTreeMap<[u8; 16], BTreeSet<[u8; 16]>>,
) -> bool {
    other != candidate && descends_from(other, candidate, edges) && !descends_from(candidate, other, edges)
}

/// Constrói o grafo dirigido `head -> history[0] -> history[1] -> ...` a partir de todas as versões da entrada.
fn build_ancestry_graph(versions: &[&CatalogEntry]) -> BTreeMap<[u8; 16], BTreeSet<[u8; 16]>> {
    let mut edges: BTreeMap<[u8; 16], BTreeSet<[u8; 16]>> = BTreeMap::new();
    for entry in versions {
        let mut prev = entry.head_blob_uuid;
        for &h in &entry.history {
            if h != prev {
                edges.entry(prev).or_default().insert(h);
            }
            prev = h;
        }
    }
    edges
}

/// Constrói `history` seguindo **apenas** ancestrais alcançáveis a partir de `head` (sem misturar ramos concorrentes).
/// Primeiro preserva a cadeia da versão escolhida (com desempate determinístico), depois expande via BFS no grafo.
fn ancestry_history(
    head: [u8; 16],
    preferred_chain: &[[u8; 16]],
    edges: &BTreeMap<[u8; 16], BTreeSet<[u8; 16]>>,
) -> Vec<[u8; 16]> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut queue = VecDeque::new();
    seen.insert(head);
    queue.push_back(head);

    for &h in preferred_chain {
        if out.len() >= MAX_HISTORY_LEN {
            return out;
        }
        if seen.insert(h) {
            out.push(h);
            queue.push_back(h);
        }
    }

    while let Some(cur) = queue.pop_front() {
        if out.len() >= MAX_HISTORY_LEN {
            break;
        }
        if let Some(parents) = edges.get(&cur) {
            for &p in parents {
                if seen.insert(p) {
                    out.push(p);
                    queue.push_back(p);
                    if out.len() >= MAX_HISTORY_LEN {
                        break;
                    }
                }
            }
        }
    }
    out
}

/// Executa o merge determinístico e comutativo de `N` catálogos de dispositivos.
pub fn merge_catalogs(catalogs: &[CatalogV1]) -> Vec<CatalogEntry> {
    let mut by_entry: BTreeMap<[u8; 16], Vec<&CatalogEntry>> = BTreeMap::new();
    for cat in catalogs {
        for entry in &cat.entries {
            by_entry.entry(entry.entry_uuid).or_default().push(entry);
        }
    }

    let mut resolved: BTreeMap<[u8; 16], CatalogEntry> = BTreeMap::new();
    let mut conflict_entries: Vec<CatalogEntry> = Vec::new();

    for (entry_uuid, versions) in by_entry {
        let edges = build_ancestry_graph(&versions);

        // Regra 3 (Rename) para a entrada principal: maior (path_hlc, logical_path) com desempate total.
        let Some(best_path_entry) = versions.iter().copied().max_by(|a, b| {
            (a.path_hlc, &a.logical_path, a.content_hlc, a.head_blob_uuid).cmp(&(
                b.path_hlc,
                &b.logical_path,
                b.content_hlc,
                b.head_blob_uuid,
            ))
        }) else {
            continue;
        };

        let tombstones: Vec<(&CatalogEntry, &DeletedMarker)> = versions
            .iter()
            .filter_map(|e| e.deleted.as_ref().map(|d| (*e, d)))
            .collect();
        let live_versions: Vec<&CatalogEntry> = versions
            .iter()
            .copied()
            .filter(|e| e.deleted.is_none())
            .collect();

        // Agrupa versões vivas por head_blob_uuid com desempate determinístico total.
        let mut live_by_blob: BTreeMap<[u8; 16], &CatalogEntry> = BTreeMap::new();
        for lv in live_versions {
            live_by_blob
                .entry(lv.head_blob_uuid)
                .and_modify(|cur| {
                    let lv_key = (
                        lv.content_hlc,
                        lv.path_hlc,
                        &lv.logical_path,
                        &lv.head_blob_drive_id,
                        &lv.history,
                    );
                    let cur_key = (
                        cur.content_hlc,
                        cur.path_hlc,
                        &cur.logical_path,
                        &cur.head_blob_drive_id,
                        &cur.history,
                    );
                    if lv_key > cur_key {
                        *cur = lv;
                    }
                })
                .or_insert(lv);
        }

        // Calcula heads maximais vivas usando dominância estrita (seguro contra ciclos).
        let live_blobs: Vec<[u8; 16]> = live_by_blob.keys().copied().collect();
        let mut maximal_live: Vec<&CatalogEntry> = live_blobs
            .iter()
            .filter(|&&candidate| {
                !live_blobs
                    .iter()
                    .any(|&other| strictly_dominates(other, candidate, &edges))
            })
            .map(|b| live_by_blob[b])
            .collect();
        maximal_live.sort_by(|a, b| {
            b.content_hlc
                .cmp(&a.content_hlc)
                .then_with(|| b.head_blob_uuid.cmp(&a.head_blob_uuid))
                .then_with(|| b.history.cmp(&a.history))
        });

        // Tombstones maximais por ancestralidade (evita regressão sob clock skew).
        let maximal_tombstones: Vec<(&CatalogEntry, &DeletedMarker)> = tombstones
            .iter()
            .copied()
            .filter(|(_, candidate)| {
                !tombstones
                    .iter()
                    .any(|(_, other)| strictly_dominates(other.deleted_after_blob, candidate.deleted_after_blob, &edges))
            })
            .collect();

        let winning_tombstone = maximal_tombstones
            .iter()
            .max_by(|(ea, da), (eb, db)| {
                (
                    da.hlc,
                    da.deleted_after_blob,
                    ea.content_hlc,
                    &ea.head_blob_drive_id,
                    &ea.history,
                )
                    .cmp(&(
                        db.hlc,
                        db.deleted_after_blob,
                        eb.content_hlc,
                        &eb.head_blob_drive_id,
                        &eb.history,
                    ))
            })
            .copied();

        // Regra 1: Edit-vs-Delete.
        let delete_wins = match winning_tombstone {
            None => false,
            Some((_, marker)) => {
                if maximal_live.is_empty() {
                    true
                } else {
                    maximal_live.iter().all(|lv| {
                        lv.head_blob_uuid == marker.deleted_after_blob
                            || strictly_dominates(marker.deleted_after_blob, lv.head_blob_uuid, &edges)
                    })
                }
            }
        };

        if delete_wins {
            if let Some((t_entry, marker)) = winning_tombstone {
                let head = marker.deleted_after_blob;
                resolved.insert(
                    entry_uuid,
                    CatalogEntry {
                        entry_uuid,
                        logical_path: best_path_entry.logical_path.clone(),
                        path_hlc: best_path_entry.path_hlc,
                        head_blob_uuid: head,
                        head_blob_drive_id: t_entry.head_blob_drive_id.clone(),
                        content_hlc: t_entry.content_hlc,
                        history: ancestry_history(head, &t_entry.history, &edges),
                        deleted: Some(marker.clone()),
                    },
                );
                continue;
            }
        }

        // Edição vence: Regra 2 (Edit-vs-Edit).
        let Some(&winner) = maximal_live.first() else {
            continue;
        };
        resolved.insert(
            entry_uuid,
            CatalogEntry {
                entry_uuid,
                logical_path: best_path_entry.logical_path.clone(),
                path_hlc: best_path_entry.path_hlc,
                head_blob_uuid: winner.head_blob_uuid,
                head_blob_drive_id: winner.head_blob_drive_id.clone(),
                content_hlc: winner.content_hlc,
                history: ancestry_history(winner.head_blob_uuid, &winner.history, &edges),
                deleted: None,
            },
        );

        for loser in &maximal_live[1..] {
            let conflict_id =
                derive_vault_conflict_entry_id(&entry_uuid, &loser.head_blob_uuid);
            let tag = hex8(&loser.head_blob_uuid);
            let conflict_path = vault_conflict_path(&loser.logical_path, &tag);
            conflict_entries.push(CatalogEntry {
                entry_uuid: conflict_id,
                logical_path: conflict_path,
                path_hlc: loser.path_hlc,
                head_blob_uuid: loser.head_blob_uuid,
                head_blob_drive_id: loser.head_blob_drive_id.clone(),
                content_hlc: loser.content_hlc,
                history: ancestry_history(loser.head_blob_uuid, &loser.history, &edges),
                deleted: None,
            });
        }
    }

    for ce in conflict_entries {
        resolved.entry(ce.entry_uuid).or_insert(ce);
    }

    // Regra 4: Create-vs-Create (entradas vivas distintas com o mesmo logical_path).
    // Nota: o chamador deve persistir o rename resultante (avançando path_hlc) para evitar
    // que o item "salte de volta" caso o vencedor seja renomeado/removido depois.
    resolve_path_collisions(&mut resolved);

    resolved.into_values().collect()
}

fn resolve_path_collisions(entries: &mut BTreeMap<[u8; 16], CatalogEntry>) {
    let mut occupied: BTreeSet<String> = BTreeSet::new();
    let mut live_order: Vec<(CatalogHlc, [u8; 16])> = entries
        .values()
        .filter(|e| e.deleted.is_none())
        .map(|e| (e.path_hlc, e.entry_uuid))
        .collect();
    live_order.sort();

    for (_, id) in live_order {
        let current_path = entries[&id].logical_path.clone();
        if occupied.insert(current_path.clone()) {
            continue;
        }
        let base_tag = hex8(&id);
        let mut candidate = vault_conflict_path(&current_path, &base_tag);
        let mut counter: u32 = 2;
        while occupied.contains(&candidate) {
            let tag = format!("{base_tag}-{counter}");
            candidate = vault_conflict_path(&current_path, &tag);
            counter = match counter.checked_add(1) {
                Some(n) => n,
                None => break,
            };
        }
        occupied.insert(candidate.clone());
        if let Some(entry) = entries.get_mut(&id) {
            entry.logical_path = candidate;
        }
    }
}

/// Merge *last-write-wins* de progresso de leitura por `entry_uuid`.
pub fn merge_readings(readings: &[ReadingV1]) -> Vec<ReadingItem> {
    let mut best: BTreeMap<[u8; 16], ReadingItem> = BTreeMap::new();
    for reading in readings {
        for item in &reading.items {
            best.entry(item.entry_uuid)
                .and_modify(|cur| {
                    let item_key = (item.updated_hlc, &item.position_ref, item.percent);
                    let cur_key = (cur.updated_hlc, &cur.position_ref, cur.percent);
                    if item_key > cur_key {
                        *cur = item.clone();
                    }
                })
                .or_insert_with(|| item.clone());
        }
    }
    best.into_values().collect()
}

/// Retorna o conjunto de `blob_uuid` vivos para o GC:
/// `head_blob_uuid` de toda entrada viva + até as 5 versões anteriores **distintas** mais recentes de `history`.
/// Deve ser alimentado com todas as entradas **brutas** de 100% dos catálogos autenticados conhecidos (Seção 7.8).
pub fn live_blob_uuids(entries: &[CatalogEntry]) -> BTreeSet<[u8; 16]> {
    let mut live = BTreeSet::new();
    for entry in entries {
        if entry.deleted.is_some() {
            continue;
        }
        live.insert(entry.head_blob_uuid);
        let mut kept = 0usize;
        let mut seen = BTreeSet::new();
        seen.insert(entry.head_blob_uuid);
        for &prev in &entry.history {
            if seen.insert(prev) {
                live.insert(prev);
                kept += 1;
                if kept >= GC_KEPT_HISTORY_LEN {
                    break;
                }
            }
        }
    }
    live
}

/// Descobre blobs órfãos (sem duplicatas) comparando a listagem remota de `vault/blobs/` com o conjunto de vivos.
pub fn compute_orphan_blobs(
    remote_blobs: &[[u8; 16]],
    live: &BTreeSet<[u8; 16]>,
) -> Vec<[u8; 16]> {
    let mut seen = BTreeSet::new();
    let mut orphans = Vec::new();
    for &id in remote_blobs {
        if !live.contains(&id) && seen.insert(id) {
            orphans.push(id);
        }
    }
    orphans
}
