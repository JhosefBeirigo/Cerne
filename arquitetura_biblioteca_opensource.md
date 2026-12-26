# Arquitetura de Software — Biblioteca Pessoal Open Source (Linux e Android)

## 1. Visão Geral e Princípios Arquiteturais

Este documento especifica a arquitetura técnica de um aplicativo **100% open source** (licença sugerida: **AGPLv3** ou **GPLv3**, sem nenhum SDK proprietário), multiplataforma (**Linux** e **Android**) e de **custo operacional zero (R$ 0)** para unificar livros digitais, documentos gerais, planilhas e textos próprios em Markdown com busca por conteúdo e sincronização em nuvem.

### Princípios Inegociáveis
1. **Offline-First:** leitura, edição de textos próprios, organização e busca por conteúdo funcionam localmente sem conexão à internet; a sincronização atua de forma assíncrona.
2. **BYOC (Bring Your Own Cloud) a R$ 0:** nenhum servidor central mantido pelo projeto. Cada usuário conecta sua própria conta do **Google Drive** utilizando o escopo não-restrito **`https://www.googleapis.com/auth/drive.file`** (evitando a auditoria paga CASA Tier 2 em distribuição pública).
3. **Separação Estrita de Zonas (Público vs. Cofre):**
   - **Público:** arquivos legíveis no Google Drive, indexáveis pelo motor de busca local (SQLite FTS5) conforme regras configuráveis do usuário.
   - **Cofre (Vault):** criptografia ponta a ponta (E2EE) local antes do upload, nomes ofuscados na nuvem, **zero indexação** e **zero metadados gravados no `library.db`**.
4. **Conservadorismo contra Perda de Dados:** conflitos de edição (inclusive *Edit-vs-Delete*) nunca sobrescrevem trabalho silenciosamente; o motor preserva ambas as versões gerando cópia de conflito para resolução manual.
5. **Núcleo Portável e Desacoplado em Rust:** toda lógica crítica reside em crates Rust puras/portáveis compartilhadas entre Linux, Android (via **Tauri v2**) e execução **headless** em background (`WorkManager` Android / worker filho Linux), sem acoplamento à camada de UI.

---

## 2. Arquitetura em Camadas e Componentes

```mermaid
flowchart TB
    subgraph UI["Frontend Web Leve (Svelte 5 + TypeScript + Vite)"]
        MD["Editor Markdown (CodeMirror 6)"]
        READER["Leitor Nativo (EPUB: foliate-js / PDF: PDF.js + RangeTransport)"]
        SEARCH_UI["Busca Global & Filtros"]
        VAULT_UI["UI do Cofre & Resolução de Conflitos"]
    end

    subgraph IPC["Ponte Tauri v2"]
        CMD["Commands Assíncronos + Events"]
        CHAN["IPC Binary Channel (Chunks 256 KiB) + libfile:// autenticado"]
    end

    subgraph RUST["Núcleo Rust (Cargo Workspace — Independente de UI)"]
        DOM["core-domain (Entidades, HLC, Regras de Conflito)"]
        DB["storage-db (SQLite WAL + FTS5)"]
        EXT["extractors (EPUB/PDF/DOCX/ODT/XLSX/ODS/CSV/MD + Tesseract opcional)"]
        IDX["indexer (Fila, Regras por Extensão & Cache .zst)"]
        SYNC["sync-engine (Outbox, Changes, TOCTOU Guard, GC, Conflitos)"]
        GDRV["gdrive-provider (impl SyncProvider — Drive API v3)"]
        VAULT["vault-crypto (Argon2id + KEK/DEK + XChaCha20-Poly1305 Chunked)"]
        FFI["core-headless-ffi (UniFFI/JNI para WorkManager sem WebView)"]
    end

    subgraph NATIVE["Adaptadores Nativos de Plataforma"]
        AND["Android (Plugins Kotlin): Custom Tabs OAuth + Keystore/AES-GCM, FileProvider, WorkManager (DeviceIdle), FLAG_SECURE"]
        LIN["Linux (Rust/OS): OAuth Loopback + libsecret, xdg-open + inotify, Subprocesso nice/ionice + Idle Fallback"]
    end

    CLOUD["Google Drive do Usuário (Escopo drive.file)"]

    UI <--> IPC
    IPC <--> RUST
    FFI <--> DB
    FFI <--> EXT
    FFI <--> IDX
    RUST <--> NATIVE
    GDRV <--> CLOUD
```

### Decisões de Frontend, Streaming e Segurança da Ponte IPC
- **Frontend (Svelte 5 + TypeScript):** escolhido pelo baixo consumo de RAM e bundle reduzido no Android WebView.
- **Leitura e Edição Nativa:**
  - **Markdown/TXT:** CodeMirror 6 (suporte a arquivos longos, syntax highlight, busca interna).
  - **EPUB:** `foliate-js` (open source, paginação, temas e CFI para posição de leitura).
  - **PDF:** `PDF.js` usando **`PDFDataRangeTransport` customizado** conectado ao `tauri::ipc::Channel` em chunks binários de **256 KiB** com limite de cache de páginas configurado para Android de baixa RAM (lê páginas sob demanda direto do Rust/Cofre em RAM, evitando serialização Base64/JSON e bugs de HTTP `Range` em `shouldInterceptRequest` no Android WebView).
