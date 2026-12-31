//! Dicionário offline (Wikcionário PT + FreeDict EN ↔ PT) em Rust respaldado por SQLite read-only.
//!
//! Na primeira consulta, converte os 3 JSONs (~6,3 MB) em um índice SQLite `WITHOUT ROWID`
//! (`<data_dir>/offline_dict_v1.db`) em uma transação atômica e libera imediatamente a RAM
//! temporária do parse. Todas as consultas seguintes (inclusive após reiniciar o app) abrem
//! o banco em modo `SQLITE_OPEN_READ_ONLY`, consumindo <1–2 MB de RAM e respondendo em <1 ms.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::Serialize;
use tauri::Manager;

use crate::AppState;

const DICT_DB_FILENAME: &str = "offline_dict_v1.db";
const DICT_SCHEMA_VERSION: i32 = 1;
const LANG_PT_DEF: u8 = 0;
const LANG_EN_PT: u8 = 1;
const LANG_PT_EN: u8 = 2;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineDefinition {
    pub key: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineSecondary {
    pub direction: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineLookupResult {
    pub word: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition: Option<OfflineDefinition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub translation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary: Option<OfflineSecondary>,
}

trait DictStore {
    fn get(&self, lang: u8, word: &str) -> Option<String>;
}

struct SqliteDictStore {
    conn: Mutex<Connection>,
}

impl SqliteDictStore {
    fn open_readonly(path: &Path) -> Result<Self, String> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|_| "falha ao abrir índice do dicionário offline".to_string())?;
        let ver: i32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap_or(0);
        if ver != DICT_SCHEMA_VERSION {
            return Err("versão do índice do dicionário incompatível".to_string());
        }
        // Limita cache interno de páginas do SQLite a ~512 KiB para manter RAM mínima no Android.
        let _ = conn.pragma_update(None, "cache_size", -512);
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }
}

impl DictStore for SqliteDictStore {
    fn get(&self, lang: u8, word: &str) -> Option<String> {
        let conn = self.conn.lock().ok()?;
        let mut stmt = conn
            .prepare_cached("SELECT val FROM dict WHERE lang = ?1 AND word = ?2;")
            .ok()?;
        stmt.query_row(params![lang, word], |r| r.get::<_, String>(0))
            .optional()
            .ok()
            .flatten()
    }
}

static DICT_STORE: OnceLock<SqliteDictStore> = OnceLock::new();
static DICT_INIT_LOCK: Mutex<()> = Mutex::new(());

fn read_dict_asset(app: &tauri::AppHandle, filename: &str) -> Result<Vec<u8>, String> {
    let asset_path = format!("dict/{filename}");
    if let Some(asset) = app.asset_resolver().get(asset_path.clone()) {
        return Ok(asset.bytes);
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("app/public/dict").join(filename));
        candidates.push(cwd.join("../app/public/dict").join(filename));
        candidates.push(cwd.join("public/dict").join(filename));
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    candidates.push(manifest_dir.join("../app/public/dict").join(filename));
    for path in candidates {
        if path.is_file() {
            return fs::read(&path)
                .map_err(|_| format!("falha ao ler arquivo do dicionário {filename}"));
        }
    }
    Err(format!("arquivo de dicionário ausente: {asset_path}"))
}

