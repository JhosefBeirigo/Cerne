# Arquitetura de Software — Cerne: Biblioteca Pessoal Open Source (Linux e Android)

> **Versão do documento:** 3.5 (ajustes finais A1–A5 pré-Fase 0a). **Nome do produto:** Cerne. Todos os identificadores persistentes (pasta raiz do Drive, contextos BLAKE3, magics de formato, crates/binários) usam o prefixo `cerne` **desde o primeiro byte gravado** — alterá-los depois quebraria compatibilidade.
>
> **Princípio de revisão:** cada mecanismo complexo foi mantido apenas se a sua complexidade se paga. Foram **removidos do v1.0**: rotação de DEK (key-ring), protocolo `libfile`, catálogos segmentados, staging do Cofre em armazenamento protegido só pelo SO. Ver as decisões (ADRs) na Seção 12.

## 1. Visão Geral e Princípios Arquiteturais

Aplicativo **100% open source** (licença proposta **AGPLv3**, pendente — Seção 12), multiplataforma (**Linux** e **Android**), de **custo operacional recorrente zero (R$ 0)** — o projeto não mantém servidores; gastos opcionais fora da operação do app: domínio próprio para publicação OAuth (Seção 6), taxa única de registro na Google Play (US$ 25, se usada) e eventual auditoria criptográfica externa (Seção 12) — para unificar livros digitais, documentos, planilhas e textos próprios em Markdown, com busca por conteúdo e sincronização em nuvem.

### Princípios Inegociáveis
1. **Offline-First:** leitura, edição, organização e busca funcionam sem internet; a sincronização é assíncrona.
2. **BYOC (Bring Your Own Cloud):** cada usuário usa o próprio **Google Drive** com o escopo não-restrito **`drive.file`** (evita a auditoria paga CASA Tier 2). O isolamento do `drive.file` é **por projeto Google Cloud (app OAuth)** — todos os dispositivos de uma mesma biblioteca precisam usar o **mesmo projeto OAuth** (Seção 3).
3. **Separação Estrita de Zonas (Público vs. Cofre):** o **Cofre** é E2EE, com nomes ofuscados, **zero indexação** e **zero metadados de seu conteúdo em `library.db`**.
4. **Conservadorismo contra Perda de Dados:** nenhum conflito sobrescreve trabalho silenciosamente; versões divergentes são preservadas.
5. **Núcleo Portável em Rust**, desacoplado de UI, compartilhado entre Linux, Android (**Tauri v2**) e processos de indexação isolados.
6. **Conteúdo é não-confiável:** EPUB/PDF/Office são entrada hostil. Defesas **realistas e declaradas**: sanitização, CSP em camadas, limites de descompressão/memória e **isolamento de processo** do parser nativo (pdfium) — no Android, *isolated process* sem acesso a arquivos, banco, rede ou Keystore — sem alegar sandbox onde ele não existe.
7. **Privacidade de metadados:** o Cofre não compartilha identificadores nem estado com a Zona Pública; limitações residuais são documentadas (Seção 7.10).

### Plataformas-alvo
`minSdkVersion = 26` (Keystore AES-GCM, `IME_FLAG_NO_PERSONALIZED_LEARNING`, `setRequiresDeviceIdle`), `targetSdkVersion` = o exigido pelas lojas no ano corrente (revisado anualmente), **NDK r28+** (alinhamento de 16 KB por padrão; se for necessário usar r27, passar `-Wl,-z,max-page-size=16384`/`ANDROID_SUPPORT_FLEXIBLE_PAGE_SIZES=ON` e **verificar todas as `.so` do APK final**, não apenas o pdfium). Linux: x86_64/aarch64, WebKitGTK 4.1. A exigência de 16 KB aplica-se apenas às ABIs de **64 bits** (`arm64-v8a`, `x86_64`); `armeabi-v7a` (32 bits) mantém alinhamento de 4 KiB.

---

## 2. Arquitetura em Camadas, Processos e Componentes

```mermaid
flowchart TB
    subgraph MAIN["Processo principal (Tauri v2) — ÚNICO com acesso a library.db, tokens e DEK"]
        subgraph UI["Frontend Web (Svelte 5 + TS + Vite)"]
            MD["Editor Markdown (CodeMirror 6)"]
            READER["Leitores: foliate-js (EPUB sanitizado) / PDF.js"]
            SEARCH_UI["Busca Global"]
            VAULT_UI["Cofre e Conflitos"]
        end
        IPC["Ponte Tauri v2: commands + Response raw + Channel de progresso"]
        subgraph CORE["Núcleo Rust"]
            DOM["core-domain (entidades, HLC, regras de conflito, erros)"]
            DB["storage-db (SQLite bundled WAL + FTS5)"]
            IDX["indexer (fila atômica, orquestração, cache .zst)"]
            SYNC["sync-engine (outbox, folders, changes, guarda pós-upload, GC)"]
            GDRV["gdrive-provider"]
            VAULT["vault-crypto (Argon2id, XChaCha20-Poly1305, contêiner)"]
        end
    end
    subgraph EXTP["Processo de extração isolado — sem DB, sem rede, sem segredos, sem acesso a arquivos além do fd recebido"]
        RT["extractor-runtime (init idempotente, Pdfium singleton)"]
        EXT["extractors + epub-sanitize + limites anti-bomba"]
        FFI["core-headless-ffi (JNI, Android) / cerne-indexer-worker (Linux)"]
    end
    NATIVE["Adaptadores nativos: Android (Custom Tabs, Keystore, FileProvider, WorkManager, vault-guard) / Linux (loopback OAuth, libsecret, xdg-open, inotify)"]
    CLOUD["Google Drive do usuário (drive.file)"]
    UI <--> IPC --> CORE
    GDRV <--> CLOUD
    CORE <--> NATIVE
    IDX -- "fd somente-leitura + limites" --> FFI
    FFI -- "texto extraído (pipe PFD / socketpair)" --> IDX
    FFI --> RT --> EXT
```

### Modelo de Processos (fronteira de segurança)
- **Processo principal:** UI, sync, OAuth (tokens), Cofre (DEK em RAM quando destrancado) e **único processo que abre `library.db`** (o processo de extração **não** acessa o banco). Orquestra a indexação: faz o *claim* atômico na fila, abre o arquivo **somente-leitura**, entrega o **file descriptor** ao extrator, recebe o texto e grava `files_fts`/`index_queue`. **Nunca carrega `pdfium`, `zip`, `quick-xml`, `lightningcss` nem parseia EPUB/PDF/Office de terceiros** — toda abertura/leitura de arquivo potencialmente hostil (inclusive capítulos EPUB e sanitização XHTML/CSS) ocorre no processo isolado. Por ser o único escritor do banco, migrações e `VACUUM INTO` não disputam o arquivo com outro processo.
- **Processo de extração isolado (ADR-2):** executa **toda** extração (MD, EPUB, PDF, Office, CSV) e só recebe *fd + extensão + limites*; devolve texto.
  - **Android (sandbox real):** `ExtractorService` com **`android:isolatedProcess="true"`**, `exported="false"`, vinculado (`bindService`) pelo `Worker` do `WorkManager` (que roda no processo principal, em modo headless, sem WebView) e pela UI. Um *isolated process* **não tem acesso a `filesDir`, DataStore, Keystore, banco, rede nem permissões** do app; recebe apenas um `ParcelFileDescriptor` somente-leitura. As bibliotecas nativas (pdfium, extratores) são carregadas via JNI nesse serviço. **Retorno de texto:** obrigatoriamente via **`ParcelFileDescriptor.createPipe()`** (nunca payload inline em Binder, que tem teto de **1 MiB** e lançaria `TransactionTooLargeException` para `max_text_bytes = 2 MiB`). O processo principal **drena a ponta de leitura concorrentemente em thread/task dedicada *antes* de iniciar a extração** (fechando sua ponta de escrita logo após enviá-la ao serviço, evitando deadlock no buffer de 64 KiB do pipe). A truncagem ocorre no **último limite de codepoint UTF-8 válido** (`valid_up_to()` quando o erro for sequência incompleta no final), nunca cortando um caractere multibyte ao meio. **Guarda de processo (API 26+):** `Application.getProcessName()` só existe na **API 28+**; usa-se um helper (`Build.VERSION.SDK_INT >= 28` → `Application.getProcessName()`, fallback por reflexão em `ActivityThread.currentProcessName()`) e **desabilita-se a inicialização automática do WorkManager** via `tools:node="remove"` no `<meta-data>` dentro de `androidx.startup.InitializationProvider` (inicialização manual apenas no processo principal). **Watchdog e término:** o processo principal não tem permissão para `Process.killProcess()` em um `isolatedProcess` (UID distinto → `EPERM`); o processo principal **não consegue** ler `/proc/<isolated_pid>/statm` nem usar `ActivityManager.getProcessMemoryInfo()` em UID isolado (`API 29+`); portanto o `ExtractorService` faz **auto-monitoramento *best-effort*** de `/proc/self/statm` entre páginas/eventos XML, e o processo principal impõe o timeout de *wall-clock* (60 s), solicita término cooperativo (`myPid()` via Binder), chama `unbindService()` e, em **API 29+**, vincula cada job após falha usando **`bindIsolatedService` com `instanceName` único** (aceitando o LMK/OOM killer do Android como barreira final de memória naquele UID isolado) (forçando processo novo mesmo se o anterior travar em syscall no pdfium); em API 26–28, registra `IBinder.DeathRecipient` e aplica backoff antes de revincular.
  - **Linux:** binário `cerne-indexer-worker`, filho do processo principal, comunicando-se por `socketpair`/pipes herdados. **Hardening desde a Fase 1** (é pequeno e é a única barreira): `PR_SET_NO_NEW_PRIVS`; o **Spike S2** escolhe uma das duas configurações não-contraditórias após o carregamento de `libpdfium.so`: **(a)** *zero `openat` pós-init* (usando `getrandom`), permitindo `seccomp` em *allowlist* fechando `openat`/`openat2`; ou **(b)** manter `openat` **somente sob Landlock** (kernel ≥ 5.13, allowlist restrita a leituras estáticas estritamente necessárias, ex.: `/proc/self/*`, fontes do sistema, e **nenhum** diretório do usuário — só fds herdados). Em ambos os casos o `seccomp` em *allowlist* fecha `sendmsg`/`sendmmsg`, `memfd_create`, `keyctl`, `bpf`, `userfaultfd`, `io_uring_*`, `socket`/`connect`, `execve*` e `ptrace`. Sem Landlock, tenta-se `unshare(CLONE_NEWNET|CLONE_NEWUSER|CLONE_NEWNS)` + `tmpfs` vazio + `pivot_root` como *fallback* — reconhecendo que em Ubuntu 24.04+ (`kernel.apparmor_restrict_unprivileged_userns = 1`), Debian endurecido e Flatpak ele pode falhar com `EPERM`, caso em que não há isolamento de FS e o app exibe o nível de isolamento ativo. A ponta de leitura do pipe é drenada concorrentemente (evita deadlock > 64 KiB) e truncada no último codepoint UTF-8 válido; a ponta de escrita do pipe de morte do pai usa **`O_CLOEXEC`**. **Memória:** **não** se usa `RLIMIT_AS` (o PartitionAlloc do PDFium reserva muito espaço de endereçamento virtual e abortaria com pouca RAM real); usa-se **cgroup v2 `memory.max` + `MemorySwapMax=0`** (`systemd-run --user --scope -p MemoryMax=1500M -p MemorySwapMax=0`; validar preservação dos fds herdados no Spike S2, com *fallback* em distros sem systemd/D-Bus) quando disponível, senão **watchdog de RSS** (`/proc/<pid>/statm`, encerra o worker > 1,5 GiB); **watchdog de *wall-clock* (60 s/job) + delta de `utime+stime` em `/proc/<pid>/stat`** (não `RLIMIT_CPU`, que é cumulativo por processo e mataria um worker persistente após vários PDFs); o VA real do `libpdfium.so` é medido no Spike S1. `nice +19` e `ionice -c 3` (este último ignorado por schedulers NVMe `none`/`mq-deadline`). Morte do pai por **EOF no pipe** (não `PR_SET_PDEATHSIG`, atrelado à *thread* criadora).
- **Endurecimento do processo principal (todas as plataformas Linux, builds release, desde a inicialização):** `prctl(PR_SET_DUMPABLE, 0)` e `RLIMIT_CORE = 0` — protege tokens OAuth e a senha digitada contra `ptrace`/`/proc/<pid>/mem` de processos do mesmo UID (builds de depuração ficam isentos).
- **Protocolo interativo de EPUB (resolve leitura + sanitização no processo isolado sem entregar a `DEK`):** para leitura de EPUB (Público **e** Cofre), o processo isolado expõe sessão multiplexada sobre `socketpair` (Linux) / par de pipes `ParcelFileDescriptor` (Android): `open_epub(handle)`, `list_zip_entries()`, `read_sanitized_entry(entry_name)`. Para EPUBs do **Cofre**, o processo principal serve a **RPC reversa `read_plaintext_range(offset, len)`** (decifrando somente os chunks de 64 KiB necessários com a `DEK` e mantendo LRU limitado em RAM — **a `DEK` nunca cruza o IPC** e o plaintext completo nunca toca o disco). Crash de um PDF concorrente reinicia o worker sem corromper o Cofre (a UI reabre o capítulo atual). Validado no **Spike S4**.
- **Quando a indexação roda:** enquanto o app principal estiver vivo (no Android, também em execução headless pelo `WorkManager`); no Linux v1, com o app fechado, nada é indexado.
- **Limite honesto:** no Android, o isolamento é real (`isolatedProcess`); no Linux depende de Landlock/seccomp e do nível do kernel; em ambos, o extrator não alcança tokens, DEK nem o banco.

### Decisões de Frontend, Ponte IPC e Segurança do WebView
- **Sem protocolo customizado `libfile`.** O Tauri v2 expõe esquemas customizados como `http://<esquema>.localhost` no Android (cross-origin em relação a `http://tauri.localhost`), o que quebraria o acesso ao DOM do iframe do EPUB e exigiria CSP por plataforma. **Todo conteúdo binário (PDF, EPUB, imagens) trafega por IPC e é exposto ao leitor como `Blob`/`blob:` URL** (mesma origem do app, revogado ao fechar o leitor).
- **Transporte binário:** comandos retornam **`tauri::ipc::Response` raw** (chega como `ArrayBuffer`); **`Channel` é usado apenas para eventos de progresso** (importação/export), nunca com `Vec<u8>` (que serializaria como array JSON). Não há `Cache-Control` aplicável (não existem respostas HTTP de arquivo).
- **PDF (`PDF.js`):** `PDFDataRangeTransport` implementado com **um `invoke` por intervalo** (`read_range(file_id, begin, end) -> Response`); o `PDF.js` emite várias requisições concorrentes e `abort()` é implementado simplesmente **descartando o resultado** (a correlação é a própria promessa do `invoke`, sem framing). O Rust lê blocos internos alinhados de 256 KiB com cache LRU limitado (32 MiB no Android). O comprimento total é conhecido de antemão: arquivos públicos via `stat`; arquivos do Cofre via `content_len` no **primeiro** chunk (Seção 7.5). Configuração: `enableScripting: false`, `isEvalSupported: false`, worker empacotado localmente.
- **CSP do app (única, estrita):**
  `default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; font-src 'self' blob: data:; frame-src blob:; connect-src ipc: http://ipc.localhost https://ipc.localhost blob:; object-src 'none'; base-uri 'none'; form-action 'none'` (`blob:` permite `fetch(blobUrl)` interno do `foliate-js`/`PDF.js`, e `https://ipc.localhost` cobre `useHttpsScheme: true`; validar no Spike S3/S4).
  `script-src` **sem `'unsafe-inline'`** é a defesa chave: documentos `blob:` **herdam a CSP do criador**, logo scripts inline e handlers `on*` não executam dentro do iframe do livro.