- **Segurança do protocolo `libfile://`:** usado apenas para recursos estáticos do leitor (ex.: imagens internas de EPUB). Exige **token efêmero de sessão** gerado a cada inicialização do app e aceita exclusivamente `file_id` (UUID validado contra a sessão), bloqueando *path traversal* e acessos arbitrários ao sistema de arquivos.
- **Isolamento de Cache do WebView:** ao entrar na rota do Cofre, respostas binárias enviam `Cache-Control: no-store, no-cache, must-revalidate`; no Android, o WebView opera com cache em disco desabilitado para rotas sensíveis e campos de entrada do Cofre aplicam `IME_FLAG_NO_PERSONALIZED_LEARNING`.

---

## 3. Estrutura no Google Drive (`drive.file`)

Para eliminar contenção de escrita em um único arquivo global mutável, o sistema combina a API incremental `changes.list` do Google Drive v3, metadados em `appProperties` por arquivo e arquivos de estado particionados por `device_id`.

```text
/BibliotecaApp/                          (Pasta raiz com appProperties: app_role=library_root)
├── public/                              (Zona Pública — arquivos legíveis pelo usuário)
│   ├── Livros/
│   │   └── exemplo.epub
│   ├── Planilhas/
│   │   └── orcamento.xlsx
│   └── Notas/
│       └── ideias.md
├── .meta/                               (Metadados leves e cache de busca — Zona Pública)
│   ├── index_cache/
│   │   └── <file_uuid>_<sha256_16>.txt.zst
│   └── reading_state/
│       └── <device_id>.json             (Progresso de leitura da Zona Pública por dispositivo)
└── vault/                               (Zona Cofre — 100% E2EE, nunca indexada)
    ├── vault_header.json                (Versão, salt/params Argon2id, DEK cifrada com KEK e Recovery Key)
    ├── catalog/
    │   └── <device_id>.vcat.enc         (Catálogo cifrado do Cofre por dispositivo)
    ├── reading/
    │   └── <device_id>.vread.enc        (Progresso de leitura do Cofre por dispositivo — leve)
    └── blobs/
        └── <blob_uuid>.enc              (Blobs imutáveis cifrados em chunks, nome ofuscado + padding)
```

### Limitações Explícitas do Escopo `drive.file` e Eleição da Pasta Raiz
- **Visibilidade sob `drive.file`:** arquivos enviados ou substituídos diretamente pelo usuário na interface web do Google Drive **não são visíveis** ao aplicativo. A UX deixa claro que toda importação deve ocorrer pelo app (com opção futura de integração via Google Picker, que concede acesso pontual sob `drive.file`).
- **BYOC de Credenciais OAuth para Forks Open Source:** a distribuição oficial usa o `client_id` público do projeto (sem client secret em apps instalados/PKCE). Como o `drive.file` isola arquivos por `client_id`, builds independentes/forks podem configurar um `client_id` próprio em *Configurações Avançadas* (custo R$ 0 no Google Cloud Console).
- **Eleição Determinística da Pasta Raiz:** o Google Drive permite pastas homônimas. Ao inicializar, `ensure_root_layout()` lista todas as pastas com `appProperties.app_role = 'library_root'`. Se dois dispositivos novos criaram `/BibliotecaApp/` simultaneamente, ambos elegem deterministicamente a pasta com **menor `createdTime` (desempate pelo menor `drive_file_id` lexicográfico)**, movem eventuais arquivos da pasta secundária para a principal e enviam a pasta duplicada para a lixeira.

### Propriedades `appProperties` (Zona Pública)
Cada arquivo em `public/` carrega:
- `app_uuid`: UUIDv7 único do item (sobrevive a renomeações e movimentações).
- `zone`: `"public"`.
- `content_sha256`: hash SHA-256 do conteúdo enviado.
- `base_rev`: `headRevisionId` anterior conhecido pelo dispositivo remetente.
- `origin_device`: `device_id` autor do upload.

---

## 4. Modelo de Dados Local (SQLite + FTS5)

O banco local `library.db` opera com `PRAGMA journal_mode = WAL;`, `PRAGMA foreign_keys = ON;`, `PRAGMA busy_timeout = 5000;` e `PRAGMA synchronous = NORMAL;`.

**Invariante Absoluto de Isolamento:** o `library.db` armazena **exclusivamente** a **Zona Pública**, configurações e estado de sync. **Nenhum arquivo, nome, hash de plaintext, sessão de abertura externa ou progresso de leitura do Cofre é gravado em `library.db`.**