fn build_sqlite_dict_from_json(
    db_path: &Path,
    pt_def_bytes: &[u8],
    en_pt_bytes: &[u8],
    pt_en_bytes: &[u8],
) -> Result<(), String> {
    let parent = db_path
        .parent()
        .ok_or_else(|| "caminho do dicionário inválido".to_string())?;
    let tmp_path = parent.join(format!(".{DICT_DB_FILENAME}.tmp"));
    let _ = fs::remove_file(&tmp_path);

    let build_res = (|| -> Result<(), String> {
        let mut conn = Connection::open(&tmp_path)
            .map_err(|_| "falha ao criar índice SQLite do dicionário".to_string())?;
        conn.execute_batch(
            "PRAGMA synchronous = OFF;
             PRAGMA journal_mode = OFF;
             PRAGMA temp_store = MEMORY;
             CREATE TABLE dict (
                 lang INTEGER NOT NULL,
                 word TEXT NOT NULL,
                 val  TEXT NOT NULL,
                 PRIMARY KEY (lang, word)
             ) WITHOUT ROWID;",
        )
        .map_err(|_| "falha ao preparar schema do dicionário".to_string())?;

        for (lang, raw) in [
            (LANG_PT_DEF, pt_def_bytes),
            (LANG_EN_PT, en_pt_bytes),
            (LANG_PT_EN, pt_en_bytes),
        ] {
            let parsed: HashMap<String, String> = serde_json::from_slice(raw)
                .map_err(|_| "falha ao interpretar JSON do dicionário".to_string())?;
            let tx = conn
                .transaction()
                .map_err(|_| "falha ao abrir transação do dicionário".to_string())?;
            {
                let mut stmt = tx
                    .prepare("INSERT OR REPLACE INTO dict (lang, word, val) VALUES (?1, ?2, ?3);")
                    .map_err(|_| "falha ao preparar inserção do dicionário".to_string())?;
                for (k, v) in parsed {
                    stmt.execute(params![lang, k, v])
                        .map_err(|_| "falha ao gravar verbete no dicionário".to_string())?;
                }
            }
            tx.commit()
                .map_err(|_| "falha ao finalizar transação do dicionário".to_string())?;
            // `parsed` é descartado aqui antes de carregar o próximo JSON, reduzindo pico de RAM.
        }

        conn.pragma_update(None, "user_version", DICT_SCHEMA_VERSION)
            .map_err(|_| "falha ao gravar versão do dicionário".to_string())?;
        Ok(())
    })();

    if let Err(err) = build_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    fs::rename(&tmp_path, db_path).map_err(|_| {
        let _ = fs::remove_file(&tmp_path);
        "falha ao finalizar arquivo do dicionário offline".to_string()
    })?;
    Ok(())
}

fn ensure_dict_store(app: &tauri::AppHandle) -> Result<&'static SqliteDictStore, String> {
    if let Some(store) = DICT_STORE.get() {
        return Ok(store);
    }
    let _guard = DICT_INIT_LOCK
        .lock()
        .map_err(|_| "erro ao sincronizar carga do dicionário".to_string())?;
    if let Some(store) = DICT_STORE.get() {
        return Ok(store);
    }

    let data_dir = app.state::<AppState>().data_dir.clone();
    let db_path = data_dir.join(DICT_DB_FILENAME);

    let store = match SqliteDictStore::open_readonly(&db_path) {
        Ok(existing) => existing,
        Err(_) => {
            let pt_def_bytes = read_dict_asset(app, "pt-def.json")?;
            let en_pt_bytes = read_dict_asset(app, "en-pt.json")?;
            let pt_en_bytes = read_dict_asset(app, "pt-en.json")?;
            build_sqlite_dict_from_json(&db_path, &pt_def_bytes, &en_pt_bytes, &pt_en_bytes)?;
            SqliteDictStore::open_readonly(&db_path)?
        }
    };

    let _ = DICT_STORE.set(store);
    DICT_STORE
        .get()
        .ok_or_else(|| "falha ao inicializar índice do dicionário".to_string())
}

fn is_edge_punct(c: char) -> bool {
    matches!(
        c,
        '“' | '”'
            | '"'
            | '\''
            | '`'
            | '.'
            | ','
            | ';'
            | ':'
            | '!'
            | '?'
            | '('
            | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '«'
            | '»'
            | '—'
            | '–'
            | '-'
    )
}

fn normalize_word(raw: &str) -> String {
    raw.trim()
        .to_lowercase()
        .trim_matches(is_edge_punct)
        .to_string()
}

fn strip_accents(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let mapped = match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            'ý' | 'ÿ' => 'y',
            _ => c,
        };
        out.push(mapped);
    }
    out
}

