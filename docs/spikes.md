# Fase 0a & 0b — Spikes de Viabilidade (Cerne)

Registro vivo dos *spikes* técnicos exigidos pela Seção 10 de [arquitetura_biblioteca_opensource.md](../arquitetura_biblioteca_opensource.md) (v3.5) **antes** do início da Fase 1.

## Snapshot do Ambiente Local (2026-12-26)

| Ferramenta | Status | Observação |
| :--- | :--- | :--- |
| **Rust (`rustup`)** | Instalado | `stable-x86_64-unknown-linux-gnu` (`1.100.1`). Definir toolchain padrão (`rustup default stable`) ou usar `cargo +stable`. |
| **Node.js / npm** | Instalado | `v24.24.0` |
| **Java** | Instalado | Temurin 17 |
| **Android SDK** | Parcial | `/home/jhosef/Android/Sdk` possui `android-34` e `build-tools 34.0.0`. **Pendente:** instalar **NDK r28+** e `platforms/android-35` (para alinhamento ELF 16 KB). |
| **`sqlite3` (Python)** | Verificado | SQLite `3.54.1` validou o DDL v3.5 (`auto_vacuum = 2`, `WAL`, FTS5 `merge` com `rank`, `ON UPDATE CASCADE`, `CHECK` exclusivo da `outbox`). |

## Checklist de Spikes

- [ ] **S1 — Build Tauri v2 Linux + Android (NDK r28+) + `rusqlite bundled`/FTS5 + `pdfium`**
  - [x] **Linux `rusqlite` *bundled* (`0.32.1`, `libsqlite3-sys 0.30.1`) + FTS5 (`unicode61 remove_diacritics 2`)**: compilado sem warnings; `001_init.sql`, `auto_vacuum = 2 (INCREMENTAL)`, `WAL`, `snippet()`/`bm25()`, `merge` com coluna `rank`, `ON UPDATE CASCADE`, `CHECK` exclusivo da `outbox` e `claim` da `index_queue` validados em `cargo +1.100.1-x86_64-unknown-linux-gnu test --workspace` (7/7 testes OK).
  - [ ] Android NDK r28+ + `pdfium` (`scripts/fetch-pdfium.sh`) + `readelf -l` (`0x4000` nas ABIs 64 bits `arm64-v8a` e `x86_64`) + `zipalign -c -P 16 -v 4` no APK final.
  - [ ] Medir espaço de endereçamento virtual (VA) real do `libpdfium.so` (PartitionAlloc).
  - [ ] Confirmar `PR_SET_DUMPABLE = 0` no Linux com `WebKitWebProcess`, `libsecret`, `xdg-open` e AppImage.
- [ ] **S2 — Processo de extração isolado (`ExtractorService` + `cerne-indexer-worker`)**
  - Android: `android:isolatedProcess="true"` + `ParcelFileDescriptor.createPipe()` (drenagem concorrente > 64 KiB) + fallback API 26–28 (`getProcessName()`).
  - Linux: Landlock + seccomp *allowlist* (decidir zero `openat` pós-init vs Landlock estático) + `systemd-run --user --scope -p MemoryMax=1500M -p MemorySwapMax=0`.
- [ ] **S3 — `PDFDataRangeTransport` + `tauri::ipc::Response` raw (PDF > 50 MB)**
  - Requisições concorrentes + `abort()` no Android WebView e WebKitGTK.
- [ ] **S4 — `foliate-js` + `epub-sanitize` (`quick-xml` `escape-html` + `lightningcss`) + CSP/sandbox**
  - Testar em **WebKitGTK (Linux)** e **Android WebView** (cliques, seleção, paginação, `<meta>` CSP em XHTML vs HTML5 vs origem opaca).
  - Validar RPC reversa `read_plaintext_range` para EPUB do Cofre sem entregar a `DEK`.
- [ ] **S5 — WebView hardening (`incognito: true`, IME flag, `FLAG_SECURE`, `allowBackup=false`)**
  - Confirmar se `tauri://localhost` funciona sob `incognito: true` no WebKitGTK (ou registrar fallback).
  - Validar `dataExtractionRules` (`<cloud-backup>` + `<device-transfer>`) no manifest mesclado pós-Gradle.
- [ ] **S6 — Benchmark Argon2id 64 MiB (build release) em Android de entrada**
  - Executar em thread de fundo com cancelamento e checagem de memória após liberar caches do leitor.
- [ ] **S7 — OAuth PKCE (`+state`) Desktop e Android (trilha paralela, Fase 0b)**
  - Testar ambos os clientes no mesmo projeto GCP (*Testing*) e registrar decisão de publicação (Plano A / B / C).