```sql
-- Arquivos da Zona Pública
CREATE TABLE files (
    id               TEXT PRIMARY KEY,              -- UUIDv7 (app_uuid)
    drive_file_id    TEXT UNIQUE,                   -- Obrigatório para mapear removed=true em changes.list
    relative_path    TEXT NOT NULL UNIQUE,          -- Ex.: "Notas/ideias.md"
    filename         TEXT NOT NULL,
    extension        TEXT NOT NULL,                 -- Lowercase sem ponto: "md", "pdf", "xlsx"
    mime_type        TEXT NOT NULL,
    size_bytes       INTEGER NOT NULL,
    local_sha256     TEXT NOT NULL,
    base_sha256      TEXT,                          -- Último hash confirmado sincronizado
    base_rev_id      TEXT,                          -- Último headRevisionId conhecido no Drive
    remote_sha256    TEXT,
    local_mtime_utc  INTEGER NOT NULL,
    remote_mtime_utc INTEGER,
    is_downloaded    INTEGER NOT NULL DEFAULT 1,    -- 0 = apenas metadado + índice FTS5 local
    is_deleted       INTEGER NOT NULL DEFAULT 0,    -- Tombstone (retido 90 dias antes de GC)
    deleted_at_utc   INTEGER,
    sync_status      TEXT NOT NULL DEFAULT 'PENDING_UPLOAD'
                     CHECK (sync_status IN ('SYNCED', 'PENDING_UPLOAD', 'PENDING_DOWNLOAD', 'CONFLICT', 'ERROR'))
);

CREATE INDEX idx_files_drive_id ON files(drive_file_id);
CREATE INDEX idx_files_sync_status ON files(sync_status);

-- Índice Full-Text Search (SQLite FTS5) — APENAS Zona Pública
-- Atualizações SEMPRE executam DELETE WHERE file_id = ? seguido de INSERT na mesma transação
CREATE VIRTUAL TABLE files_fts USING fts5(
    file_id UNINDEXED,
    filename,
    relative_path,
    extracted_text,
    tokenize = 'unicode61 remove_diacritics 2'
);

-- Regras configuráveis de indexação por tipo de arquivo
CREATE TABLE indexing_rules (
    extension        TEXT PRIMARY KEY,              -- Ex.: "epub", "pdf", "xlsx", "md"
    enabled          INTEGER NOT NULL DEFAULT 1,    -- 1 = indexar conteúdo, 0 = apenas nome/caminho
    ocr_enabled      INTEGER NOT NULL DEFAULT 0     -- Para PDF escaneado (Fase 2)
);

-- Configurações globais
CREATE TABLE app_settings (
    key              TEXT PRIMARY KEY,
    value            TEXT NOT NULL
);
-- Chaves previstas:
-- 'indexing.mode'             = 'ALL' | 'ALLOWLIST' | 'DENYLIST'
-- 'indexing.schedule'         = 'IMMEDIATE' | 'DEVICE_IDLE'
-- 'indexing.require_charge'   = 'true' | 'false' (Android)
-- 'indexing.max_text_bytes'   = '2097152' (2 MiB padrão por arquivo)
-- 'vault.auto_lock_secs'      = '300'

-- Fila persistente de indexação (apenas Zona Pública)
CREATE TABLE index_queue (
    file_id          TEXT PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    content_sha256   TEXT NOT NULL,
    status           TEXT NOT NULL DEFAULT 'PENDING'
                     CHECK (status IN ('PENDING', 'INDEXING', 'INDEXED', 'SKIPPED_BY_RULE', 'FAILED')),
    is_truncated     INTEGER NOT NULL DEFAULT 0,    -- 1 = atingiu teto de texto extraído
    extract_source   TEXT NOT NULL DEFAULT 'native' CHECK (extract_source IN ('native', 'ocr')),
    attempts         INTEGER NOT NULL DEFAULT 0,
    last_error       TEXT,
    updated_at_utc   INTEGER NOT NULL
);

-- Progresso de leitura — APENAS Zona Pública (Last-Write-Wins por timestamp UTC)
CREATE TABLE reading_progress (
    file_id          TEXT PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    position_ref     TEXT NOT NULL,                 -- EPUB CFI, página PDF ou linha Markdown
    percent          REAL NOT NULL DEFAULT 0.0,
    updated_at_utc   INTEGER NOT NULL,
    device_id        TEXT NOT NULL
);

-- Registro de conflitos pendentes de resolução manual (Zona Pública)
CREATE TABLE conflicts (
    id               TEXT PRIMARY KEY,
    original_file_id TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    conflict_file_id TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    conflict_type    TEXT NOT NULL CHECK (conflict_type IN ('EDIT_VS_EDIT', 'EDIT_VS_DELETE')),
    detected_at_utc  INTEGER NOT NULL,
    resolved         INTEGER NOT NULL DEFAULT 0
);

-- Controle de sincronização incremental (Google Drive changes.list)
CREATE TABLE sync_cursors (
    provider         TEXT PRIMARY KEY,
    start_page_token TEXT,
    last_sync_utc    INTEGER,
    last_gc_utc      INTEGER
);

-- Sessões de abertura externa — EXCLUSIVAMENTE Zona Pública (Cofre nunca entra aqui)
CREATE TABLE external_open_sessions (
    file_id          TEXT PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    pre_open_sha256  TEXT NOT NULL,
    opened_at_utc    INTEGER NOT NULL
);
```