fn candidate_stems(word: &str) -> Vec<String> {
    let mut list: Vec<String> = Vec::with_capacity(12);
    let mut seen: HashSet<String> = HashSet::with_capacity(12);
    let mut push = |s: String| {
        if !s.is_empty() && seen.insert(s.clone()) {
            list.push(s);
        }
    };

    push(word.to_string());
    let no_acc = strip_accents(word);
    if no_acc != word {
        push(no_acc);
    }

    let char_len = word.chars().count();

    if let Some(stem) = word.strip_suffix("ies")
        && char_len > 4
    {
        push(format!("{stem}y"));
    }
    if let Some(stem) = word.strip_suffix("ing")
        && char_len > 5
    {
        push(stem.to_string());
        push(format!("{stem}e"));
    }
    if let Some(stem) = word.strip_suffix("ed")
        && char_len > 4
    {
        push(stem.to_string());
        push(format!("{stem}e"));
    }
    if let Some(stem) = word.strip_suffix("es")
        && char_len > 4
    {
        push(stem.to_string());
    }
    if let Some(stem) = word.strip_suffix('s')
        && char_len > 3
    {
        push(stem.to_string());
    }
    if let Some(stem) = word.strip_suffix("ly")
        && char_len > 4
    {
        push(stem.to_string());
    }

    if let Some(stem) = word.strip_suffix("ões")
        && char_len > 4
    {
        push(format!("{stem}ão"));
    }
    if let Some(stem) = word.strip_suffix("ais")
        && char_len > 4
    {
        push(format!("{stem}al"));
    }
    if let Some(stem) = word.strip_suffix("eis")
        && char_len > 4
    {
        push(format!("{stem}el"));
    }
    if let Some(stem) = word.strip_suffix("is")
        && char_len > 3
    {
        push(format!("{stem}il"));
    }
    if let Some(stem) = word.strip_suffix('a')
        && char_len > 4
    {
        push(format!("{stem}o"));
    }
    if let Some(stem) = word.strip_suffix("as")
        && char_len > 4
    {
        push(format!("{stem}o"));
    }
    if let Some(stem) = word.strip_suffix("os")
        && char_len > 4
    {
        push(format!("{stem}o"));
    }
    if let Some(stem) = word.strip_suffix("mente")
        && char_len > 7
    {
        push(stem.to_string());
    }

    if word.contains('ê') {
        push(word.replace('ê', "é"));
    }
    if word.contains('ô') {
        push(word.replace('ô', "ó"));
    }

    list
}

fn find_in_store(store: &impl DictStore, lang: u8, word: &str) -> Option<(String, String)> {
    for cand in candidate_stems(word) {
        if let Some(val) = store.get(lang, &cand) {
            return Some((cand, val));
        }
    }
    None
}

fn extract_ver_redirect(text: &str) -> Option<String> {
    let trimmed = text.trim_start();
    let rest = if let Some(after) = trimmed
        .strip_prefix("ver ")
        .or_else(|| trimmed.strip_prefix("Ver "))
    {
        after
    } else {
        let (first, after_space) = trimmed.split_once(char::is_whitespace)?;
        if !first.chars().all(|c| c.is_alphabetic() || c == '.') {
            return None;
        }
        let after_space = after_space.trim_start();
        after_space
            .strip_prefix("ver ")
            .or_else(|| after_space.strip_prefix("Ver "))?
    };
    let target_raw = rest
        .split(|c: char| c.is_whitespace() || matches!(c, '|' | ',' | ';'))
        .next()?;
    let target = normalize_word(target_raw);
    if target.is_empty() {
        None
    } else {
        Some(target)
    }
}

fn find_pt_definition(store: &impl DictStore, word: &str) -> Option<OfflineDefinition> {
    let (mut key, mut text) = find_in_store(store, LANG_PT_DEF, word)?;
    if let Some(target) = extract_ver_redirect(&text)
        && let Some(followed) = store.get(LANG_PT_DEF, &target)
        && extract_ver_redirect(&followed).is_none()
    {
        text = followed;
        key = target;
    }
    Some(OfflineDefinition { key, text })
}

fn strip_pos_prefix(s: &str) -> &str {
    let trimmed = s.trim();
    if let Some((prefix, rest)) = trimmed.split_once(':')
        && !prefix.is_empty()
        && prefix.chars().all(|c| c.is_ascii_alphabetic())
    {
        return rest.trim();
    }
    trimmed
}