- **EPUB (conteúdo hostil) — defesa em camadas, sem depender de uma só:**
  1. **Sanitização em Rust (`epub-sanitize`) por *allowlist* sobre XML bem-formado:** o XHTML é parseado com **`quick-xml`** (modo XML estrito com *namespaces*; entidades HTML/XHTML numéricas e nomeadas legadas (`&nbsp;`, `&mdash;`, `&ldquo;`, `&ccedil;`, `&atilde;` etc.) são expandidas **tanto no evento `GeneralRef` quanto na decodificação de valores de atributos** antes de validar URLs/esquemas (evita bypass `href="&#106;avascript:..."`; nunca pré-substituição textual; limite estrito e zero DTD dinâmica); `<a href>` aceita apenas `https:`, `http:`, `mailto:` e `#fragment` (bloqueia `tauri:`, `ipc:`, `file:`, `blob:` e `target="_top/_parent"`); capítulo ainda não bem-formado é rejeitado e exibido como texto simples) e **re-serializado** apenas com elementos, atributos e namespaces de uma *allowlist* (sem `script`, `iframe`, `object`, `embed`, `form`, `base`, `meta http-equiv=refresh`, `on*`, `javascript:`; SVG inline sem `script`/`foreignObject`/referências externas — SVG referenciado entra só via `<img>`). **Todo CSS** (blocos `<style>`, atributos `style=""` e arquivos `.css`) passa por um parser dedicado (**`lightningcss`/`cssparser`**, com *allowlist* de propriedades e funções; `@import`, `url()` externos, `expression`, `behavior`, `-moz-binding` removidos; `url()` internos reescritos para `blob:`; `position: fixed/sticky` e `z-index` abusivo bloqueados para mitigar *UI redressing*; política *fail-closed* para at-rules/funções desconhecidas). O container do leitor aplica `overflow: hidden; contain: paint layout`. **Nenhuma regex** é usada para HTML/CSS (rewriter HTML5 como `lol_html` não é parser XHTML e não é usado).
  2. **CSP herdada** do app (acima) **e** `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src blob: data:; style-src 'unsafe-inline' blob:; font-src blob:; script-src 'none'">` injetado pelo sanitizador como **primeiro filho de `<head>`**, serializado de forma XML bem-formada (`<meta ... />`); capítulos EPUB 3 cujo documento raiz é `<svg>` (sem `<head>`) são encapsulados em XHTML mínimo ou renderizados via `<img>`. O posicionamento e a eficácia em `application/xhtml+xml` são validados no Spike S4 com corpus hostil.
  3. **`<iframe sandbox="allow-same-origin">` (sem `allow-scripts`) — condicional ao Spike S4:** o WebKitGTK tem limitação conhecida (WebKit bug 218086; documentada pelo próprio `foliate-js`) em que iframes *sandboxed* sem `allow-scripts` impedem *listeners* do pai (cliques/seleção/paginação). **O Spike S4 testa Linux (WebKitGTK) e Android (WebView).** Se falhar no Linux (ou se `<meta>` CSP não for aplicada em `application/xhtml+xml` no WebKitGTK), o **Spike S4** decide entre: (a) serializar o capítulo sanitizado como **HTML5** (onde `<meta>` CSP é garantida), ou (b) renderizar em **iframe com origem opaca** (`sandbox` sem `allow-same-origin`) via `postMessage` mínimo (sem acesso a `window.parent.__TAURI_INTERNALS__`). **Nunca** se combina `allow-scripts` com `allow-same-origin` (anularia o sandbox).
  - `foliate-js` carrega os recursos pelo seu *loader* (`loadText`/`loadBlob`/`getSize`) implementado sobre o IPC. O contêiner do Cofre (Seção 7.5) e os arquivos públicos oferecem **leitura aleatória** (`Read + Seek`); um leitor ZIP em Rust lê o **diretório central** e decifra/lê **somente a entrada solicitada**, de modo que **nem o arquivo inteiro nem o plaintext completo ficam em RAM ou em disco** (EPUBs grandes de 100–200 MB funcionam em Android de 3 GiB; cada recurso vira um `Blob` pequeno, revogado ao sair do capítulo). Garantia do Cofre: **nenhum plaintext em disco** (o ciphertext pode ser armazenado em disco).
- **Cache e estado do WebView (política global, sem alternar por rota):** o app só carrega recursos locais, então **o cache em disco é desabilitado globalmente**: Android `setCacheMode(LOAD_NO_CACHE)`, `setAllowFileAccess(false)`, `setAllowContentAccess(false)`, `clearCache(true)` e limpeza de `localStorage/IndexedDB/cookies/FormData` **ao iniciar e ao trancar o Cofre**; Linux/WebKitGTK usa **`incognito: true`** em `WindowConfig` (`tauri.conf.json` / `.incognito(true)` no `WebviewWindowBuilder`). O Spike S5 valida se `tauri://localhost` funciona sob contexto efêmero no `wry`/WebKitGTK; **fallback se falhar:** contexto padrão com `WebsiteDataManager::clear()` no startup e ao trancar o Cofre + `CacheModel::DocumentViewer` + page cache desabilitado (documentando risco residual de escrita transitória em `~/.cache/`/`~/.local/share/`). **Nenhuma preferência não sensível** é salva em `localStorage`/`IndexedDB` (tudo fica em `app_settings`), pois a limpeza ao trancar o Cofre os apaga.
- **Teclado (Android):** `IME_FLAG_NO_PERSONALIZED_LEARNING` exige subclasse do WebView sobrescrevendo `onCreateInputConnection(EditorInfo)`. No Tauri v2 a view vem do crate `wry` (`RustWebView`); a alteração é feita por **patch versionado em `patches/android/`** (no template `gen/android/` e, se necessário, em fork pinado do `wry`), reaplicado por script e verificado em CI. É *best-effort* (teclados de terceiros podem ignorar); campos de senha usam `type=password`/`autocomplete=off`.
- **Backup do Android:** `android:allowBackup="false"` e `dataExtractionRules`/`fullBackupContent` excluindo **explicitamente `<cloud-backup>` e `<device-transfer>`** (no Android 12+ transferências D2D ignoram `allowBackup="false"` sem essa regra) para `filesDir`, DataStore, `library.db*`, `vault_state.enc`, `vault_staging/` e caches, definidos **no manifest do app** (com `tools:replace` se bibliotecas interferirem). Teste inspeciona o **manifest mesclado pós-Gradle**.
- **Erros e logs:** erros do IPC retornam **códigos opacos** ao frontend (nunca strings com caminho/nome); o `console` do frontend não registra payloads do Cofre.

---

## 3. Estrutura no Google Drive (`drive.file`)

```text
/Cerne/                                  (appProperties: app_role=library_root)
├── public/                              (Zona Pública; subpastas livres do usuário)
├── .meta/
│   ├── index_cache/<file_uuid>_<sha256_16>.txt.zst
│   └── reading_state/<device_id>.json   (campo "format_version")
└── vault/                               (Zona Cofre — E2EE, nunca indexada)
    ├── header/<header_version:020>_<rand8>.hdr     (headers imutáveis e versionados)
    ├── catalog/<cat_name_hex>.vcat.enc
    ├── reading/<read_name_hex>.vread.enc
    └── blobs/<blob_uuid>.enc            (blob_uuid = UUIDv4)
```

### Limitações do `drive.file`, Projeto OAuth e Isolamento
- **Por projeto Google Cloud:** os clientes *Desktop* e *Android* do **mesmo projeto** enxergam os mesmos arquivos. **Dispositivos de uma biblioteca precisam compartilhar o mesmo projeto OAuth.** Forks/usuários que usem outro projeto (Plano C, Seção 6) **não veem** bibliotecas criadas pelo app oficial e **não podem misturar** dispositivos entre projetos; a migração é por exportação/importação.
- **Visibilidade:** arquivos enviados/alterados pela UI web do Drive não são visíveis ao app; toda importação passa pelo app. O Google Picker **não** é usado (JS proprietário).
- **Eleição determinística de pastas estruturais e do usuário:** `ensure_root_layout()` aplica, a `Cerne`, `public`, `.meta`, `index_cache`, `reading_state`, `vault`, `header`, `catalog`, `reading`, `blobs` (todas com `appProperties.app_role=<role>`) e a subpastas irmãs duplicadas do usuário, a regra: vence a de **menor `createdTime` (desempate: menor `drive_file_id`)**; o conteúdo da perdedora é movido para a vencedora (idempotente e retomável) e a perdedora vai à lixeira. A reconciliação é **top-down (BFS)**: após mover os filhos, subpastas homônimas que surjam no nível seguinte são reconciliadas pela mesma regra antes de descer. Antes de mover filhos e enviar uma duplicata à lixeira, a rotina grava `appProperties.dedup_merged_into=<winner_drive_id>` na perdedora. Ao retomar falha parcial, **só resgata filhos de pastas na lixeira que possuam esse marcador** (nunca de pastas excluídas intencionalmente pelo usuário nem de uma pasta `vault/` antiga após **"Recriar Cofre"**, que fica excluída da fusão automática). Outros dispositivos detectam a mudança via `changes.list` e atualizam `drive_folders`.
- **Mapeamento de pastas:** `changes.list` devolve `parents` (IDs); `drive_folders` (Seção 4) reconstrói caminhos e trata renomeação/movimentação/exclusão de pastas.

### Propriedades por tipo de arquivo (limite do Drive: chave + valor ≤ 124 **bytes UTF-8** por propriedade; máx. **30 `appProperties` privadas** por arquivo)
- **`public/*` (arquivos do usuário):** `app_uuid` (UUIDv7), `zone="public"`, `content_sha256`, `origin_device`. *(O antigo `base_rev` foi removido: nunca era lido.)*
- **`.meta/index_cache/*.txt.zst`:** `src_uuid`, `src_sha256` (hash do arquivo-fonte), `zst_sha256` (hash dos bytes comprimidos), `fmt="1"`. Na importação o cliente exige `src_sha256 == files.remote_sha256` e `zst_sha256 ==` hash dos bytes baixados.
- **`vault/*` (blobs, catálogos, leituras, headers):** **`appProperties` vazio e `mimeType=application/octet-stream`**. Somente as **pastas estruturais fixas** do Cofre carregam `app_role`.

---

## 4. Modelo de Dados Local (SQLite + FTS5)

`library.db` usa **`rusqlite` com `bundled` e `SQLITE_ENABLE_FTS5`** (SQLite ≥ 3.43). Pragmas (ordem obrigatória na criação do banco): **`auto_vacuum = INCREMENTAL` ANTES de `journal_mode = WAL`** (caso contrário o SQLite inicializa a página 1 e ignora silenciosamente o `auto_vacuum`, deixando-o em `0`), seguido de `foreign_keys = ON`, `busy_timeout = 5000`, `synchronous = NORMAL` (`incremental_vacuum` periódico para respeitar `max_db_bytes`; teste valida `PRAGMA auto_vacuum == 2`), `wal_autocheckpoint = 1000` e `wal_checkpoint(TRUNCATE)` ao fim de importações em massa. **Somente o processo principal abre `library.db`** (o extrator isolado não acessa o banco), logo migrações e `VACUUM INTO` não disputam o arquivo com outro escritor; migrações por `PRAGMA user_version`; **backup antes de migrar via SQLite Online Backup API** (preserva `auto_vacuum = INCREMENTAL`; nunca cópia crua em WAL). Se algum backup vier de `VACUUM INTO`, é obrigatório rodar `PRAGMA auto_vacuum = INCREMENTAL; VACUUM;` antes de restaurá-lo. **Compatibilidade futura:** se `user_version` do arquivo for maior que o conhecido, o app abre com **`SQLITE_OPEN_READ_ONLY` (`mode=ro`)** quando o diretório permite criar `-shm` (evita recuperação/escrita de WAL em esquema futuro), se o diretório não for gravável (sem `-shm`), verifica ausência de `-wal` pendente e abre com `immutable=1` (ou copia para diretório temporário somente-leitura), pois `PRAGMA query_only = ON` não evita erro ao criar `-shm`; todas as rotinas de escrita, migração, GC, `incremental_vacuum` e `wal_checkpoint` são desabilitadas atrás de `is_read_only_future_schema`.

> **`synchronous = NORMAL`:** após queda de energia o último commit pode reverter; é seguro porque o `start_page_token` e as linhas aplicadas estão na **mesma transação**, e todo handler de `changes.list` é idempotente.

**Invariante Absoluto de Isolamento:** `library.db` (inclusive `-wal`/`-shm`) **não contém** nomes, hashes, progresso, filas ou IDs de blob do Cofre. Estado local do Cofre vive em **`vault_state.enc`** e `vault_staging/` (Seção 7.2/7.9), cifrados com chaves **derivadas da DEK** (portanto protegidos pela senha-mestra). `drive_folders` pode conter as pastas estruturais fixas do Cofre (nomes constantes, sem conteúdo).

**Armazenamento local:** arquivos da Zona Pública ficam em `files/<aa>/<app_uuid>.<ext>` (nome = `app_uuid`); o **nome lógico fica só no banco**, o que elimina problemas de caracteres proibidos, *case-sensitivity* e Unicode no sistema de arquivos. Para abertura externa/exportação cria-se uma cópia com o nome amigável em um diretório por sessão. Nomes lógicos são **normalizados em NFC**, rejeitando `/`, `\0` e controles. A biblioteca é **case-sensitive** no índice único (`files.relative_path` usa collation binária); colisões que difiram apenas por caixa Unicode são detectadas na exportação/abertura externa em sistemas case-insensitive (com desambiguação determinística, respeitando limite de 255 bytes/segmento, `.`/`..` e nomes reservados/caracteres `:*?<>|` do Windows).