---

## 5. Formatos, Extração de Texto e Indexação Ociosa

### Matriz de Formatos e Comportamento (100% Open Source)

| Formato | Ação ao Abrir | Extrator de Conteúdo (Rust) | Observações Técnicas |
| :--- | :--- | :--- | :--- |
| **Markdown (`.md`) / TXT** | Editor nativo (CodeMirror 6) | Leitura UTF-8 direta | Indexação instantânea (< 5 ms). |
| **EPUB (`.epub`)** | Leitor nativo (`foliate-js`) | `zip` + `quick-xml` (leitura do `OPF` spine + strip XHTML) | Facilmente excluível via `indexing_rules` se o usuário não quiser indexar livros. |
| **PDF com texto (`.pdf`)** | Leitor nativo (`PDF.js`) | `pdfium-render` (Apache 2.0 / BSD-3, binário nativo Linux/Android) | Extrator único de alta fidelidade para fontes CID/CMap complexas (sem fallback frágil). |
| **PDF escaneado** | Leitor nativo (`PDF.js`) | **Fase 2 (100% OSS):** **Tesseract OCR** (Apache 2.0) via lib nativa no Linux e NDK/JNI no Android, com modelos `tessdata_fast` baixados sob demanda via HTTPS com validação de SHA-256 embutido | Detectado quando extração nativa retorna `< 20` chars/página. Só executa se `ocr_enabled = 1`; resultado salvo no mesmo `.meta/index_cache/` (`extract_source = 'ocr'`). |
| **Planilhas (`.xlsx`, `.ods`, `.csv`)** | App externo (`FileProvider` / `xdg-open`) | `calamine` (pure Rust para XLSX/XLS/ODS) + `csv` | Extrai nomes das abas e valores de células preenchidas em streaming. |
| **Documentos (`.docx`, `.odt`)** | App externo (`FileProvider` / `xdg-open`) | `zip` + `quick-xml` (`word/document.xml` e `content.xml`) | Pure Rust, sem dependência de LibreOffice. |

### Regras de Indexação, FTS5 e Proteção de Memória
1. **Modos de Filtro Configuráveis:**
   - `ALL`: indexa todo arquivo cujo formato possua extrator suportado; extensões desconhecidas/binárias entram no `files_fts` apenas por `filename` e `relative_path` (`extracted_text = ''`).
   - `ALLOWLIST` ou `DENYLIST`: consulta `indexing_rules(extension)`. Itens ignorados recebem `SKIPPED_BY_RULE`, continuam pesquisáveis por nome/caminho e têm seu `extracted_text` limpo.
2. **Atualização Atômica do FTS5:** toda atualização de índice ocorre em uma única transação curta SQLite:
   ```sql
   DELETE FROM files_fts WHERE file_id = ?1;
   INSERT INTO files_fts (file_id, filename, relative_path, extracted_text) VALUES (?1, ?2, ?3, ?4);
   ```
   A extração pesada do arquivo acontece **fora** de qualquer transação SQLite para nunca bloquear leituras/escritas da UI.
3. **Teto de Memória e Transparência na UX:** extração em streaming com teto padrão de **2 MiB de texto puro por arquivo** (configurável). Quando atingido, grava `is_truncated = 1` em `index_queue` e exibe selo discreto *"Índice parcial"* nos detalhes do item.
4. **Cache Leve na Nuvem:** após extrair no dispositivo de origem, comprime o texto em `.meta/index_cache/<file_uuid>_<sha256_16>.txt.zst` (Zstandard nível 6). Os outros dispositivos baixam apenas esse `.txt.zst` e alimentam seu `files_fts` local sem baixar o arquivo original nem gastar CPU no celular.

### Execução Ociosa (Headless no Android e Processo Filho no Linux)
- **Android (`WorkManager` + `core-headless-ffi`):**
  - Quando o usuário escolhe `indexing.schedule = DEVICE_IDLE`, o plugin Kotlin agenda um `OneTimeWorkRequest` com `Constraints.Builder().setRequiresDeviceIdle(true)` (e `setRequiresCharging(true)` opcional).
  - Como o `WorkManager` pode acordar o processo **sem Activity nem WebView do Tauri**, o Kotlin chama diretamente a biblioteca nativa **`core-headless-ffi`** (exposta via UniFFI/JNI), passando apenas `db_path` e `data_dir`. Essa camada instancia `storage-db` + `extractors` + `indexer` diretamente, sem tocar em `tauri::AppHandle`.
  - Se o Android acionar `onStopped()`, um `AtomicBool` compartilhado interrompe o extrator entre páginas/abas com segurança e mantém o item em `PENDING`.
  - **Mitigação de OEMs agressivos (MIUI/HyperOS/OneUI):** como a janela de *Device Idle* pode demorar a disparar em algumas ROMs, a barra de status exibe a contagem de itens pendentes com botão manual **"Indexar fila agora"**.