fn lookup_in_store(store: &impl DictStore, raw_input: &str) -> Option<OfflineLookupResult> {
    let cleaned = normalize_word(raw_input);
    if cleaned.is_empty() {
        return None;
    }

    let def_hit = if !cleaned.contains(' ') {
        find_pt_definition(store, &cleaned)
    } else {
        None
    };
    let en_hit = find_in_store(store, LANG_EN_PT, &cleaned);
    let pt_hit = find_in_store(store, LANG_PT_EN, &cleaned);

    if def_hit.is_some() || en_hit.is_some() || pt_hit.is_some() {
        let mut res = OfflineLookupResult {
            word: cleaned,
            matched_key: None,
            definition: def_hit,
            direction: None,
            translation: None,
            secondary: None,
        };
        match (pt_hit, en_hit) {
            (Some((pt_k, pt_v)), Some((_, en_v))) => {
                res.matched_key = Some(pt_k);
                res.direction = Some("PT → EN".to_string());
                res.translation = Some(pt_v);
                res.secondary = Some(OfflineSecondary {
                    direction: "EN → PT".to_string(),
                    text: en_v,
                });
            }
            (None, Some((en_k, en_v))) => {
                res.matched_key = Some(en_k);
                res.direction = Some("EN → PT".to_string());
                res.translation = Some(en_v);
            }
            (Some((pt_k, pt_v)), None) => {
                res.matched_key = Some(pt_k);
                res.direction = Some("PT → EN".to_string());
                res.translation = Some(pt_v);
            }
            (None, None) => {}
        }
        return Some(res);
    }

    let words: Vec<&str> = cleaned.split_whitespace().collect();
    if words.len() > 1 && words.len() <= 16 {
        let mapped: Vec<String> = words
            .iter()
            .map(|w| {
                let norm = normalize_word(w);
                if let Some((_, val)) = find_in_store(store, LANG_EN_PT, &norm) {
                    let first = val.split(';').next().unwrap_or(&val);
                    return strip_pos_prefix(first).to_string();
                }
                if let Some((_, val)) = find_in_store(store, LANG_PT_EN, &norm) {
                    let first = val.split(';').next().unwrap_or(&val);
                    return strip_pos_prefix(first).to_string();
                }
                (*w).to_string()
            })
            .collect();
        let joined = mapped.join(" ");
        if joined != cleaned {
            return Some(OfflineLookupResult {
                word: cleaned,
                matched_key: None,
                definition: None,
                direction: Some("FRASE".to_string()),
                translation: Some(joined),
                secondary: None,
            });
        }
    }

    None
}

#[tauri::command]
pub async fn lookup_offline_word(
    app: tauri::AppHandle,
    query: String,
) -> Result<Option<OfflineLookupResult>, String> {
    if query.len() > 512 {
        return Ok(None);
    }
    tauri::async_runtime::spawn_blocking(move || {
        let store = ensure_dict_store(&app)?;
        Ok(lookup_in_store(store, &query))
    })
    .await
    .map_err(|_| "falha na consulta ao dicionário offline".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_dict_roundtrip_redirects_stems_and_phrases() {
        let dir = std::env::temp_dir().join(format!("cerne-dict-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let db_path = dir.join(DICT_DB_FILENAME);

        let pt_def =
            r#"{"efémero":"adj. que dura pouco","efêmero":"adj. ver efémero","livro":"subst. obra impressa"}"#
                .as_bytes();
        let en_pt = br#"{"book":"s: livro; obra","read":"vt: ler"}"#;
        let pt_en = br#"{"livro":"book"}"#;

        build_sqlite_dict_from_json(&db_path, pt_def, en_pt, pt_en).unwrap();
        let store = SqliteDictStore::open_readonly(&db_path).unwrap();

        let r = lookup_in_store(&store, "“Efêmero”.").unwrap();
        let def = r.definition.unwrap();
        assert_eq!(def.key, "efémero");
        assert_eq!(def.text, "adj. que dura pouco");

        let plural = lookup_in_store(&store, "books").unwrap();
        assert_eq!(plural.direction.as_deref(), Some("EN → PT"));
        assert_eq!(plural.translation.as_deref(), Some("s: livro; obra"));

        let phrase = lookup_in_store(&store, "read book").unwrap();
        assert_eq!(phrase.direction.as_deref(), Some("FRASE"));
        assert_eq!(phrase.translation.as_deref(), Some("ler livro"));

        let _ = fs::remove_dir_all(&dir);
    }
}