```sql
CREATE TABLE drive_folders (
    drive_folder_id  TEXT PRIMARY KEY,
    parent_drive_id  TEXT REFERENCES drive_folders(drive_folder_id) ON UPDATE CASCADE,
    name             TEXT NOT NULL,
    logical_path     TEXT NOT NULL,
    role             TEXT NOT NULL CHECK (role IN ('ROOT','PUBLIC','META','INDEX_CACHE','READING_STATE',
                                                   'VAULT','VAULT_HEADER','VAULT_CATALOG','VAULT_READING','VAULT_BLOBS','USER')),
    created_time_ms  INTEGER NOT NULL,              -- epoch ms (precisão do RFC3339 do Drive)
    is_deleted       INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_folders_parent ON drive_folders(parent_drive_id);
CREATE INDEX idx_folders_path   ON drive_folders(logical_path);
-- Mapeamento appProperties.app_role (snake_case) <-> role: library_root=ROOT, public=PUBLIC, meta=META, index_cache=INDEX_CACHE,
-- reading_state=READING_STATE, vault=VAULT, vault_header=VAULT_HEADER, vault_catalog=VAULT_CATALOG, vault_reading=VAULT_READING, vault_blobs=VAULT_BLOBS.

CREATE TABLE files (
    seq              INTEGER PRIMARY KEY AUTOINCREMENT,   -- rowid de files_fts_meta e files_fts_body
    id               TEXT NOT NULL UNIQUE,                -- app_uuid (UUIDv7)
    drive_file_id    TEXT UNIQUE,                         -- UNIQUE já indexa; não criar índice duplicado
    parent_folder_id TEXT REFERENCES drive_folders(drive_folder_id) ON UPDATE CASCADE, -- exige linha placeholder `local_tmp:<uuid>` em `drive_folders` antes de inserir
    relative_path    TEXT NOT NULL,                       -- NFC
    filename         TEXT NOT NULL,
    extension        TEXT NOT NULL,
    mime_type        TEXT NOT NULL,
    size_bytes       INTEGER NOT NULL,
    local_sha256     TEXT,                                -- NULL quando is_downloaded = 0
    base_sha256      TEXT,
    base_rev_id      TEXT,
    remote_sha256    TEXT,
    local_mtime_ms   INTEGER,
    remote_mtime_ms  INTEGER,
    created_time_ms  INTEGER,                             -- createdTime do Drive (regra Create-vs-Create)
    index_cache_drive_id TEXT,
    index_cache_sha256   TEXT,
    is_downloaded    INTEGER NOT NULL DEFAULT 1,
    pinned_offline   INTEGER NOT NULL DEFAULT 0,          -- imune à evicção LRU
    last_access_ms   INTEGER,
    is_deleted       INTEGER NOT NULL DEFAULT 0,
    deleted_at_ms    INTEGER,
    sync_status      TEXT NOT NULL DEFAULT 'PENDING_UPLOAD' -- tombstone local aguardando TRASH usa 'PENDING_UPLOAD'
                     CHECK (sync_status IN ('SYNCED','PENDING_UPLOAD','PENDING_DOWNLOAD','CONFLICT','ERROR')),
    CHECK (is_deleted = 0 OR deleted_at_ms IS NOT NULL)
);
CREATE UNIQUE INDEX idx_files_active_path ON files(relative_path) WHERE is_deleted = 0;
CREATE INDEX idx_files_sync_status ON files(sync_status);
CREATE INDEX idx_files_parent ON files(parent_folder_id);
-- Índice único parcial NÃO é DEFERRABLE: renomeações cíclicas (a<->b) e de pastas em lote usam DUAS FASES na mesma
-- transação (1: relative_path = '\0tmp:'||seq; 2: caminho final).

CREATE TABLE outbox (
    id                    INTEGER PRIMARY KEY AUTOINCREMENT,
    op                    TEXT NOT NULL CHECK (op IN ('UPLOAD','UPLOAD_INDEX_CACHE','UPLOAD_READING_STATE','TRASH','UNTRASH',
                                                       'MOVE_RENAME','CREATE_FOLDER','MOVE_FOLDER','TRASH_FOLDER','UNTRASH_FOLDER','UNPIN_REVISION')),
    file_id               TEXT REFERENCES files(id) ON DELETE CASCADE,
    folder_id             TEXT REFERENCES drive_folders(drive_folder_id) ON UPDATE CASCADE,
    uploaded_sha256       TEXT,                     -- invalida resumable_session_uri se local_sha256 divergir
    uploaded_size         INTEGER,
    payload_json          TEXT,
    resumable_session_uri TEXT,
    status                TEXT NOT NULL DEFAULT 'PENDING' CHECK (status IN ('PENDING','IN_FLIGHT','DONE','FAILED')),
    claimed_at_ms         INTEGER,
    attempts              INTEGER NOT NULL DEFAULT 0,
    next_attempt_ms       INTEGER NOT NULL DEFAULT 0,
    last_error            TEXT,
    created_at_ms         INTEGER NOT NULL,
    CHECK ((op IN ('CREATE_FOLDER','MOVE_FOLDER','TRASH_FOLDER','UNTRASH_FOLDER') AND folder_id IS NOT NULL AND file_id IS NULL)
        OR (op = 'UPLOAD_READING_STATE' AND file_id IS NULL AND folder_id IS NULL)
        OR (op NOT IN ('CREATE_FOLDER','MOVE_FOLDER','TRASH_FOLDER','UNTRASH_FOLDER','UPLOAD_READING_STATE') AND file_id IS NOT NULL AND folder_id IS NULL))
);
CREATE INDEX idx_outbox_ready ON outbox(status, next_attempt_ms);
-- CAUSALIDADE DA FILA (sem perda em UPLOAD -> TRASH -> UNTRASH):
-- A tabela `files` é a fonte da verdade do estado desejado local (`local_sha256`, `relative_path`, `is_deleted`).
-- Cada enfileiramento insere uma linha NOVA (id maior) e, na mesma transação, remove ops PENDING que ela torna obsoletas:
--   UPLOAD      substitui UPLOAD pendente; se houver TRASH anterior pendente/IN_FLIGHT, garante UNTRASH antes do upload.
--   TRASH       se `drive_file_id IS NULL` **e** não existir `UPLOAD` `IN_FLIGHT`, purga localmente sem chamar a API; se houver
--               `UPLOAD` `IN_FLIGHT`, mantém tombstone (`is_deleted = 1`) e a conclusão do `UPLOAD` persiste `drive_file_id` e
--               enfileira `TRASH`. Nos demais casos substitui UPLOAD/UNTRASH/MOVE_RENAME pendentes, preservando `local_sha256`/`relative_path`.
--   UNTRASH     substitui TRASH pendente e, **ao concluir (ou ao cancelar o TRASH)**, compara `local_sha256 != remote_sha256`
--               e `relative_path != caminho remoto`, re-enfileirando imediatamente `UPLOAD` e/ou `MOVE_RENAME` se divergirem.
--   MOVE_RENAME substitui MOVE_RENAME pendente (preserva o destino mais recente).
--   Pastas: CREATE_FOLDER/MOVE_FOLDER/TRASH_FOLDER respeitam ordem top-down (pai criado/restaurado ANTES de filho; TRASH filho->pai).
-- Operações de "estado desejado" fazem UPSERT pelos índices únicos parciais abaixo (sem file_id: pastas e reading_state deduplicados).
CREATE UNIQUE INDEX idx_outbox_readstate ON outbox(op)            WHERE status='PENDING' AND op='UPLOAD_READING_STATE';
CREATE UNIQUE INDEX idx_outbox_folder    ON outbox(folder_id, op) WHERE status='PENDING' AND folder_id IS NOT NULL;
CREATE UNIQUE INDEX idx_outbox_unpin     ON outbox(file_id)       WHERE status='PENDING' AND op='UNPIN_REVISION';
CREATE UNIQUE INDEX idx_outbox_idxcache  ON outbox(file_id)       WHERE status='PENDING' AND op='UPLOAD_INDEX_CACHE';
-- UNPIN_REVISION não guarda uma lista fixa: ao executar, reavalia `list_revisions` e poda até o alvo `sync.pin_md_max` (padrão 30).
-- Ordem estrita: operações do mesmo file_id executam por id crescente; restauração de pasta pai precede UNTRASH de filho.
-- Recuperação de crash: executor único por `file_id` **renova `claimed_at_ms` (heartbeat)** a cada chunk enviado. `IN_FLIGHT` com
-- `claimed_at_ms < now-15min` — para ops com índice único parcial, se já existir `PENDING` equivalente, a `IN_FLIGHT` obsoleta é
-- deletada/marcada DONE (evita `UNIQUE constraint failed`); caso contrário volta a `PENDING`. **Atenção:** `files.create` não é
-- idempotente na Drive API v3 (consultar por `appProperties.app_uuid` antes de repetir).
-- Retenção: linhas DONE > 7 dias e FAILED > 30 dias são purgadas no GC.

-- FTS5 dividido em DUAS tabelas, ambas com rowid == files.seq (acesso por B-tree):
--   files_fts_meta (nome e caminho: pequena; renomear pasta só reescreve ESTA tabela, sem retokenizar corpo)
--   files_fts_body (extracted_text: grande; escrita somente pelo indexador)
-- Daqui em diante, "files_fts*" designa o par de tabelas.
CREATE VIRTUAL TABLE files_fts_meta USING fts5(filename, relative_path, tokenize = 'unicode61 remove_diacritics 2');
CREATE VIRTUAL TABLE files_fts_body USING fts5(extracted_text, tokenize = 'unicode61 remove_diacritics 2');
-- Ao importar/criar um arquivo: INSERT imediato em files_fts_meta e linha VAZIA em files_fts_body (nome/caminho pesquisáveis
-- desde o início, inclusive para SKIPPED_BY_RULE/SKIPPED_BY_BUDGET/FAILED).
-- Atualização de corpo: DELETE+INSERT por rowid na mesma transação. Soft-delete e purga de tombstone deletam as linhas das DUAS.
-- Buscas: JOIN com files (is_deleted = 0); snippet()/highlight() sobre files_fts_body; BM25 combinado.

CREATE TABLE indexing_rules (
    extension TEXT PRIMARY KEY, enabled INTEGER NOT NULL DEFAULT 1, ocr_enabled INTEGER NOT NULL DEFAULT 0
);
-- Alterar ocr_enabled 0->1 re-enfileira (PENDING) os PDFs afetados cujo extract_source='native' e texto escasso.

CREATE TABLE app_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
-- 'indexing.mode', 'indexing.schedule', 'indexing.require_charge', 'indexing.max_text_bytes'=2097152,
-- 'indexing.max_db_bytes'=2147483648 (mobile sugerido 1073741824), 'indexing.max_file_bytes_mobile'=33554432,
-- 'storage.max_local_bytes'=8589934592 (evicção LRU em mobile), 'sync.device_id'(UUIDv4), 'sync.device_short' (4 primeiros hex do device_id; 16 bits — aceitável em uso pessoal, pois o sufixo de conflito também leva timestamp e `rand4`),
-- 'sync.root_drive_id', 'sync.account_sub', 'oauth.custom_client_id', 'sync.pin_md_revisions'='true', 'sync.pin_md_max'=30, 'vault.auto_lock_secs'=300, 'vault.android_grace_secs'=60,
-- 'vault.external_open_max_secs'=600.
-- SEGREDOS (refresh_token, oauth.custom_client_secret) NUNCA ficam aqui: vão para keyring/Keystore.

CREATE TABLE index_queue (
    file_id          TEXT PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    content_sha256   TEXT NOT NULL,
    status           TEXT NOT NULL DEFAULT 'PENDING'
                     CHECK (status IN ('PENDING','INDEXING','INDEXED','SKIPPED_BY_RULE','SKIPPED_BY_BUDGET','FAILED')),
    is_truncated     INTEGER NOT NULL DEFAULT 0,
    extract_source   TEXT NOT NULL DEFAULT 'native' CHECK (extract_source IN ('native','ocr')),
    extracted_chars  INTEGER,                       -- usado pela heurística de OCR (chars/página)
    needs_ocr        INTEGER NOT NULL DEFAULT 0,    -- 1 = PDF candidato a OCR; alterar ocr_enabled 0->1 re-enfileira estes
    attempts         INTEGER NOT NULL DEFAULT 0,
    retry_after_ms   INTEGER NOT NULL DEFAULT 0,
    claimed_at_ms    INTEGER,
    last_error       TEXT,
    updated_at_ms    INTEGER NOT NULL
);
-- Claim (processo principal): UPDATE ... SET status='INDEXING', claimed_at_ms=?now
--   WHERE file_id=(SELECT q.file_id FROM index_queue q JOIN files f ON f.id = q.file_id
--                  WHERE q.status='PENDING' AND q.retry_after_ms<=?now AND f.is_deleted=0 AND f.is_downloaded=1
--                  ORDER BY q.retry_after_ms, q.updated_at_ms LIMIT 1) RETURNING file_id, content_sha256, claimed_at_ms;
-- Soft-delete (`is_deleted = 1`) remove a linha de `index_queue` e o claim filtra `files.is_deleted = 0`.
-- Conclusão, NA MESMA TRANSAÇÃO que grava files_fts*: primeiro
--   UPDATE index_queue SET status='INDEXED' WHERE file_id=? AND status='INDEXING' AND claimed_at_ms=? AND content_sha256=?;
--   e só se changes() == 1 grava as linhas de files_fts_body (senão ROLLBACK: o arquivo mudou ou foi apagado durante a extração).
-- Startup: INDEXING com claimed_at_ms < now-15min volta a PENDING.

CREATE TABLE reading_progress (
    file_id TEXT PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    position_ref TEXT NOT NULL, percent REAL NOT NULL DEFAULT 0.0, updated_at_ms INTEGER NOT NULL, device_id TEXT NOT NULL
);

CREATE TABLE conflicts (
    id               TEXT PRIMARY KEY,
    original_file_id TEXT NOT NULL REFERENCES files(id) ON DELETE RESTRICT,
    conflict_file_id TEXT REFERENCES files(id) ON DELETE RESTRICT,   -- NULL quando não há cópia (ex.: edição vence exclusão)
    conflict_type    TEXT NOT NULL CHECK (conflict_type IN ('EDIT_VS_EDIT','EDIT_VS_DELETE','CREATE_VS_CREATE','RENAME_VS_RENAME','RENAME_VS_EDIT')),
    detected_at_ms   INTEGER NOT NULL,
    resolved         INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE sync_cursors (provider TEXT PRIMARY KEY, start_page_token TEXT, last_sync_ms INTEGER, last_gc_ms INTEGER);

CREATE TABLE external_open_sessions (
    file_id TEXT PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE, pre_open_sha256 TEXT NOT NULL, opened_at_ms INTEGER NOT NULL,
    session_dir TEXT NOT NULL                       -- diretório temporário da sessão (limpeza determinística após crash)
);
```

### Orçamento de Disco do FTS5
FTS5 normal guarda texto **e** índice (≈ **1,5×–2,2×** o texto extraído). Controles: 2 MiB de texto/arquivo, `max_file_bytes_mobile`, `auto_vacuum`, UI de consumo e opção de desativar corpo por extensão. **Política ao atingir `indexing.max_db_bytes`:** novos itens recebem `SKIPPED_BY_BUDGET` (continuam pesquisáveis por nome/caminho), a UI avisa e oferece liberar espaço (desindexar corpo de extensões/itens grandes ou elevar o teto); a fila nunca trava. O GC executa **`INSERT INTO files_fts_body(files_fts_body, rank) VALUES('merge', 16)`** incremental (e igual para `_meta`; `optimize` completo só sob demanda com espaço livre ≥ 2× o banco) seguido de `PRAGMA incremental_vacuum`. `contentless_delete=1` foi **descartado** (sem `snippet()/highlight()`). O índice é **reconstruível** a partir dos arquivos e dos `.txt.zst`. O teto padrão é 2 GiB (mobile sugerido 1 GiB); o corpus de escala dos testes (Seção 9) cabe no teto desktop.