- **Linux (Subprocesso Isolado):**
  - Para não degradar a responsividade da UI com `nice`/`ionice` no processo principal, a indexação ociosa executa em um **binário worker filho isolado** (`biblioteca-indexer-worker`) lançado com `nice +19` e `ionice -c 3`.
  - Detecção de ociosidade usa cadeia de fallback: protocolo Wayland `ext-idle-notify-v1` → D-Bus `org.freedesktop.ScreenSaver` → carga de CPU abaixo de 15% por 3 minutos.

---

## 6. Motor de Sincronização, Conflitos, Edição Externa e GC

### Abstração de Provedor (`trait SyncProvider`)
```rust
#[async_trait]
pub trait SyncProvider: Send + Sync {
    async fn ensure_root_layout(&self) -> Result<RootLayout>;
    async fn fetch_changes(&self, cursor: Option<&str>) -> Result<ChangeBatch>;
    async fn upload_file(&self, req: UploadRequest) -> Result<RemoteFileMeta>;
    async fn list_revisions(&self, remote_id: &str) -> Result<Vec<RemoteRevision>>;
    async fn download_revision(&self, remote_id: &str, rev_id: &str, dest: &Path) -> Result<()>;
    async fn download_file(&self, remote_id: &str, dest_path: &Path) -> Result<()>;
    async fn trash_file(&self, remote_id: &str) -> Result<()>;
}
```

### Autenticação Google Drive (OAuth 2.0 + PKCE)
- **Android:** Chrome Custom Tabs + PKCE (`S256`) + redirect via App Link/custom scheme. O `refresh_token` é cifrado com chave AES-256-GCM hardware-backed no **Android Keystore** (`KeyGenParameterSpec`) e salvo em **Jetpack DataStore** (substituindo o deprecado `EncryptedSharedPreferences`).
- **Linux:** navegador padrão + servidor loopback efêmero em `http://127.0.0.1:<porta>` + PKCE; `refresh_token` salvo via crate `keyring` (Secret Service / KWallet).
- **Resiliência:** uploads > 5 MiB usam **Resumable Upload** da Drive API v3; erros HTTP `429`/`5xx` aplicam backoff exponencial com jitter.

### Algoritmo de Sincronização, Proteção TOCTOU e Conflitos (Zona Pública)
1. **Pull Incremental (`changes.list`):** busca mudanças desde `start_page_token`. Quando `removed: true` (onde a API não devolve `appProperties`), resolve o item localmente pela coluna indexada `files.drive_file_id`.
2. **Detecção 3-Way Determinística:**
   - **Só mudou remoto (`local_sha256 == base_sha256`):** baixa nova versão (ou atualiza apenas metadado/cache `.txt.zst` se `is_downloaded == 0`).
   - **Só mudou local (`remote_sha256 == base_sha256`):** faz upload e atualiza `base_sha256` e `base_rev_id`.
   - **Edit-vs-Edit (`local != base && remote != base && local != remote`):** regra **determinística única**:
     1. A **versão remota** é mantida no caminho e `app_uuid` originais.
     2. A **versão local** é salva como novo arquivo `nome (conflito-<device_short>-<YYYYMMDD-HHMMSS>-<rand4>).ext` com um **novo `app_uuid` (UUIDv7)**, sobe ao Drive e é registrada em `conflicts (conflict_type = 'EDIT_VS_EDIT')`.
   - **Edit-vs-Delete (edição local vs exclusão remota, ou vice-versa):** **edição sempre vence exclusão**. A versão editada é preservada/ressuscitada como arquivo de conflito (`nome (conflito-edit-vs-delete-...`) com novo `app_uuid` e registrada em `conflicts (conflict_type = 'EDIT_VS_DELETE')`.
3. **Mitigação de Race Condition TOCTOU no Upload:** como a Drive API v3 não possui `If-Match` atômico em `files.update`, imediatamente após o upload o cliente consulta `list_revisions(remote_id)`: se a revisão imediatamente anterior à recém-enviada tiver `rev_id != base_rev_id` (outro dispositivo subiu uma edição concorrente no mesmo instante), o cliente baixa essa revisão anterior via `download_revision()` e a materializa como cópia de conflito com novo `app_uuid`. *Ressalva operacional:* no Google Drive, revisões muito próximas podem ocasionalmente ser consolidadas pelo servidor; portanto essa checagem reduz drasticamente a janela TOCTOU, mas não equivale a um CAS forte em nível de protocolo (para `.md` críticos, pode-se ativar `keepRevisionForever` na revisão anterior).
4. **Progresso de Leitura (Zona Pública):** cada aparelho grava apenas `.meta/reading_state/<device_id>.json`. No pull, mescla todos os arquivos aplicando *last-write-wins* por `updated_at_utc` (desempate por `device_id`).