### Contas, Logout e Armazenamento
- **Uma conta Google por instalação** (v1); `sync.account_sub` identifica a conta. **Desconectar** executa uma limpeza completa e atômica do estado remoto: zera `sync_cursors`; remove `drive_folders`; limpa em `files` as colunas `drive_file_id`, `parent_folder_id`, `base_*`, `remote_*`, `index_cache_*`; **descarta a `outbox`** (operações referiam IDs da conta antiga); descarta `conflicts` resolvidos; **antes** de purgar tombstones, converte conflitos não resolvidos (`resolved = 0`) que referenciam tombstones em avisos locais autônomos (ou adia a purga desses tombstones) para respeitar `ON DELETE RESTRICT`; itens com `is_downloaded = 1` passam a `PENDING_UPLOAD` e itens evictados (`is_downloaded = 0`, sem bytes locais) são marcados para aviso/remoção (não viram `PENDING_UPLOAD` vazio). A biblioteca local permanece como "não sincronizada". **Conectar outra conta** exige escolha explícita: *vincular a biblioteca local ao novo Drive* (reenvia tudo como novo) ou *limpar e baixar*. Nunca há mescla implícita.
- **Cofre e troca de conta:** o estado local do Cofre (`vault_state.enc`, `vault_header.cache`, `vault_staging/`) refere-se ao Cofre da conta antiga. Ao desconectar, o app exige **destrancar e exportar** (ou descartar com confirmação), grava uma flag de limpeza pendente em `app_settings` (`vault.pending_wipe=true`, garantindo consistência mesmo em crash entre a transação SQLite e o `unlink`) e **apaga** esse estado; o Cofre da nova conta é *enrolled* do zero.
- **Evicção local (mobile):** `is_downloaded 1→0` por LRU respeitando `pinned_offline` e `storage.max_local_bytes` (padrão 8 GiB); o índice permanece.

---

## 5. Formatos, Extração de Texto e Indexação Ociosa

### Matriz de Formatos

| Formato | Abrir | Extrator (Rust, no processo de extração isolado) | Observações |
| :--- | :--- | :--- | :--- |
| **MD / TXT** | CodeMirror 6 | UTF-8 direto | Tipicamente < 5 ms para arquivos ≤ 1 MiB. |
| **EPUB** | `foliate-js` (sanitizado — Seção 2) | `zip` + `quick-xml` (OPF spine + strip XHTML) | Excluível por regra. |
| **PDF com texto** | `PDF.js` | `pdfium-render` (**MIT OR Apache-2.0**; PDFium **BSD-3-Clause**) | Somente no processo de extração isolado. |
| **PDF escaneado** | `PDF.js` | **Fase 5 (feature `ocr`, desligada por padrão):** Tesseract (Apache 2.0) | Heurística: `< 20` chars/página em **≥ 80% das páginas não-vazias**. `tessdata_fast` `por`+`eng` **baixados em runtime** de tag/commit fixado, SHA-256 em `scripts/tessdata.lock`. |
| **`.xlsx`** | App externo | `calamine` em streaming (`worksheet_cells_reader`) **após pré-validação** | `xl/sharedStrings.xml` é carregado inteiro em RAM pelo `calamine`: **teto de 64 MiB descomprimidos** (32 MiB no mobile); acima disso, só nome/caminho. |
| **`.ods`, `.xls`** | App externo | `calamine` (**carrega o arquivo inteiro em memória**) | Teto antes de abrir: `max_file_bytes_mobile` (mobile) / 128 MiB (desktop); **`content.xml` ≤ 64 MiB (desktop) / 32 MiB (mobile)**. |
| **`.csv`** | App externo | `csv` (streaming) | — |
| **`.docx`, `.odt`** | App externo | `zip` + `quick-xml` | Pure Rust. |

### Limites Anti-Bomba e Entrada Hostil
- **ZIP (EPUB/DOCX/ODT/XLSX/ODS):** **pré-validação em streaming do arquivo inteiro com contadores reais** (sem confiar no diretório central): ≤ 10 000 entradas; razão ≤ 100:1 por entrada; **teto por entrada XML individual** (ex.: `sheet*.xml` ≤ 64 MiB desktop / 32 MiB mobile); descomprimido total ≤ 512 MiB (desktop)/128 MiB (mobile); rejeição de `..`/absolutos/duplicadas. Só depois o `calamine`/parsers abrem o arquivo (o `take(limite)` sozinho não protege o `calamine`, que abre o ZIP internamente).
- **XML:** DTD/entidades externas desabilitados, profundidade ≤ 256, limite por nó.
- **PDF:** ≤ 5 000 páginas, **timeout de 60 s por arquivo** (watchdog mata o job), limite de RSS (cgroup v2 `memory.max` ou watchdog de `/proc/<pid>/statm` no Linux; no Android, o processo principal encerra o serviço isolado), e o arquivo é marcado `FAILED` (nome/caminho continuam pesquisáveis).
- **`.txt.zst` da nuvem:** ≤ 4 MiB comprimido, decodificação com `take(2 × max_text_bytes)`, verificação de `src_sha256`/`zst_sha256` (Seção 3).
- **Fuzzing contínuo** (`cargo-fuzz`).

### `pdfium`: Distribuição, Segurança e Concorrência
- Nunca compilado no build: `scripts/fetch-pdfium.sh` baixa releases **fixadas** de `pdfium-binaries` e valida **SHA-256** (`scripts/pdfium.lock`). Alvos: Linux x86_64/aarch64; Android arm64-v8a/armeabi-v7a/x86_64.
- **16 KB:** o CI executa `readelf -l` em **todas as `.so` das ABIs de 64 bits** (`arm64-v8a`, `x86_64`) do APK final e falha se algum `LOAD` não tiver alinhamento `0x4000`. `armeabi-v7a` (32 bits) mantém 4 KiB por design e fica fora dessa checagem.
- **Peso:** `libpdfium.so` adiciona ~5–15 MB por ABI (documentado; APKs por ABI/*splits*); o `PDF.js` é usado só para renderização, o pdfium só para texto.
- **Concorrência:** o pdfium não é thread-safe e `pdfium-render` faz `FPDF_InitLibrary/DestroyLibrary` ao criar/descartar a instância. Como **só o processo de extração isolado** o carrega, o crate `extractor-runtime` mantém **uma única instância** (`OnceLock<Pdfium>` com a feature `thread_safe` do `pdfium-render`) e init idempotente do `tracing`.

### Regras de Indexação
1. **Modos:** `ALL`, `ALLOWLIST`, `DENYLIST`; ignorados ficam pesquisáveis por nome/caminho.
2. **FTS5 atômico** em transação curta; extração pesada fora de transação.
3. **Teto de memória/UX:** 2 MiB de texto por arquivo; selo *"Índice parcial"*.
4. **Cache na nuvem (`.txt.zst`, Zstd nível 6):** gerado no dispositivo de origem e gravado primeiro em **`filesDir/index_cache_pending/`** (nunca em `cacheDir`, que o SO pode esvaziar); enviado via `outbox` (`UPLOAD_INDEX_CACHE`); se o arquivo pendente sumir, é **regerado** a partir do arquivo-fonte. Ao substituir, o anterior (`index_cache_drive_id`) vai à lixeira.

### Execução Ociosa
- **Android:** `Worker` do `WorkManager` no **processo principal** (headless, sem WebView; guarda em `Application.onCreate()`), trabalho único com **`ExistingWorkPolicy.KEEP` e *debounce*** (em lote, não encadeia centenas de requests) e **loop "claim → extrair → gravar" até a fila esvaziar** antes de retornar; ao encerrar, verifica atomicamente se surgiram novos itens `PENDING` e reenfileira se necessário. Para cada item: *claim* no banco, `ParcelFileDescriptor` somente-leitura para o `ExtractorService` isolado (Seção 2), recebe o texto e grava em transação. Teto de ~10 min por execução: `onStopped()` (ou 9 min) interrompe, devolve o item a `PENDING`. Constraint `setRequiresDeviceIdle(true)` (e `setRequiresCharging` opcional) **somente no modo "DEVICE_IDLE"**; o botão manual **"Indexar fila agora"** cria **trabalho imediato (*expedited*) sem `RequiresDeviceIdle`**. Após atualização do app, um `Worker` iniciado a frio verifica `user_version` (modo seguro se maior).
- **Importação em massa (SAF `ACTION_OPEN_DOCUMENT_TREE`):** cópia com progresso, **retomável**, em *foreground service* `dataSync` (permissões **`FOREGROUND_SERVICE`**, **`FOREGROUND_SERVICE_DATA_SYNC`** e **`POST_NOTIFICATIONS`** na API 33+; `SystemForegroundService` com `foregroundServiceType="dataSync"` no manifest; `ForegroundInfo` passando explicitamente **`ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC`** na API 34+; justificativa em vídeo se publicado na Play Store — nota: cópia SAF puramente local pode sofrer escrutínio extra sob `dataSync`). No **Android 15+ o tipo `dataSync` tem teto de ~6 h cumulativas por 24 h**: exige-se **WorkManager ≥ 2.10.5** (suporte a `onTimeout` chegou na 2.10.0; a 2.10.5 corrige a corrida de *shutdown*/reinício do `SystemForegroundService`, `b/432069314`), capturando **`ForegroundServiceStartNotAllowedException`** com backoff e retomada em *chunks*. Todos os serviços e o `ExtractorService` ficam `exported="false"`.
- **Linux:** `cerne-indexer-worker` conforme a Seção 2 (iniciado pelo processo principal enquanto o app está aberto).
- **Ociosidade (cadeia):** `ext-idle-notify-v1` (Sway/Hyprland/KDE) → **`org.gnome.Mutter.IdleMonitor.GetIdletime` (GNOME; o Mutter não implementa `ext-idle-notify-v1`)** → **`XScreenSaverQueryInfo` (X11)** → `org.freedesktop.ScreenSaver` → CPU < 15% por 3 min **somente em corrente alternada** (UPower; em bateria o fallback de CPU não executa).

---

## 6. Motor de Sincronização, Conflitos, Edição Externa e GC

### Abstração de Provedor
```rust
#[async_trait]
pub trait SyncProvider: Send + Sync {
    async fn ensure_root_layout(&self) -> Result<RootLayout>;
    async fn list_children(&self, parent_id: &str, include_trashed: bool, page: Option<&str>) -> Result<ChildrenPage>; // paginado + fields explícitos
    async fn get_file(&self, remote_id: &str) -> Result<RemoteFileMeta>;                         // usado p/ resolver pai ausente em changes.list
    async fn list_folders(&self, root: &str) -> Result<Vec<RemoteFolder>>;
    async fn fetch_changes(&self, cursor: Option<&str>) -> Result<ChangeBatch>;                // inclui newStartPageToken
    async fn get_start_page_token(&self) -> Result<String>;
    async fn find_by_app_uuid(&self, app_uuid: &str) -> Result<Option<RemoteFileMeta>>;         // checagem pré-retry de files.create (evita duplicatas)
    async fn upload_file(&self, req: UploadRequest) -> Result<RemoteFileMeta>;                 // remote_id: Option (create/update); resumable > 5 MiB; keep_revision_forever na req inicial; fields=id,headRevisionId,sha256Checksum,createdTime,modifiedTime,parents,appProperties,size (nota: Drive devolve `size` como string JSON)
    async fn resume_upload(&self, session_uri: &str, total: u64) -> Result<ResumeOutcome>;     // consulta `Content-Range: bytes */total`
    async fn create_folder(&self, parent: &str, name: &str, role: Option<&str>) -> Result<RemoteFolder>;
    async fn move_rename(&self, remote_id: &str, old_parent: &str, new_parent: &str, new_name: &str) -> Result<RemoteFileMeta>; // omite removeParents/addParents se old==new; fields explícitos
    async fn list_revisions(&self, remote_id: &str) -> Result<Vec<RemoteRevision>>;            // paginado via nextPageToken; fields=nextPageToken,revisions(id,modifiedTime,keepForever,size) (Revisions não tem sha256Checksum)
    async fn update_revision(&self, remote_id: &str, rev_id: &str, keep_forever: bool) -> Result<()>; // revisions.update
    async fn download_revision(&self, remote_id: &str, rev_id: &str, dest: &Path) -> Result<()>;
    async fn download_file(&self, remote_id: &str, dest_path: &Path) -> Result<()>;
    async fn download_range(&self, remote_id: &str, begin: u64, end: u64) -> Result<Bytes>;   // semi-aberto [begin, end) -> HTTP `bytes=begin-(end-1)`
    async fn trash_file(&self, remote_id: &str) -> Result<()>;
    async fn untrash_file(&self, remote_id: &str) -> Result<()>;
    fn server_time(&self) -> Option<SystemTime>;                                                // cabeçalho `Date` da última resposta
}
```
**Máscara `fields` de `changes.list` (exata):** `nextPageToken,newStartPageToken,changes(removed,fileId,changeType,file(id,name,mimeType,size,parents,createdTime,modifiedTime,headRevisionId,sha256Checksum,appProperties,trashed,explicitlyTrashed))`, com `includeRemoved=true`, `spaces=drive`, `pageSize=1000`.

### Autenticação Google Drive (OAuth 2.0 + PKCE)
- **Android:** Chrome Custom Tabs + PKCE `S256`. Cliente OAuth tipo **Android**: **package name + SHA-1** do certificado; é preciso registrar **um cliente por chave de assinatura** (debug; release próprio; e, se usar Google Play, a **chave do Play App Signing**, cujo SHA-1 difere). **Custom URI schemes vêm desabilitados** nesse tipo de cliente: habilitar em *Advanced Settings* **ou** usar HTTPS App Links (`assetlinks.json`, exige domínio). Todos esses clientes pertencem ao **mesmo projeto**. `refresh_token` cifrado por chave AES-256-GCM do Keystore em Jetpack DataStore. **Se o Keystore invalidar a chave (`KeyPermanentlyInvalidatedException`) ou o keyring do Linux estiver indisponível/corrompido, o `refresh_token` é tratado como perdido:** a `outbox` é preservada e o app solicita **re-autorização** explícita.
- **Linux:** navegador padrão + loopback efêmero `127.0.0.1:<porta aleatória>` (aceita **uma** requisição e fecha) + PKCE; `refresh_token` via `keyring`. O `client_secret` do cliente *Desktop* **não é confidencial** (público; protegido só por PKCE).
- **Validação de `state`:** todo fluxo gera `state` aleatório (CSPRNG) e **rejeita** respostas cujo `state` não confira (proteção CSRF no redirect, loopback e custom scheme).
- **Publicação do app OAuth (Planos A/B/C) — expectativa realista de custo:** em modo *Testing* o `refresh_token` **expira em 7 dias**. **A:** *In production* com identidade mínima; `drive.file` é não-sensível (sem CASA nem verificação de escopo), mas o Google pode exigir **Brand Verification** (página inicial, política de privacidade e **domínio autorizado verificado no Search Console**). **Atenção:** `github.io` é sufixo público compartilhado e **não serve como domínio autorizado**; portanto o Plano A, na prática, tende a exigir o **Plano B**. **B:** domínio próprio de baixo custo (**único gasto possível do projeto, opcional e recorrente apenas anual**, fora da operação do app; também necessário para HTTPS App Links/`assetlinks.json`). **C:** `client_id` próprio (e `client_secret` Desktop, no keyring) em *Configurações Avançadas* — sempre disponível a custo R$ 0, porém com atrito (cada usuário cria seu projeto) e a restrição do mesmo projeto em todos os dispositivos. O processo corre em **trilha paralela** (não bloqueia Fases 0–1) e é **pré-requisito de saída da Fase 2**; se o Plano B for inviável para o proprietário, o produto é distribuído em modo C (documentado).
- **Resiliência:** upload resumível com `resumable_session_uri` persistida (sessão válida por **7 dias**; `404/410` ⇒ reiniciar a sessão; blocos em **múltiplos de 256 KiB**, exceto o último; progresso consultado por `bytes */total`); `429/5xx` **e `403 rateLimitExceeded`/`userRateLimitExceeded`** com backoff exponencial + jitter; **`403 storageQuotaExceeded`** é erro terminal (pausa uploads até liberar espaço, sem retry cego); `invalid_grant` leva a re-autorização explícita sem perder a `outbox`.