### Fluxo de Edição Externa (Planilhas, DOCX e ODT)
- **Linux (Pacote nativo / AppImage recomendado):** registra `pre_open_sha256` em `external_open_sessions`, abre via `xdg-open` e monitora alterações com `notify` (`inotify`). *Nota sobre Flatpak:* o `DocumentPortal` pode impedir gravação de volta no caminho interno; por isso o app também oferece o fallback manual descrito abaixo.
- **Android:** abre via `FileProvider` com `FLAG_GRANT_READ_URI_PERMISSION | FLAG_GRANT_WRITE_URI_PERMISSION` e recalcula o hash no `onResume`. Para editores Android que salvam em cópia separada, o card de arquivos recentes exibe o botão **"Substituir por versão editada"** (via Storage Access Framework).

### Política de Garbage Collection (GC)
Executada periodicamente (a cada 7 dias, controlada por `sync_cursors.last_gc_utc`):
- **Cache de índice (`.meta/index_cache/`):** ao enviar um novo `.txt.zst` para um `file_uuid`, envia o cache anterior para a lixeira; o GC remove caches órfãos sem `file_uuid` ativo.
- **Tombstones (`is_deleted = 1`):** mantidos por **90 dias** para propagação a aparelhos offline; após 90 dias são purgados. Um dispositivo que ficar > 90 dias sem sincronizar dispara reconciliação completa de listagem em vez de depender apenas do cursor incremental.
- **Blobs do Cofre (`vault/blobs/`):** detalhado na Seção 7 (período de carência conservador de 30 dias).

---

## 7. Segurança e Criptografia do Cofre (Vault)

### Modelo Criptográfico Endurecido
1. **Derivação de Chave (KDF) e Cabeçalho Autenticado (`vault_header.json`):**
   - A senha-mestra deriva a `KEK` (256 bits) via **Argon2id** (`m = 65536 KiB`, `t = 3`, `p = 1`, salt aleatório de 16 bytes).
   - O `vault_header.json` contém `format_version`, `header_version` (monotônico), `salt`, parâmetros `m, t, p`, a **`DEK` (256 bits) cifrada com a `KEK`** e uma **segunda cópia da `DEK` cifrada com a Recovery Key** (256 bits gerada na criação do Cofre e exibida em formato legível para backup offline do usuário).
   - **Proteção contra adulteração e DoS:** os campos `format_version || header_version || salt || m || t || p` em codificação canônica entram como **AAD** ao cifrar a `DEK`. O parser rejeita headers com parâmetros abusivos (`m > 262144 KiB`, `t > 10` ou `p > 4`).
   - **Troca de senha-mestra:** re-criptografa apenas o envelope da `DEK` incrementando `header_version` (em conflito de `vault_header.json`, o usuário pode destrancar com a senha nova ou antiga/Recovery Key). **Aviso explícito na UX:** trocar a senha-mestra não rotaciona a `DEK`; para invalidar eventual comprometimento prévio, o app oferece a ação explícita *"Re-criptografar Cofre (Rotacionar DEK)"*.
   - **Redundância do Header:** uma cópia local do último `vault_header.json` validado é mantida no dispositivo para recuperação caso o arquivo no Drive seja corrompido ou apagado acidentalmente.

2. **Separação Estrita de Domínio de Chaves (BLAKE3 KDF):**
   - `file_key    = BLAKE3::derive_key("biblioteca-vault-blob-v1",    DEK || blob_uuid_16B)`
   - `catalog_key = BLAKE3::derive_key("biblioteca-vault-catalog-v1", DEK)`
   - `reading_key = BLAKE3::derive_key("biblioteca-vault-reading-v1", DEK)`

3. **Blobs Imutáveis em Streaming (XChaCha20-Poly1305 Chunked + Padding):**
   - **Imutabilidade obrigatória:** toda criação ou edição de arquivo no Cofre gera um **novo `blob_uuid` (UUIDv7)** e um novo `nonce_base` aleatório de 24 bytes (CSPRNG), eliminando estruturalmente qualquer possibilidade de reuso de `(file_key, nonce)`.
   - **Formato binário canônico do blob:**
     - **Cabeçalho fixo (44 bytes):** `magic ("BVLT", 4B) || format_version (u16 LE, 2B) || chunk_size (u32 LE, 4B = 65536) || padding_len (u16 LE, 2B) || nonce_base (24B) || reserved (8B)`.
     - **Padding de tamanho:** o último chunk é preenchido com bytes zero até múltiplo de **4 KiB** (com `padding_len` autenticado diretamente no AAD do chunk), reduzindo fingerprinting por tamanho exato no Google Drive.
     - **Nonce por chunk:** `nonce_base XOR (chunk_index_u64_le em 24B)`.
     - **AAD canônico por chunk (33 bytes fixos):** `format_version (u16 LE, 2B) || blob_uuid (16B raw) || chunk_index (u64 LE, 8B) || is_final (u8, 1B) || plaintext_len (u32 LE, 4B) || padding_len (u16 LE, 2B)` (`u32` evita overflow em chunks cheios de 65536 bytes).

### Catálogo, Conflitos, Progresso de Leitura e GC do Cofre
- **Catálogo particionado (`vault/catalog/<device_id>.vcat.enc`):** cifrado com `catalog_key` (novo nonce aleatório a cada gravação). Cada entrada registra `entry_uuid`, `logical_path`, `blob_uuid`, `parent_blob_uuid`, `modified_hlc` (Hybrid Logical Clock) e `is_deleted`.
- **Algoritmo determinístico de merge e conflitos no Cofre:** ao desbloquear, o núcleo Rust decifra todos os `.vcat.enc` em RAM e mescla por `entry_uuid`:
  - Se houver divergência de `blob_uuid` sem relação de ancestralidade (`parent_blob_uuid`), mantém o registro de maior `modified_hlc` no caminho original e cria uma nova entrada de conflito `nome (conflito-<device_short>-<YYYYMMDD-HHMMSS>-<rand4>).ext` apontando para o outro `blob_uuid`.
  - Em **Edit-vs-Delete**, a edição prevalece e ressuscita o item como conflito.
- **Progresso de leitura do Cofre (`vault/reading/<device_id>.vread.enc`):** salvo separadamente e cifrado com `reading_key`, evitando re-criptografar o catálogo inteiro a cada virada de página.
- **GC de blobs do Cofre:** um `blob_uuid` que deixa de ser referenciado em todos os `.vcat.enc` conhecidos tem seu timestamp `orphan_since_utc` persistido dentro do próprio `.vcat.enc` local (cifrado com `catalog_key`, nunca em `library.db`) e permanece em quarentena por **30 dias** antes de ser movido para a lixeira do Drive (protegendo dispositivos offline antigos).

### Higiene de Memória, Logs e Abertura Externa no Cofre
- **Zeroize em RAM:** chaves (`KEK`, `DEK`, subchaves) e o catálogo descriptografado implementam `ZeroizeOnDrop` e são zerados ao trancar o Cofre ou após timeout de inatividade (padrão: 5 min).
- **Android `FLAG_SECURE`:** ativado automaticamente pelo plugin Kotlin enquanto o Cofre estiver aberto.
- **Logs seguros:** a camada `tracing` possui filtro obrigatório que proíbe gravar nomes de arquivos, caminhos ou conteúdos do Cofre em logs de diagnóstico em qualquer nível.
- **Abertura externa de item do Cofre (Planilhas/DOCX/ODT):**
  - Desativada por padrão e restrita a **modo somente leitura** (`FLAG_GRANT_READ_URI_PERMISSION`, sem permissão de escrita) mediante **modal de aviso obrigatório** informando que uma cópia temporária será criada para o app externo. Caso o usuário edite e salve fora, a atualização no Cofre ocorre explicitamente por re-importação manual (gerando um novo `blob_uuid`).
  - Extrai exclusivamente para `<app_cache>/vault_tmp/` (rastreamento mantido **apenas em RAM**, nunca em `library.db`).
  - A limpeza de `<app_cache>/vault_tmp/` ocorre quando o usuário fecha a sessão explicitamente, ao trancar o Cofre (inclusive timeout de inatividade) e **incondicionalmente na inicialização seguinte** (evitando apagar o arquivo prematuramente em *split-screen* no Android e garantindo limpeza *crash-safe*).
  - **Risco residual documentado ao usuário:** em armazenamento flash NAND (eMMC/UFS no Android e SSDs NVMe com *wear leveling*), a exclusão ou sobrescrita de arquivos temporários não garante apagamento físico imediato nos blocos da controladora; por isso a abertura externa de arquivos do Cofre é desativada por padrão e exige confirmação explícita.

---

## 8. Estrutura do Repositório (Monorepo)

```text
biblioteca-app/
├── Cargo.toml                         # Cargo Workspace
├── crates/
│   ├── core-domain/                   # Entidades, HLC, regras de conflito e tipos compartilhados
│   ├── storage-db/                    # SQLite WAL + FTS5 (exclusivo Zona Pública), migrations
│   ├── vault-crypto/                  # Argon2id, KEK/DEK + Recovery Key, XChaCha20-Poly1305 chunked, zeroize
│   ├── extractors/                    # Parsers MD, EPUB, PDF (pdfium), DOCX, ODT, XLSX, ODS, CSV + Tesseract
│   ├── indexer/                       # Fila, regras por extensão, Zstd cache, truncamento seguro
│   ├── sync-engine/                   # trait SyncProvider, 3-way diff, TOCTOU guard, conflitos, GC
│   ├── gdrive-provider/               # Google Drive API v3 (drive.file, changes.list, resumable upload)
│   └── core-headless-ffi/             # Entrypoint UniFFI/JNI (Android WorkManager) e binário worker Linux
├── src-tauri/                         # Shell Tauri v2 (commands IPC, Channel binário, libfile://)
│   ├── tauri.conf.json
│   └── gen/android/                   # Projeto Android gerado pelo Tauri v2
├── plugins/
│   ├── tauri-plugin-oauth-gdrive/     # Rust + Kotlin (Custom Tabs + Keystore/AES-GCM) + Linux (Loopback + keyring)
│   ├── tauri-plugin-external-open/    # Rust + Kotlin (FileProvider + SAF fallback) + Linux (xdg-open + notify)
│   └── tauri-plugin-idle-indexer/     # Rust + Kotlin (WorkManager DeviceIdle + FFI) + Linux (worker nice/ionice)
├── frontend/                          # Svelte 5 + TypeScript + Vite
│   ├── src/lib/readers/               # CodeMirror 6 (MD), foliate-js (EPUB), PDF.js (RangeTransport IPC)
│   └── src/routes/                    # Biblioteca, Busca, Leitor/Editor, Cofre, Conflitos, Configurações
└── tests/                             # Testes de integração (MockSyncProvider, TOCTOU, invariantes de segurança)
```