### Algoritmo de Sincronização (Zona Pública)
1. **Pull (`changes.list`) — roteador *allowlist* por `role` da pasta-pai:** `PUBLIC`/`USER` → tabela `files`; `INDEX_CACHE` → cache de índice; `READING_STATE` → `reading_progress`; **`VAULT_HEADER`/`VAULT_CATALOG`/`VAULT_READING`/`VAULT_BLOBS` → estritamente ignorados em `library.db`** (entregues somente ao módulo do Cofre quando destrancado). Para itens públicos, trata (a) `removed: true` (sem `file`; resolve por `files.drive_file_id`), (b) **`trashed: true`** (`removed: false`, com `file` → tombstone) e (c) alterações (inclusive `parents`/`name` → recalcula `relative_path` via `drive_folders`). **Ordem do lote:** primeiro as pastas, depois os arquivos; a transação usa `PRAGMA defer_foreign_keys = ON` e, se um arquivo referenciar pai ainda desconhecido (inclusive entre páginas), o pai é buscado (`files.get`) antes do commit. Cursor e dados na **mesma transação**. **`startPageToken` inválido/expirado** (`400`/`invalidPageToken`): descarta o cursor, obtém **primeiro** um novo `getStartPageToken`, faz **reconciliação completa** por `list_children` recursivo e a compara com o estado local; mudanças ocorridas durante a listagem são reaplicadas a partir do novo token.
2. **Detecção 3-way (por `app_uuid`):**
   - Só remoto mudou: baixa (ou atualiza metadado/cache se `is_downloaded = 0`). **Guarda otimista no download:** no swap final só substitui o arquivo local se `files.local_sha256` ainda coincidir com o valor pré-download (se o usuário editou enquanto baixava, preserva a edição local como `EDIT_VS_EDIT`).
   - Só local mudou: enfileira `UPLOAD`. **Guarda otimista na conclusão (evita *lost update*):** o upload registra `uploaded_sha256` (e versão local); na transação de conclusão só marca `SYNCED` se `files.local_sha256 == uploaded_sha256`. Se o arquivo foi editado enquanto o upload estava em trânsito, atualiza apenas `base_sha256`/`base_rev_id`/`remote_sha256` e mantém/re-enfileira `PENDING_UPLOAD`.
   - **Edit-vs-Edit:** a **head do Drive** permanece no caminho/`app_uuid`; a versão local vira cópia `nome (conflito-<device_short>-<YYYYMMDD-HHMMSS>-<rand4>).ext` (se não houver extensão ou for *dotfile* sem extensão como `.gitignore`/`.env`, o sufixo vai ao final; em multi-extensão, antes do **último** ponto) com **novo `app_uuid`** (`EDIT_VS_EDIT`).
   - **Edit-vs-Delete:** **a edição sempre permanece e o delete é descartado; nenhuma cópia é necessária.** Edição remota + delete local não enviado: o delete local é cancelado. Edição local + delete remoto: `untrash` (se na lixeira — **nota: o Drive apaga a Lixeira após 30 dias**; em `404`, recria via `files.create` com os bytes locais, mesmo `app_uuid` e caminho) e envio da edição. Registra `conflicts(EDIT_VS_DELETE, conflict_file_id NULL)` apenas como aviso informativo.
   - **Create-vs-Create** (mesmo `relative_path` ativo, `app_uuid` distintos): **não há head única**; vence o de menor `files.created_time_ms` (o `createdTime` do Drive; desempate: menor `app_uuid`), o outro vira `nome (conflito-criacao-<8 últimos hex de app_uuid>).ext` (sufixo determinístico usando os **bits aleatórios** do UUIDv7 — nunca os 8 primeiros hex, que são timestamp e mudam só a cada ~65,5 s — evitando *ping-pong* entre dispositivos; dotfiles/sem extensão levam o sufixo ao final), mantendo seu `app_uuid` (`CREATE_VS_CREATE`).
   - **Renomeações:** como a identidade é o `app_uuid`, edição de um lado e renomeação do outro **se compõem**; renomeações divergentes resolvem pela head do Drive (maior `modifiedTime`) e registram `RENAME_VS_RENAME`; colisão de caminho com edição registra `RENAME_VS_EDIT`.
   - **Regra de vencedor (por caso):** *Edit-vs-Edit e guarda pós-upload → a head do Drive fica; Edit-vs-Delete → a edição fica; Create-vs-Create → menor `createdTime` fica.*
3. **Guarda pós-upload (*best-effort*):** a API v3 não oferece `If-Match`. Após o upload (resposta traz `my_rev`), o cliente consulta `list_revisions` e verifica: (a) se `head == my_rev` (caso contrário, já houve upload posterior de outro dispositivo: se `list_revisions` não confirmar `my_rev` preservada no histórico acessível, materializa localmente uma cópia de conflito de `my_rev` **imediatamente** antes de aceitar `head` — prefere cópia extra a perda silenciosa); (b) se a revisão imediatamente anterior a `my_rev` é diferente de `base_rev_id` (edição concorrente que `my_rev` sobrescreveu), baixa-a e materializa como **cópia de conflito**. Limites declarados: o Drive pode **coalescer revisões próximas** e não há CAS forte; a UX diz **"detecção e preservação de edições concorrentes"**, nunca exclusão mútua.
4. **Revisões fixadas (`.md`):** o upload usa **`keepRevisionForever=true` na própria requisição** (fixa a nova head atomicamente; sem janela de coalescência). Após cada upload, se `list_revisions` mostrar ≥ `sync.pin_md_max + 10` fixadas, o cliente enfileira `UNPIN_REVISION`, que **reavalia a lista ao executar** e desafixa as mais antigas até restar `sync.pin_md_max` (padrão 30), ficando abaixo do limite de **200** do Drive. **Fallback:** se o upload falhar por atingir o limite, o cliente desafixa as mais antigas e repete **uma vez**. Aviso na UX e em `docs/`: **revisões fixadas consomem cota de armazenamento do Drive**; `sync.pin_md_revisions` (padrão ligado, `N` configurável) permite desligar/reduzir.
5. **Progresso de leitura:** `.meta/reading_state/<device_id>.json` por dispositivo, `format_version` no JSON; *last-write-wins* por `updated_at_ms` (desempate `device_id`).

6. **Pasta excluída no Drive:** os filhos chegam como `trashed=true` com `explicitlyTrashed=false`. São tratados como tombstone, **exceto** quando há edição local pendente ou concorrente: nesse caso vale "edição vence" — o arquivo é restaurado (`untrash`) e a pasta-pai é recriada/restaurada via `CREATE_FOLDER`/`UNTRASH_FOLDER` na `outbox`.

### Edição Externa (Planilhas, DOCX, ODT)
> **Fluxo manual de primeira classe:** Flatpak (`DocumentPortal`) e vários editores Android gravam em cópia separada. A detecção automática é conveniência: o botão **"Substituir por versão editada"** (seletor/SAF) está sempre disponível, e a UI nunca mostra "sincronizado" sem comparar `pre_open_sha256` com o hash atual.
- **Linux:** `xdg-open` + `notify`/inotify (cópia com nome amigável em diretório por sessão).
- **Android:** `FileProvider` com permissão de leitura e escrita; hash recalculado no `onResume`.

### Garbage Collection (a cada 7 dias, no processo principal)
- **`.meta/index_cache`:** caches órfãos/substituídos vão à lixeira.
- **Tombstones > 90 dias:** purga em transação: (1) se houver `conflicts` com `resolved = 0` **ou `TRASH` `PENDING`/`FAILED` na `outbox`** referenciando o item, **adia**; (2) remove as linhas de `conflicts` com `resolved = 1` que o referenciam (a FK é `RESTRICT`); (3) deleta as linhas de `files_fts_meta` e `files_fts_body`; (4) deleta `files`. Dispositivo > 90 dias offline faz **reconciliação completa** (a mesma do `startPageToken` inválido).
- **`outbox`:** `DONE` > 7 dias e `FAILED` > 30 dias são purgados. **`drive_folders`:** pasta com `removed`/`trashed` marcada `is_deleted`; removida quando nenhum `files` (inclusive tombstone) **nem linha da `outbox`** (`folder_id` possui FK `ON UPDATE CASCADE`) a referencia.
- **Revisões fixadas:** poda (etapa 4). **FTS:** `merge` incremental (`VALUES('merge', 16)`, com coluna `rank`) + `incremental_vacuum` (Seção 4); `optimize` completo só sob demanda com espaço livre ≥ 2× o banco. **Reading state:** remoção explícita de `reading_state/<device_id>.json` de dispositivos descartados ("Remover dispositivo").
- **Cofre:** Seção 7.8.

---

## 7. Segurança e Criptografia do Cofre (Vault)

> **Escopo do v1.0:** a **rotação de DEK foi removida do v1.0** (ADR-3). Compromisso da DEK é tratado por **"Recriar Cofre"** (exportar decifrado → criar novo Cofre → importar). O formato mantém `dek_id` (valor 1) para evolução futura sem quebra.
> **Construção:** o contêiner é a construção **STREAM** (Hoang–Reyhanitabar–Rogaway–Vizár; a mesma de `age`/Tink streaming AEAD): chunks com contador no nonce e bit de chunk final autenticado. Revisão criptográfica independente é **requisito de saída do v1.0** (ADR-4).

### 7.1 Primitivas e Convenções
- **AEAD único:** **XChaCha20-Poly1305** (nonce 24 B; tag 16 B). **KDF de senha:** Argon2id. **KDF/IDs:** BLAKE3 `derive_key`. Contextos com prefixo `cerne-`.
- **AAD/serialização:** campos concatenados em ordem fixa; inteiros em little-endian de **largura fixa declarada**.
- **IDs sem vazamento:** `blob_uuid`/`entry_uuid` = **UUIDv4**; **`vault_device_id` = 16 B aleatórios** gerados no *enrollment* do dispositivo no Cofre, guardados em `vault_state.enc` e **independentes de `device_id` público e da DEK** (sem correlação com `.meta/reading_state/<device_id>.json`).

### 7.2 Header do Cofre (imutável, sem key-ring) e Estado Local
- Cada alteração (criação, troca de senha, troca de Recovery Key) grava **um novo arquivo imutável** `vault/header/<header_version:020>_<rand8>.hdr` (20 dígitos cobrem todo o `u64`). `appProperties` vazio.
- **Formato binário de tamanho fixo (226 bytes):**
  `magic "CVHD"(4) || format_version u16 (=1) || header_version u64 || salt(16) || m u32 || t u32 || p u32 || nonce_kek(24) || ct_kek(68) || nonce_rec(24) || ct_rec(68)`.
  - `payload (52 B) = dek_id u32 (=1) || DEK(32) || vault_id(16, UUIDv4 do Cofre)`; `ct_* = XChaCha20-Poly1305(chave, nonce, payload)` (52 + 16 de tag = 68). **`AAD = bytes do cabeçalho de "magic" até "p" (42 B) || role u8` (1 = senha, 2 = recovery).** Tudo que importa está autenticado; não há campos de estado fora do AAD.
  - `KEK = Argon2id(senha, salt, m, t, p)`; **`RKW = BLAKE3::derive_key("cerne-vault-recovery-wrap-v1", RecoveryKey)`** (256 bits de alta entropia dispensam KDF lento).
  - **Frescor obrigatório e re-envelopamento dos dois slots:** como `header_version` entra no `AAD` (bytes 0..42), **todo novo header recifra *ambos* `ct_kek` e `ct_rec`** com `nonce_kek` e `nonce_rec` frescos (CSPRNG; nunca reutilizar `(chave, nonce)`). Na **troca de senha**, gera-se também **`salt` fresco** e só se reutiliza a `RKW` guardada em `vault_state.enc` (protegida pela `DEK`) **após confirmar que ela decifra o `ct_rec` do header atual**; se não decifrar (ex.: outro dispositivo rotacionou a Recovery Key sequencialmente), bloqueia a troca silenciosa e exige que o usuário informe a Recovery Key vigente ou gere uma nova explicitamente. Na **troca só da Recovery Key via `session_kek` em RAM** (sem redigitar a senha), `salt` e `params` são **obrigatoriamente preservados** para manter a consistência criptográfica da `KEK` já derivada (com `nonce_kek` e `nonce_rec` frescos; nota de privacidade: um observador do Drive consegue inferir que a senha-mestra não mudou entre `vN` e `vN+1`). Caso deseje rotacionar também o `salt`, exige-se a senha atual (ou se o Cofre foi aberto via Recovery Key).
  - **Parser defensivo (antes de alocar):** tamanho do arquivo **exatamente 226 B** (rejeita truncado e lixo ao final), `magic`, `format_version == 1`; após decifrar, `dek_id == 1`. Rejeita `m > 262144 KiB`, `t > 10`, `p > 4` **e** `m < 19456 KiB`, `t < 2`, `p < 1`.