---

## 9. Estratégia de Testes e Qualidade

1. **Testes Unitários em Rust (`cargo test`):**
   - `vault-crypto`: vetores de teste de encriptação/decriptação chunked com padding 4 KiB, rejeição de chunk adulterado/truncado/reordenado, rejeição de `vault_header.json` com AAD alterado ou parâmetros Argon2id acima do limite, troca de senha-mestra e recuperação via Recovery Key.
   - `extractors`: corpus de fixtures reais (`.md`, `.epub`, `.pdf` com fontes CID, `.docx`, `.odt`, `.xlsx`, `.ods`, `.csv`), acentuação em português e arquivos corrompidos.
   - `sync-engine`: `MockSyncProvider` determinístico simulando Edit-vs-Edit, Edit-vs-Delete, colisão TOCTOU no mesmo segundo, criação concorrente de pasta raiz `/BibliotecaApp/`, conflitos de `.vcat.enc` no Cofre e purga do GC.
2. **Testes de Invariante de Segurança (CI obrigatório):**
   - Insere segredos conhecidos (nome de arquivo + conteúdo) no Cofre, executa abertura externa, indexação e sync completos, e valida que nenhuma substring secreta aparece em `library.db`, `files_fts`, `.meta/index_cache/`, logs de execução ou nomes de arquivos remotos.
3. **Validação em Plataforma Real:**
   - **Linux:** build AppImage/nativo testando `xdg-open`, `inotify`, `libsecret` e worker filho `nice`/`ionice`.
   - **Android:** testes em aparelho/emulador cobrindo OAuth Custom Tabs, Keystore/DataStore, `PDFDataRangeTransport` em PDFs > 50 MB, `FileProvider` + fallback SAF, `WorkManager` headless via `adb shell cmd jobscheduler run` e `FLAG_SECURE`.

---

## 10. Roadmap de Desenvolvimento (Fases)

| Fase | Entregas Principais | Critério de Pronto |
| :--- | :--- | :--- |
| **Fase 1 — Núcleo Local & Busca (Linux)** | Workspace Rust, `storage-db` (SQLite WAL + FTS5), editor Markdown, leitores nativos EPUB/PDF (`PDFDataRangeTransport`), extratores (MD/EPUB/PDFium/DOCX/ODT/XLSX/ODS/CSV) e regras por extensão. | Importar biblioteca mista no Linux e buscar por conteúdo (insensível a acentos) em < 100 ms sem duplicatas no FTS5. |
| **Fase 2 — Sync Google Drive & Conflitos** | `gdrive-provider` (`drive.file`), eleição determinística de raiz, OAuth PKCE (Linux + Android Keystore), sync incremental (`changes.list`), proteção TOCTOU (`revisions.list`), cache `.txt.zst`, conflitos Edit-vs-Edit e Edit-vs-Delete. | Editar Markdown e ler EPUB no Linux e continuar no Android sem perda; colisões simultâneas preservam ambas as versões. |
| **Fase 3 — Mobile Headless, Edição Externa & GC** | `core-headless-ffi`, plugins Kotlin (`FileProvider` + SAF fallback + `WorkManager` `DeviceIdle` + botão manual), worker filho `nice`/`ionice` no Linux e política de GC (cache + tombstones). | Planilha editada externamente reindexa e sincroniza; fila ociosa roda headless no Android sem WebView ativo. |
| **Fase 4 — Cofre E2EE & OCR Open Source** | `vault-crypto` (Argon2id + KEK/DEK + Recovery Key + XChaCha20-Poly1305 chunked + padding 4 KiB), `.vcat.enc` com merge HLC, `.vread.enc`, `FLAG_SECURE`, limpeza crash-safe de `vault_tmp/` e módulo opcional Tesseract OCR. | Teste de invariante de segurança 100% aprovado (zero vazamento no `library.db`/FTS5/Drive/logs) e Recovery Key validada. |