- **`header_version` vem do conteúdo binário, nunca do nome:** o nome é só dica de listagem; se divergir do campo binário, o arquivo é **rejeitado**. O cliente rejeita `header_version` menor que o HWM local do `vault_id` conhecido (**nota:** `vault_id` é lido *após* decifrar o payload de 52 B; antes disso, compara-se apenas `header_version`).
- **Desbloqueio:** tenta **somente a maior `header_version` presente** (no máximo **5 headers** automaticamente em caso de empate; acima disso exibe lista para escolha manual, evitando amplificação de CPU). **Todas as plataformas (especialmente mobile):** se o header exigir `m > 64 MiB` ou `t > 5`, **não executa automaticamente** sem confirmação explícita e checagem de RAM (evita OOM/CPU DoS via header forjado). **Nunca recua silenciosamente** para versões anteriores; falhando, informa "senha incorreta, header mais novo ainda não baixado ou header corrompido/forjado". Recuo só por **"Recuperação de emergência"** explícita, com aviso. Duas trocas de senha concorrentes (mesma versão): ambos válidos; o app abre o que a senha digitada abre e publica `header_version + 1` re-envelopando com seus próprios slots. Conflitos na mesma `header_version` são **last-write-wins para *ambos* os slots** (senha e Recovery Key): se outro dispositivo trocou a Recovery Key no header concorrente, a rotação dela é perdida e a UX exibe aviso explícito para reaplicá-la.
- **Recovery Key:** 256 bits aleatórios + **checksum de 16 bits** (2 primeiros bytes de `BLAKE3::derive_key("cerne-vault-recovery-chk-v1", RecoveryKey)`) = 272 bits → **55 caracteres Crockford Base32** (3 bits de padding = `0` obrigatório), exibidos em **11 grupos de 5** (canonicalização: ignora hífens/espaços/caixa, mapeia `O→0`, `I/L→1`); o app exige confirmação de guarda. Pode ser **trocada** por novo header com novo `ct_rec`.
- **O que trocar senha/Recovery Key NÃO faz (declaração explícita na UX):** como a **DEK não é rotacionada** (ADR-3), quem **já obteve uma cópia de header anterior** (ou de `vault_header.cache`) **e** a credencial antiga continua decifrando o Cofre. Trocar a senha ou a Recovery Key só impede o uso contra headers *novos*. **Revogação real exige "Recriar Cofre"** (Seção 7.7).
- **Cópia local:** `vault_header.cache` (contém `salt`, parâmetros Argon2 e `ct_kek` — **permite força bruta offline da senha-mestra se vazar localmente**, portanto protegido com permissão `0600` em `filesDir`/XDG data) permite recuperar se o Drive corromper/apagar o header. **Recuperação:** só é reenviado ao Drive mediante confirmação explícita e apenas se nenhum header com versão igual/maior existir no Drive (se houver header não decifrável com versão ≥ local, exibe aviso explícito antes de prosseguir).
- **`vault_state.enc`:** `magic "CVST"(4) || format_version u16 || nonce(24) || AEAD(state_key, nonce, estado)`, `AAD = magic || format_version`, `state_key = BLAKE3::derive_key("cerne-vault-state-v1", DEK)` — **independe de Keystore/libsecret** e é protegido pela senha-mestra. Escrita **atômica** (temporário + `fsync` + `rename` + `fsync` do diretório). O estado é uma **estrutura Rust versionada** (`enum VaultStateV1 { … }`, serializada em `postcard` **somente dentro** de uma variante versionada; mudança de campo ⇒ nova variante + migração explícita, e versão desconhecida ⇒ recusa de escrita). Tamanho máximo antes de alocar/gravar: 16 MiB (ao se aproximar, poda `orphan_since` já resolvidos/antigos). Conteúdo: `vault_id`, `vault_folder_id`, `vault_device_id`, `device_label`, **`rkw` (32 B, permite trocar a senha sem redigitar a Recovery Key)**, `last_vault_sync_ms`, **`next_seq` por `kind` (2 e 3)**, `catalog_drive_id`/`reading_drive_id`, **HWMs por `(vault_device_id, kind)`** com `{seq, digest}` (`digest` = BLAKE3 dos **bytes cifrados completos**, incl. cabeçalho de 64 B), HWM do header, **mapa de `vault_staging/<random>.enc` → `(entry_uuid, base_blob_uuid, logical_path)`**, fila de upload do Cofre, `orphan_since` do GC e progresso de importação. **Retry de upload incerto:** reenvia os **mesmos bytes cifrados** preservados em disco (nunca recifra com o mesmo `seq`) ou aloca um novo `next_seq` (`fsync` prévio).
  - **Anti-equívoco e write-ahead de `seq`:** receber `seq == HWM` com `digest` diferente (replay/versão alternativa com o mesmo `seq`) é **rejeitado e sinalizado**; `seq < HWM` idem. `kind=2` (catálogo) e `kind=3` (leitura) têm HWMs **separados**. Para evitar *self-equivocation* após crash entre upload e `fsync`, o dispositivo **persiste `next_seq` (`fsync`) em `vault_state.enc` ANTES de enviar** o novo catálogo/leitura (saltar um número em caso de falha é inofensivo). Em retry de upload incerto, consulta antes por nome/ID e usa `files.update` (nunca `files.create` cego) para evitar duplicatas.
  - **Se o arquivo faltar/não abrir** (reinstalação): novo *enrollment* (novo `vault_device_id`), HWMs reconstruídos por *trust-on-first-use* com aviso. O Cofre **só sincroniza enquanto destrancado**.

### 7.3 Argon2id e Orçamento de Memória
- **Padrão:** `m = 64 MiB`, `t = 3`, `p = 1`. **Calibração:** ajusta apenas `t` (≤ 10) para ~500 ms; **`m` nunca excede 64 MiB automaticamente**. `m` até 256 MiB só por **opt-in "somente desktop"** com aviso.
- **Execução:** o Argon2id roda em **thread de segundo plano com progresso e cancelamento** (nunca na thread de UI ⇒ sem ANR), e o Spike S6 mede em build **release** (builds de depuração são 10–30× mais lentos). Como `prctl(PR_SET_DUMPABLE, 0)` é resetado em `execve()`, `cerne-indexer-worker` o reaplica no startup (`RLIMIT_CORE = 0` é herdado). O Spike S1/S2 confirma que isso não interfere em `WebKitWebProcess`/`bwrap`/`systemd-run`. Nota: não protege contra malware same-UID persistente. Se a derivação ultrapassar ~3 s no dispositivo de menor capacidade previsto, o app avisa.
- **Android:** antes do Argon2id libera caches dos leitores, consulta `ActivityManager.getMemoryInfo()`/`lowMemory` e, se insuficiente, mostra erro orientado em vez de arriscar OOM.

### 7.4 Subchaves
```
file_key         (kind 1,2,3) = BLAKE3::derive_key("cerne-vault-container-v1", DEK || header_64B)
    name_key                      = BLAKE3::derive_key("cerne-vault-name-key-v1", DEK)
    cat_name / read_name          = BLAKE3::derive_key("cerne-vault-cat-name-v1" | "cerne-vault-read-name-v1", name_key || vault_device_id)[..16]
staging_key                   = BLAKE3::derive_key("cerne-vault-staging-v1",   DEK)
staging_file_key (kind 4)     = BLAKE3::derive_key("cerne-vault-staging-container-v1", staging_key || header_64B)
state_key                     = BLAKE3::derive_key("cerne-vault-state-v1",     DEK)
```
Como a chave de cada arquivo incorpora **todo o cabeçalho de 64 B** (inclui `kind`, `object_id`, `seq`, `nonce_base`), cada arquivo gravado tem **chave única** e o staging (kind 4) tem domínio de chaves distinto dos blobs remotos.

### 7.5 Contêiner Único (blobs, catálogos, progresso e staging) — formato **v1**
- **Cabeçalho fixo de 64 bytes, em claro, TODOS autenticados no AAD:**
  `magic (4) || format_version u16 || kind u8 || flags u8 (=0) || dek_id u32 (=1) || chunk_size u32 (=65536) || nonce_base (24) || object_id (16) || seq u64`.
  - `kind`/magic: **1 = blob `CVLT`**, **2 = catálogo `CVCT`**, **3 = leitura `CVRD`**, **4 = staging local `CVSG`**.
  - `object_id` = `blob_uuid` (kind 1), **`cat_name` (kind 2), `read_name` (kind 3)** — *nunca `vault_device_id` em claro no cabeçalho!* — ou UUIDv4 (**32 chars hex = 16 B**) igual ao `<random>` de `vault_staging/<random>.enc` (kind 4). Assim o casamento `nome == object_id` é literal em todos os kinds e `catalog/` não se correlaciona com `reading/` pelo cabeçalho; `vault_device_id` fica **apenas dentro do payload cifrado**. `seq` = 0 em blobs/staging e contador monotônico por dispositivo em catálogo/leitura (seu valor em claro expõe contagem de commits — documentado na Seção 7.10). O leitor **confere `object_id` com o nome do arquivo** (impede *swap* entre arquivos/dispositivos/papéis).
  - **`nonce_base` é gerado por CSPRNG a cada gravação** (nunca reaproveitado).
- **Validação antes de alocar:** `magic` coerente com `kind`, `format_version == 1`, `flags == 0`, `dek_id == 1`, `chunk_size == 65536`; para kinds 2 e 3, **teto de *plaintext*** de 30 MiB (catálogo) / 3,8 MiB (leitura) checado **antes de gravar**, e **teto físico cifrado** de `32 MiB + 16 KiB` / `4 MiB + 4 KiB` checado nos metadados do Drive **antes de baixar**/alocar (acomoda overhead de Padmé + tags Poly1305). Qualquer divergência rejeita o arquivo.
- **Plaintext lógico:** `P = content_len u64 LE (8 B) || conteúdo || zeros`. O comprimento real fica no **primeiro chunk** e **dentro do texto cifrado**. `|P| = L' = max(Padmé(8 + len), 4096)`. Arquivo de 0 B ⇒ `|P| = 4096`. O **tamanho do arquivo no Drive determina `|P|`**, logo o leitor usa **`content_len.checked_add(8)`** (evita overflow/wrap com `u64::MAX`) e confere **`8 + content_len <= |P|` e `|P| == max(Padmé(8 + content_len), 4096)` logo após ler o chunk 0**, rejeitando divergências.
- **Chunks:** `P` é cortado em chunks de **65536 bytes de plaintext** (ciphertext = plaintext + 16 B de tag); o último tem 1..65536 bytes (nunca vazio) e `is_final = 1`. `nonce_i = nonce_base XOR (i u64 LE em 24 B)`; **`AAD_i = header_64B || i u64 LE || is_final u8`**.
- **Leitura:** chunks não finais têm exatamente 65536 bytes de plaintext; **após o chunk final deve haver EOF**; a geometria do tamanho físico `S` é validada (`S >= 64 + 17`, sem bytes sobrando, último chunk `1..=65536` + 16 B de tag) e **cada chunk contendo padding**, quando lido, deve ter os bytes de padding zerados. **Leitura aleatória** (`Read + Seek`, cada chunk autenticado ao ser acessado) alimenta `PDF.js` (comprimento total vem do chunk 0) e o leitor ZIP do EPUB.
- **Padmé** (`e = floor(log2(L))`, `s = floor(log2(e)) + 1`, `lastBits = e - s`, arredondamento para cima ao múltiplo de `2^lastBits`; com piso de 4096 B) limita o vazamento sobre `8 + len` a **≤ 6,25% para `len ≥ 4089 B`** (sobre `len` puro: ≤ 6,44%; e ≤ 3,13% a partir de `len ≥ 65 529 B`); os ~12% clássicos só ocorreriam abaixo do piso, onde o próprio piso de 4096 B domina. Nota para revisão externa: `is_final` vai autenticado em `AAD_i` (em vez de um byte separado do nonce como no STREAM canônico), o que é equivalente sob `nonce_i` único + tag Poly1305. Para `download_range` remoto, o chunk `i` inicia no offset físico `64 + i × 65 552` bytes.

### 7.6 Catálogo e Progresso de Leitura — Merge Determinístico
- **Conteúdo do catálogo** (`enum CatalogEnvelope { V1(CatalogV1) }` em `postcard` — tag de versão **interna**, independente do `format_version` do contêiner — dentro de `kind=2`): `vault_device_id: [u8; 16]`, `device_label` (rótulo humano cifrado, p.ex. "Pixel 8"), `entries: [Entry]`. Após decifrar, valida-se `BLAKE3("cerne-vault-cat-name-v1", name_key || vault_device_id)[..16] == header.object_id`. **Entry:** `entry_uuid`, `logical_path`, `path_hlc`, `head_blob_uuid`, `head_blob_drive_id` (dica de download; a busca por nome `<uuid>.enc` em `vault/blobs/` é o *fallback*), `content_hlc`, **`history: [blob_uuid; ≤ 64]`** (versões *commitadas* anteriores, mais recentes primeiro) e `deleted: Option<{deleted_after_blob, hlc}>`.
- **HLC:** `(wall_ms u64, counter u32, node = vault_device_id)`, ordem lexicográfica total, regra padrão de atualização; relógios recebidos > 24 h à frente do local são **limitados apenas ao avançar o gerador HLC local** (e sinalizados) — **nunca** durante a comparação de entradas no merge, preservando convergência determinística entre dispositivos.
- **Descendência (grafo dirigido por catálogo, nunca união plana):** cada catálogo fornece cadeias dirigidas `head -> history[0] -> history[1] -> ...`; `x` descende de `y` se existir caminho dirigido de `x` até `y` nesse grafo. Em tombstone, `head_blob_uuid = deleted_after_blob` e **`history` é preservado** (limpá-lo faria dispositivos atrasados ressuscitarem o item). **Heads concorrentes** = nós maximais incomparáveis.
- **Ordem determinística das regras:** **(1) Edit-vs-Delete → (2) Edit-vs-Edit → (3) Rename → (4) Create-vs-Create (incluindo colisões recursivas de sufixo)**.
  1. **Edit-vs-Delete:** o *tombstone* `deleted_after_blob = X` **só vence** se **todas** as heads vivas forem `X` ou ancestrais de `X`; havendo head que descende de `X` ou concorrente a `X`, **a edição vence** (item ressuscitado).
  2. **Edit-vs-Edit:** havendo >1 head maximal viva, a de maior `(content_hlc, head_blob_uuid)` permanece no `entry_uuid` original; cada perdedora vira **entrada de conflito** com `entry_uuid = BLAKE3::derive_key("cerne-vault-conflict-id-v1", entry_uuid_16B || loser_blob_uuid_16B)[..16]` (entradas de 16 B crus) (bits de versão UUIDv4 `0x4_` no byte 6 **e** variante RFC 4122/9562 `10xx` no byte 8), **`logical_path` = caminho *da própria versão perdedora* com sufixo `(conflito-<8 hex de loser_blob_uuid>)` antes da última extensão; dotfiles/sem extensão levam o sufixo ao final; imutável para aquela versão ⇒ convergência exata mesmo após renomeações posteriores), e **herda `content_hlc` e `path_hlc` da versão perdedora** (nunca `now()`).
  3. **Rename:** o `logical_path` vem da entrada de maior `(path_hlc, logical_path)` lexicográfico (desempate determinístico; renomear e editar se compõem).
  4. **Create-vs-Create:** `entry_uuid`s distintos com o mesmo `logical_path` vivo: vence o de menor `(path_hlc, entry_uuid)`; o outro recebe sufixo determinístico `(conflito-<8 primeiros hex de entry_uuid>)` (persistido como rename para não "saltar de volta" quando o vencedor for renomeado/apagado; repete com contador se colidir novamente). `logical_path` segue as mesmas regras da Zona Pública (NFC, proíbe `/` inicial, `..`, `\0` e controles).
  5. **Horizonte de histórico (efeito documentado):** se a ancestralidade comum estiver além de 64 versões, a relação é tratada como **concorrente**. Consequência conservadora, **sem perda de dados**: um dispositivo offline por > 64 commits pode produzir um conflito a mais e, no caso de um tombstone, **ressuscitar** um item apagado (como conflito), nunca apagar algo editado.
- **Pontos de commit:** blobs e catálogos só são publicados em **commits** (fechar arquivo, trancar, salvar explicitamente ou ≥ 5 min desde o último commit), o que mantém `history` curto (Seção 7.9).
- **Progresso de leitura (`kind=3`, `ReadingV1`):** `{vault_device_id: [u8; 16], items: [{entry_uuid, position_ref, percent, updated_hlc}]}` (cross-check `BLAKE3("cerne-vault-read-name-v1", name_key || vault_device_id)[..16] == header.object_id`); merge *last-write-wins* por `updated_hlc` por `entry_uuid`.
- **Anti-rollback e anti-swap:** `kind`, `object_id` e `seq` no AAD (e `object_id` confere com o nome), comparados ao HWM de `vault_state.enc` (Seção 7.2). Risco residual aceito: um dispositivo recém-instalado (sem HWM) não detecta um rollback pré-existente; o modelo de ameaça assume que quem controla a conta do Drive pode **negar serviço/apagar/regredir**, mas **não ler nem forjar conteúdo**.
- **Tamanho e serialização:** UUIDs são serializados em `postcard` como **`[u8; 16]`** (nunca `String`). Com `history` cheio (64 × 16 B = 1 024 B) cada `Entry` ocupa ≈ **1,2 KiB** (com `history` curto, ≈ 200 B). Logo o teto de *plaintext* de **30 MiB** (físico ≤ `32 MiB + 16 KiB`) comporta **≈ 25 600 entradas** com histórico cheio (ou >100 000 com histórico curto); leitura ≤ 4 MiB. A UI exibe aviso a partir de 70% do teto. **Compactação de tombstones (v1.0):** `deleted` antigos (> 90 dias sem conflito local) podem ser podados pela ação **"Consolidar Cofre"** (com confirmação); se um dispositivo > 90 dias offline ressuscitar uma entrada cujo blob já foi coletado pelo GC, a UI marca o item como **"blob indisponível"** (não trava o merge).
- **Ordem de upload/download:** envia **blob → catálogo** (o catálogo nunca referencia blob ausente); baixa **catálogo → blobs**.

### 7.7 Rotação de DEK (fora do v1.0, ADR-3) e "Recriar Cofre"
A rotação em duas fases com key-ring será especificada em ADR próprio na v1.x; `dek_id` (=1) já está no cabeçalho e no contêiner para evolução sem quebra. **Compromisso da DEK ou revogação de credenciais antigas ⇒ "Recriar Cofre":**
1. Destranca o Cofre atual e **exporta o plaintext** (ou importa direto para o novo).
2. Cria um **novo Cofre**: novo `vault_id`, novo salt/senha/Recovery Key/DEK; **após confirmação, envia a pasta `vault/` antiga à lixeira PRIMEIRO e só depois cria a nova `vault/`** (`header_version = 1`), evitando corrida com `ensure_root_layout()` (que elege por menor `createdTime`).
3. **Reseta o estado local:** apaga `vault_state.enc`, `vault_header.cache`, `vault_staging/` e todos os HWMs do `vault_id` antigo (os HWMs são **chaveados por `vault_id`**, portanto um novo Cofre com `header_version = 1` não é rejeitado).
4. Outros dispositivos detectam a **troca de `vault_folder_id`** (guardado em `vault_state.enc`) ou, após decifrar um header `header_version = 1`, o **`vault_id` diferente** (exigindo confirmação explícita antes de aceitar), e exibem **"Cofre recriado"**, oferecendo apagar o estado local do Cofre antigo e fazer novo *enrollment*.

### 7.8 GC de Blobs e Consolidação
- **Quem está vivo:** um blob é **vivo** se for `head_blob_uuid` de uma entrada viva em algum catálogo conhecido ou se estiver entre as **5 versões anteriores** mais recentes do `history` dessa entrada (versões recuperáveis; os `blob_uuid` mais antigos permanecem no `history` apenas como identificadores de ancestralidade, sem blob).
- **Pré-condição obrigatória:** o GC só executa se **100% das páginas de `vault/catalog/` forem listadas e todos os catálogos presentes forem baixados, decifrados e autenticados sem erro**; qualquer falha aborta o GC (evita classificar blobs de outro dispositivo como órfãos).
- **Descoberta por listagem (sem depender do catálogo):** o GC **lista `vault/blobs/` paginado via `list_children`** (`id`, `name = <blob_uuid>.enc`, `createdTime`) e subtrai o conjunto de vivos. O que sobra é **órfão** (inclui blobs substituídos e blobs de uploads interrompidos antes do catálogo, que não têm entrada em nenhum catálogo). `head_blob_drive_id` é só uma dica de download.
- **Quarentena:** o órfão recebe `orphan_since` (em `vault_state.enc`, medido com `server_time()` — cabeçalho `Date` — para resistir a relógio local adulterado) e permanece **90 dias** (alinhado aos tombstones públicos) antes da lixeira. Blobs com `createdTime` < 7 dias **nunca** são coletados (blob enviado e catálogo ainda não, por queda).
- **Dispositivos descartados/perdidos:** o catálogo de um `vault_device_id` inativo continua sendo mesclado (mantém seus blobs vivos). A ação **"Consolidar Cofre"** (destrancado, com confirmação) exibe cada `vault_device_id` com seu **`device_label`** e último `seq`/data, publica no catálogo do dispositivo atual o estado mesclado e **move para a lixeira** os catálogos/leituras dos IDs marcados. **Se um dispositivo ainda ativo encontrar o próprio catálogo na lixeira**, ele faz novo *enrollment* (novo `vault_device_id`) e republica seu catálogo completo. Dispositivo > 90 dias sem sincronizar exige reconciliação completa do Cofre antes de qualquer GC.

### 7.9 Edição, Staging e Cadência
Edições do Cofre usam **staging local** em `vault_staging/<random>.enc` (contêiner **`kind=4`, magic `CVSG`**, chave `staging_file_key` derivada de `staging_key` ⇒ **protegido pela senha-mestra, não apenas pelo SO**), com *debounce* de 30 s. **Só viram blob na nuvem em ponto de commit** (Seção 7.6). O staging é apagado após o commit e na recriação do Cofre; só é decifrável com o Cofre destrancado.

### 7.10 Higiene, Logs e Riscos Residuais
- **Rust:** chaves e catálogo decifrado `ZeroizeOnDrop`; `mlock` best-effort **apenas em arena dedicada alinhada a página** para chaves de 32 B (evita que `munlock` de uma chave destrave a página compartilhada com outra; o buffer de 64 MiB do Argon2id não é travado); Linux: `prctl(PR_SET_DUMPABLE, 0)` e `RLIMIT_CORE = 0` **desde a inicialização do processo principal em builds release** (Seção 2; protege também tokens OAuth e a senha digitada contra `ptrace`/`/proc/<pid>/mem` do mesmo UID); `ZeroizeOnDrop` exige tipos `Zeroizing<T>` não-`Copy` em todo o caminho de chaves (inclusive chamadas a `derive_key`/AEAD); `mlock` atua em granularidade de página. **Não existe equivalente de `FLAG_SECURE` no Linux** (Wayland/X11): capturas de tela do Cofre aberto não são bloqueáveis (documentado).
- **Limite honesto:** esses controles **não protegem o `WebKitWebProcess`** (Linux) nem o heap V8/JavaScriptCore, onde o plaintext decifrado existe no DOM/JS; senha e textos passam por `ArrayBuffer`/`Blob` revogados ao trancar. **Risco residual aceito e documentado.**
- **Auto-lock:** timeout (5 min), `PrepareForSleep` (logind) no Linux e, no Android, **`ACTION_SCREEN_OFF`**, timeout e **`onStop` com período de carência** (`vault.android_grace_secs`, padrão 60 s). Navegações **esperadas** (seletor SAF, `ACTION_VIEW` autorizado, `isChangingConfigurations`, multi-janela) **suspendem o gatilho de `onStop`**, ficando sujeitas ao teto `vault.external_open_max_secs` (padrão 600 s), ao final do qual o Cofre tranca e `vault_tmp/` é limpo.
- **Logs, clipboard e notificações:** a defesa é **estrutural** (`Redacted<T>`, `VaultPath`, `clippy::disallowed_types` nos módulos do Cofre, testes de CI varrendo logs, erros IPC opacos). **Notificações** nunca incluem nomes/trechos do Cofre (apenas texto genérico); **clipboard** usado para copiar a Recovery Key/senha é limpo após 30 s (`EXTRA_IS_SENSITIVE` no Android 13+).
- **Abertura externa de item do Cofre (desativada por padrão, somente leitura, modal obrigatório):** Android: `FLAG_GRANT_READ_URI_PERMISSION` apenas; o modal também avisa que apps leitores externos podem manter **cópias em cache, listas de recentes e backups em nuvem próprios**, fora do controle do Cofre. Linux: diretório `0700`, arquivo `0400`; o modal avisa sobre `~/.local/share/recently-used.xbel`, autosave/lock/backup de LibreOffice/OnlyOffice e *thumbnailers*. Extração só em `<app_cache>/vault_tmp/` (rastreio **em RAM**), limpeza ao fechar a sessão, ao trancar/timeout e **incondicionalmente na próxima inicialização**.
- **Riscos residuais documentados:** (i) **timestamps do Drive** permitem correlacionar blobs/catálogos e estimar cadência/volume, contagem e distribuição aproximada de tamanhos (1 blob = 1 arquivo) e contagem de dispositivos (mesmo com nomes distintos derivados por `kind`); (ii) **parâmetros Argon2, `header_version` e histórico de `.hdr` imutáveis** são públicos; (iii) NAND/SSD não garantem apagamento físico; (iv) teclados de terceiros podem ignorar `NO_PERSONALIZED_LEARNING`.

---

## 8. Estrutura do Repositório (Monorepo)

```text
cerne/
├── Cargo.toml / Cargo.lock            # Workspace (lockfile versionado) + deny.toml (cargo-deny: licenças AGPL/GPL-compatíveis; TLS via `rustls`; preservar `LICENSE`/notices das dependências embutidas nos binários `pdfium-binaries`)
├── .github/workflows/                 # CI: Linux, Android (desde a Fase 1), fuzz noturno, invariantes, readelf 16 KB (ABIs 64 bits), cargo-deny, gate `cargo tree` (`src-tauri` nunca depende de `extractors`/`extractor-runtime`/`epub-sanitize`/`pdfium-render`/`calamine`/`zip`/`quick-xml`/`lightningcss`), `zipalign -c -P 16 -v 4` no APK final, auditoria de licenças/vulnerabilidades npm (`frontend/`)
├── crates/
│   ├── core-domain/ storage-db/ vault-crypto/ sync-engine/ gdrive-provider/
│   ├── extractor-runtime/ extractors/ epub-sanitize/  # APENAS no processo de extração isolado
│   ├── indexer/                       # orquestração da fila (processo principal)
│   ├── core-headless-ffi/             # cdylib JNI do ExtractorService isolado (Android)
│   └── indexer-worker/                # binário cerne-indexer-worker (Linux)
├── src-tauri/                         # shell Tauri v2 (commands, Response raw, CSP); gen/android/ é gerado — não editar
├── patches/android/                   # patches versionados (IME, wry) + apply-android-patches.sh verificado no CI
├── plugins/
│   ├── tauri-plugin-oauth-gdrive/  tauri-plugin-external-open/  tauri-plugin-idle-indexer/
│   └── tauri-plugin-vault-guard/      # Kotlin: FLAG_SECURE, política do WebView (cache/arquivo/conteúdo), auto-lock, manifest anti-backup
├── scripts/                           # fetch-pdfium.sh + pdfium.lock, tessdata.lock
├── frontend/                          # Svelte 5 + TS + Vite (readers, rotas, Vitest, WebdriverIO)
├── docs/                              # spikes.md, oauth-setup.md, ADRs, modelo de ameaças, vetores de teste do contêiner
└── tests/                             # integração (MockSyncProvider, invariantes, vetores cripto)
```

---

## 9. Estratégia de Testes e Qualidade

1. **Rust (unitários/propriedade):**
   - `vault-crypto`: **vetores de teste publicados** do contêiner; chunk adulterado/truncado/reordenado/EOF extra; cabeçalho adulterado (qualquer um dos 64 B) rejeitado **antes de alocar**; `|P|` inconsistente com o tamanho do arquivo; arquivo de 0 B e fronteiras 65535/65536/65537 B; **Padmé acima de 4 KiB e nas fronteiras reais de bucket** (`10 232/10 233 B` → `10 240/10 752`, `32 760/32 761 B` → `32 768/34 816`, `65 528/65 529 B` → `65 536/67 584`, `67 576/67 577 B` → `67 584/69 632`) e piso de 4096 B (`100/101 B`); *swap* de `kind`/`object_id`; rollback de `seq` e **`seq` igual com `digest` diferente**; **frescor de `nonce_kek`/`nonce_rec` em todo novo header e de `salt` na troca de senha (na troca só de Recovery Key via `session_kek`, `salt` e `params` permanecem iguais)**; header: AAD alterado, tamanho ≠ 226 B, nome divergente do `header_version` binário, **downgrade por renomeação de arquivo antigo**, parâmetros fora dos limites (incl. `p=0`), duas trocas de senha concorrentes, Recovery Key (checksum, troca); "Recriar Cofre" com HWMs por `vault_id`.
   - Merge do Cofre: **propriedade** (qualquer ordem de merge entre N dispositivos converge para o mesmo estado e as mesmas `entry_uuid`/caminhos/HLCs de conflito); múltiplos commits offline **sem falso conflito**; Edit-vs-Delete (X/ancestral/descendente/concorrente); Create-vs-Create; horizonte de 64 (incluindo ressurreição como conflito); GC de blobs por **listagem** (órfão de upload interrompido, blob substituído, fronteira 5ª vs 6ª versão anterior do `history`); consolidação e re-enrollment após catálogo na lixeira.
   - `extractors`/`epub-sanitize`: corpus real, PT-BR, corrompidos, **ZIP/Zstd bombs**, `sharedStrings.xml` gigante, entidades XML, XHTML **não bem-formado**, EPUB com `<script>`/URLs externas/SVG e **CSS hostil** (`@import`, `url()`, `expression`), PDFs com 5 000+ páginas e timeout.
   - `sync-engine` com `MockSyncProvider`: Edit-vs-Edit, Edit-vs-Delete (ambas direções), Create-vs-Create, apagar+recriar < 90 dias, rename-vs-edit, permutação cíclica de nomes, subpastas duplicadas concorrentes (BFS) e pasta perdedora na lixeira com filhos, **pasta excluída com edição concorrente**, `trashed` vs `removed`, **ordem pasta→arquivo e FK diferida**, `startPageToken` inválido, guarda pós-upload (incl. head posterior e revisões coalescidas), limite de 200 revisões fixadas, upload resumível (`404/410`, 256 KiB), offline > 90 dias, GC com conflito aberto/resolvido, `invalid_grant`, `state` inválido, **`outbox` causal (UPLOAD→TRASH→UPLOAD, TRASH→UNTRASH→TRASH, reading_state em rajada)**, logout/troca de conta (limpeza completa).
2. **Fuzzing (`cargo-fuzz`, noturno):** extratores, `epub-sanitize`, parsers de header/contêiner/catálogo.
3. **Invariante de Segurança (CI obrigatório):** segredos conhecidos (nome + conteúdo) no Cofre percorrem abertura externa, staging, commit, sync e trava; valida ausência de substring secreta em `library.db`, **`-wal`/`-shm`**, `files_fts*`, `.meta/index_cache/`, `appProperties`, logs, cache/armazenamento do WebView, `app_data`, **`cacheDir`/`filesDir`/DataStore (Android)**, `external_open_sessions`, **`vault_state.enc`, `vault_header.cache` e `vault_staging/` (só ciphertext ou dados públicos)**, nomes/tamanhos exatos remotos, notificações e área de transferência; **`vault_tmp/` vazio após trava e após reinício**; ausência de *core dump*; `allowBackup="false"` no **manifest mesclado pós-Gradle**.
4. **Isolamento (CI):** o extrator isolado **não consegue** abrir `library.db`, criar sockets de rede nem ler o diretório do app (teste de integração por plataforma); **gate `cargo tree`**: `src-tauri` não depende de `extractors`/`extractor-runtime`/`epub-sanitize`/`pdfium-render`/`calamine`/`zip`/`quick-xml`/`lightningcss`.
5. **Desempenho e Escala:** corpus de **5 000 documentos / ≈ 800 MiB de texto**: busca p95 < 100 ms; reindex por `rowid` sem degradação linear; **`library.db` ≤ 2,2× o texto (`800 MiB × 2,2 ≈ 1,72 GiB`, abaixo do teto padrão de 2 GiB do desktop)**; renomear pasta com 5 000 arquivos reescreve só `files_fts_meta`; política de `SKIPPED_BY_BUDGET`; pico de RAM do extrator; Argon2id (64 MiB) em perfil Android ≤ 3 GiB com leitor aberto.
6. **Contrato Drive/OAuth (job manual/noturno, conta real; nunca em PR):** limite de 124 B, `changes.list` (`removed`/`trashed`) com a máscara `fields` exata, coalescência, `keepRevisionForever` no upload, poda de pins, expiração/renovação do `refresh_token` nos clientes Desktop e Android (incl. SHA-1 de Play App Signing quando aplicável).
7. **Frontend/E2E:** Vitest (unidade); **Linux:** WebDriver (`tauri-driver` + **WebdriverIO/`@wdio/tauri-service` ou Selenium** — Playwright não conecta ao `WebKitWebDriver` no Linux) com PDF.js via `invoke` raw (concorrência/abort) e EPUB sanitizado (cliques/paginação no WebKitGTK); **Android:** **Appium 2 (`uiautomator2`)** e testes instrumentados (o `tauri-driver` não suporta Android).
8. **Plataforma real:** Linux (AppImage/nativo, `xdg-open`, inotify, libsecret, worker com Landlock/seccomp, idle em Mutter/X11/Wayland); Android (OAuth Custom Tabs, Keystore, PDF > 50 MB, `FileProvider`/SAF, `ExtractorService` isolado, `FLAG_SECURE`, onStop/grace, rotação de tela, `dataSync`/`onTimeout()` no Android 15, dispositivo/emulador com páginas de 16 KB, `readelf` nas ABIs 64 bits + `zipalign -c -P 16 -v 4`, e **emulador API 26–28** validando fallbacks de `getProcessName()` e `bindIsolatedService`).

---

## 10. Roadmap de Desenvolvimento

*Premissa:* **1 desenvolvedor, ~15–20 h/semana**. Aritmética do **caminho crítico** (0b corre em paralelo): 0a + 1 + 2 + 3 + 4 = 8–10 + 14–18 + 18–24 + 8–10 + 14–18 = **62–80 semanas ≈ 14,5–18,5 meses**; somando **folga de 3–4 meses** (feriados, esperas externas do Google, retrabalho de spikes) o planejamento base é de **≈ 18–22 meses até v1.0**; considerando o risco de plataforma (Tauri v2 Android, `isolatedProcess`, patch `wry`) em ritmo solo de 15–20 h/semana, trabalhar com **janela realista de 24–36 meses** (ou fatiar a Fase 2 em **2a: Sync Linux** e **2b: App Android MVP**). A **revisão criptográfica externa** tem prazo de calendário próprio (6–10 semanas após o *feature freeze* do Cofre, **fora** da soma acima) e depende da decisão de orçamento (Seção 12).

| Fase | Duração | Entregas | Critério de Pronto |
| :--- | :--- | :--- | :--- |
| **0a — Spikes de Plataforma** | 8–10 sem | **S1** Tauri v2 Linux **e** Android (NDK r28+) com `rusqlite bundled`+FTS5+pdfium (`fetch-pdfium.sh`, `readelf` 16 KB nas ABIs 64 bits; **medição do VA real do pdfium** e do cgroup/RSS watchdog). **S2** `ExtractorService` **isolado** (`isolatedProcess`) + JNI + `ParcelFileDescriptor`, e worker Linux com Landlock/seccomp. **S3** `PDFDataRangeTransport` com `invoke` raw concorrente (PDF > 50 MB) no WebView. **S4** `foliate-js` + sanitizador XML/CSS + CSP + `iframe sandbox` **em WebKitGTK e Android WebView** (cliques/seleção/paginação; `<meta>` CSP em XHTML) e leitor ZIP com `Read+Seek`. **S5** patch do WebView (IME, possível fork do `wry`) + política de cache/arquivo/conteúdo + `FLAG_SECURE` + `WebsiteDataManager` efêmero no Linux. **S6** Argon2id 64 MiB (build release) em Android de entrada, em thread de fundo. | Resultados (tempos, tamanhos, falhas, decisão do `sandbox`) em `docs/spikes.md`; **spike reprovado revisa esta arquitetura antes da Fase 1.** |
| **0b — OAuth (trilha paralela)** | 2–3 sem de trabalho (+ espera) | **S7** OAuth PKCE (+`state`) nos clientes Desktop e Android (*Testing*), URI scheme/App Links, SHA-1 por chave; início do processo A/B/C (incl. decisão sobre domínio). | Login/refresh nos dois clientes; decisão A/B/C registrada; **não bloqueia** a Fase 1. |
| **1 — Núcleo Local e Busca (Linux) — v0.1** | 14–18 sem | Workspace, `storage-db`, editor MD, leitores EPUB/PDF, extratores com limites, **processo de extração isolado já com Landlock/seccomp**, `epub-sanitize`, fuzz. **CI Android desde aqui.** | Biblioteca mista importada; busca p95 < 100 ms; fuzz sem crash; teste de escala e de isolamento aprovados. |
| **2 — Sync Drive e Conflitos + App Android — v0.2 (MVP)** | 18–24 sem | `gdrive-provider`, `drive_folders`, `outbox` causal, eleição de pastas, todos os conflitos, guarda pós-upload, pins de `.md`, cache `.txt.zst`, OAuth em produção (A/B/C), app Android (leitura/edição/busca/importação SAF com `dataSync`). | Edição MD/leitura EPUB entre Linux e Android sem perda; colisões preservam versões; **OAuth em produção** operante (ou Plano C documentado). |
| **3 — Indexação Ociosa, Edição Externa e GC — v0.3** | 8–10 sem | Indexação ociosa Android/Linux, edição externa, GC completo, hardening adicional. | Planilha editada externamente reindexa e sincroniza; indexação ociosa sem WebView. |
| **4 — Cofre E2EE — v1.0** | 14–18 sem | `vault-crypto` (7.1–7.10), headers imutáveis, contêiner, merge determinístico, `vault_state.enc`, staging, `vault-guard`, "Recriar Cofre", limpeza crash-safe, distribuição (Seção 11). | Invariante 100%; testes negativos/de propriedade aprovados; Recovery Key validada. **Rótulo "estável" do Cofre só após a revisão criptográfica externa** (v1.0 pode sair como "Cofre beta" se a revisão atrasar). |
| **5 — OCR opcional — v1.x** | 6–8 sem | Tesseract (feature `ocr`) em 3 ABIs, `por`+`eng`. | PDF escaneado indexável; APK sem `ocr` inalterado. |
| **v1.x — Rotação de DEK / F-Droid oficial / Play** | a definir | ADR de rotação em 2 fases; PDFium a partir do código-fonte (F-Droid oficial); Play Store. | — |

---

## 11. Distribuição, Atualização e Portabilidade

- **Linux:** AppImage (+`AppImageUpdate`), `.deb`/`.rpm`, AUR; Flatpak só após validar o `DocumentPortal`. Artefatos assinados (minisign/GPG) + `SHA256SUMS`.
- **Android (v1.0):** **GitHub Releases** (APK assinado com chave própria) e **repositório F-Droid próprio hospedado em GitHub Pages** (custo R$ 0; permite binários pré-compilados). **F-Droid oficial fica para a v1.x:** exige build *a partir do código-fonte* (inclusive PDFium, inviável no curto prazo) e rotularia o app com `NonFreeNet`; além disso a assinatura pelo F-Droid altera o SHA-1 do OAuth. **Google Play** opcional, com `targetSdk` vigente, *Data Safety*, política de privacidade, páginas de 16 KB e SHA-1 do Play App Signing registrado.
- **Atualização:** AppImageUpdate/gerenciador de pacotes (Linux); atualizador do repositório F-Droid próprio/Play (Android); migrações por `user_version` com backup via **SQLite Online Backup API** (Seção 4). Cliente mais antigo que os dados abre em **modo somente-leitura** (banco) ou recusa escrita (`format_version` do Cofre/artefatos maior que o suportado).
- **Exportação:** "Exportar tudo" grava a Zona Pública com nomes lógicos (sanitizados/deduplicados), o **Cofre decifrado** (com confirmação) e um manifesto JSON. `library.db` é cache reconstruível.
- **Cadência de sync (padrão):** pull incremental ao abrir o app/voltar ao foco, a cada 15 min enquanto em primeiro plano (debounce de 5 s após edição local) e botão manual "Sincronizar agora"; no Android, sync periódico opcional via `WorkManager`.
- **Recuperação de `SQLITE_CORRUPT`:** quarentena do banco corrompido + recriação limpa (`library.db` é reconstruível a partir do Drive/arquivos locais).
- **Versionamento de formatos:** `format_version` em todo artefato persistente (contêiner, header, `vault_state`, `.txt.zst` via `fmt`, `reading_state` JSON).

---

## 12. Decisões (ADRs), Riscos e Pendências

| Área | Risco | Mitigação | Seção |
| :--- | :--- | :--- | :--- |
| Tauri v2 + Android + FFI | Build NDK/Gradle/JNI; WebView por plataforma | Fase 0a (S1–S6); patches versionados; CSP única | 2, 10 |
| XSS/exfiltração via EPUB | Conteúdo hostil | Sanitização + CSP herdada + meta CSP + sandbox condicional (S4 em Linux e Android); sem `libfile` | 2 |
| Parser nativo (pdfium) | CVEs; sem sandbox forte | **Extração em processo isolado** (Android: `isolatedProcess` sem DB/rede/Keystore; Linux: Landlock+seccomp **desde a Fase 1**); limites de páginas/tempo/RSS; limites declarados | 2, 5 |
| Cofre: tamanho/metadados | Vazamento por tamanho/tempo/ID | Padmé com `content_len` cifrado; UUIDv4; `vault_device_id` aleatório; `appProperties` vazio; risco temporal documentado | 7 |
| Cofre: rollback/swap/header | Atacante com escrita no Drive | Headers imutáveis totalmente autenticados; `kind/object_id/seq` no AAD; HWM; sem downgrade silencioso | 7.2, 7.5, 7.6 |
| Cofre: merge | Falso conflito/duplicatas | Histórico de ancestrais, IDs de conflito determinísticos, commits em pontos | 7.6 |
| Cofre: estado local | Staging só pelo SO | `vault_state.enc`/`vault_staging/` com chaves derivadas da DEK | 7.2, 7.9 |
| Rotação de DEK | Complexidade/deadlock | **Removida do v1.0**; "Recriar Cofre"; `dek_id` reservado | 7.7 |
| Perda de dados no sync | Path único vs tombstone; Create-vs-Create; subpastas | Índice parcial; regras por caso; `drive_folders`; `outbox` com recuperação | 3, 4, 6 |
| Revisões/TOCTOU | Sem CAS | `keepRevisionForever` no upload; poda online; guarda *best-effort* declarada | 6 |
| OAuth/distribuição | 7 dias em *Testing*; Brand Verification; SHA-1 por chave; mesmo projeto | Planos A/B/C; um cliente por chave de assinatura; F-Droid próprio | 6, 11 |
| FTS5/escala | Tamanho 2×; SQLite do sistema | `bundled`; orçamento; `auto_vacuum`; teste de escala coerente | 4, 9 |
| Argon2id Android | OOM | `m` fixo 64 MiB; checagem de memória | 7.3 |
| ZIP/Zstd/`sharedStrings` | DoS por entrada hostil | Pré-validação streaming; tetos; hash do cache | 5 |
| Backup Android / WebView | Vazamento | `allowBackup=false`; política global do WebView; teste no manifest mesclado | 2, 9 |
| Escopo e prazo | Fases ambiciosas | Estimativas ≈ 2× com folga; MVP v0.2; OCR e rotação adiados; revisão externa em calendário próprio | 10 |
| `outbox` | Coalescência não-causal perderia dados | Substituição explícita de operações obsoletas na mesma transação; UPSERT só para ops de estado desejado | 4 |
| GC de blobs do Cofre | Órfãos sem entrada no catálogo | Varredura por `list_children` + quarentena de 90 dias | 7.8 |
| Custo R$ 0 vs OAuth | `github.io` não é domínio autorizado | Planos A/B/C com expectativa honesta; domínio é o único gasto opcional | 6 |
| Revogação de credenciais do Cofre | Troca de senha/Recovery Key não revoga headers antigos | Declarado na UX; "Recriar Cofre" | 7.2, 7.7 |

### ADRs
1. **Sem `libfile` (ADR-1):** tudo por IPC → `blob:`; evita esquema cross-origin no Android e CSP por plataforma.
2. **Extração em processo isolado (ADR-2):** pdfium/parsers fora do processo que detém tokens/DEK/banco; Android com `isolatedProcess` (sandbox real, sem acesso a arquivos além do fd), Linux com Landlock+seccomp.
3. **Rotação de DEK adiada (ADR-3):** custo/risco (deadlock multi-dispositivo, catálogos de dispositivos inativos) superam o benefício no v1.0; "Recriar Cofre" cobre o compromisso.
4. **Formato próprio vs `age` (ADR-4):** `age` não oferece padding, AAD ligando nome/papel/`seq`, nem merge/anti-rollback por arquivo; adota-se **a mesma construção STREAM** com extensões mínimas, **vetores de teste publicados** e **revisão criptográfica externa** antes de declarar o Cofre estável.
5. **Estado do Cofre com chave derivada da DEK (ADR-5):** remove dependência de Keystore/libsecret e protege staging/estado pela senha-mestra.

### Decisões pendentes do proprietário
1. **Licença:** AGPLv3 (proposta) vs GPLv3 (em app local-first/BYOC sem servidor, a AGPL só protege contra reempacotamento do núcleo como SaaS fechado).
2. **Plano OAuth (A/B/C)** após o Spike S7 (vale adquirir domínio?).
3. **Orçamento da revisão criptográfica externa** antes de declarar o Cofre estável (sem orçamento, o Cofre pode permanecer com rótulo **"beta"** por tempo indeterminado até haver revisão independente voluntária ou financiada).

---

## ADRs de Implementação (v3.5 -> estado atual)

- **ADR-01 — Frontend em React 18 (`app/`):** Em substituição ao esboço inicial `frontend/` em Svelte 5, a interface desktop/web foi implementada em **React 18 + TypeScript + Vite + Tailwind CSS** no diretório `app/`, preservando integralmente o shell Tauri v2, CSP restritiva, `incognito: true`, zero `localStorage` no runtime Tauri (preferências em `app_settings` no SQLite) e isolamento estrito entre Zona Pública e Cofre E2EE.
- **ADR-02 — Gate `cargo tree` em `cerne-desktop`:** `cerne-desktop` (`src-tauri`) mantém **dependência zero** de `extractors`, `extractor-runtime`, `epub-sanitize`, `pdfium-render`, `calamine`, `zip` e `lightningcss`. As crates `quick-xml` (`tauri-utils -> plist -> quick-xml`) e `cssparser` (`tauri-utils -> dom_query -> cssparser` / `selectors`) aparecem apenas transitivamente como dependências internas de `tauri-utils` (nunca em conteúdo de usuário); o gate de CI deve validar a ausência dos crates de extração/sanitização acima e permitir `quick-xml`/`cssparser` exclusivamente sob `tauri-utils`.
