# Cerne

**Biblioteca pessoal open source, offline-first e com criptografia ponta a ponta opcional, para Linux e Android.**

O **Cerne** unifica livros digitais, documentos, planilhas e notas próprias em Markdown em um único aplicativo rápido, com busca por conteúdo e sincronização em nuvem usando a **própria conta do Google Drive do usuário** — sem servidores centrais mantidos pelo projeto.

> **Status:** Fase 0a — preparação dos *spikes* de viabilidade de plataforma e fundação do monorepo Rust.  
> **Arquitetura completa (v3.5):** [arquitetura_biblioteca_opensource.md](arquitetura_biblioteca_opensource.md)

---

## Proposta e Princípios

1. **Offline-First:** leitura, edição de Markdown, organização e busca full-text funcionam sem conexão; a sincronização atua de forma assíncrona.
2. **BYOC (Bring Your Own Cloud):** cada usuário conecta seu próprio Google Drive com o escopo não-restrito `drive.file` (sem auditoria paga CASA Tier 2 e sem servidor central).
3. **Separação Estrita de Zonas:**
   - **Zona Pública:** arquivos legíveis no Drive e indexáveis localmente com SQLite FTS5 (conforme regras por extensão configuráveis).
   - **Cofre (Vault):** criptografia ponta a ponta local (**Argon2id + XChaCha20-Poly1305 STREAM + Padmé**) antes do upload, nomes ofuscados na nuvem, zero indexação e zero metadados gravados em `library.db`.
4. **Conservadorismo contra Perda de Dados:** conflitos (`EDIT_VS_EDIT`, `EDIT_VS_DELETE`, `CREATE_VS_CREATE`, renomeações) preservam ambas as versões com resolução determinística e transparente.
5. **Núcleo Portável em Rust:** toda a lógica crítica fica em crates Rust compartilhadas entre **Linux** e **Android** via **Tauri v2**, com parsing de arquivos potencialmente hostis isolado fora do processo principal.

---

## Arquitetura em Resumo

| Camada | Tecnologias |
| :--- | :--- |
| **UI / Leitores** | Svelte 5 + TypeScript + Vite · CodeMirror 6 (Markdown) · `foliate-js` (EPUB sanitizado) · `PDF.js` (streaming via `Response` raw + `Blob`) |
| **Shell Multiplataforma** | Tauri v2 (Linux x86_64/aarch64 & Android `minSdk 26`, NDK r28+ 16 KB) |
| **Núcleo Rust** | `core-domain`, `storage-db` (SQLite *bundled* WAL + FTS5 bipartido), `sync-engine`, `gdrive-provider`, `vault-crypto`, `indexer` |
| **Extração Isolada** | `extractor-runtime` (singleton `Pdfium`), `extractors` (`pdfium-render`, `calamine`, `zip`, `quick-xml`, `csv`), `epub-sanitize`, `core-headless-ffi` (`isolatedProcess` Android) e `cerne-indexer-worker` (Landlock + seccomp no Linux) |
| **Nuvem** | Google Drive API v3 (`drive.file`, `changes.list`, upload resumível, `keepRevisionForever` em `.md`) |

### Formatos Suportados
- **Edição nativa:** Markdown (`.md`), TXT.
- **Leitura nativa:** EPUB (sanitizado), PDF (com `PDF.js`).
- **Indexação e abertura externa:** `.xlsx`, `.ods`, `.xls`, `.csv`, `.docx`, `.odt`.
- **Opcional (Fase 5):** PDF escaneado via **Tesseract OCR** (feature Cargo `ocr`, desligada por padrão).

---

## Roadmap

| Fase | Marco | Foco |
| :--- | :--- | :--- |
| **0a** | Spikes | Validação de plataforma (Tauri v2 Linux/Android, `pdfium` 16 KB, `isolatedProcess`, `PDF.js` IPC, `foliate-js`/sandbox, WebView, Argon2id) |
| **0b** | OAuth (paralelo) | Fluxo OAuth PKCE (+`state`) Desktop/Android e definição do plano de publicação (A/B/C) |
| **1** | v0.1 | Núcleo local Linux, SQLite FTS5, editor MD, leitores EPUB/PDF, extratores isolados e fuzzing |
| **2** | v0.2 (MVP) | Sync Google Drive, resolução de conflitos e aplicativo Android |
| **3** | v0.3 | Indexação ociosa (`WorkManager` / worker Linux), edição externa e GC |
| **4** | v1.0 | Cofre E2EE completo, revisão criptográfica independente e distribuição |
| **5** | v1.x | Tesseract OCR opcional (feature `ocr`) |

---

## Estrutura Atual (Fase 0a)

```text
cerne/
├── Cargo.toml                  # Cargo Workspace
├── crates/
│   ├── core-domain/            # Entidades, HLC, regras de conflito e erros
│   ├── storage-db/             # SQLite bundled WAL + FTS5 (Zona Pública)
│   └── extractor-runtime/      # Init idempotente e isolamento do extrator
├── docs/
│   └── spikes.md               # Registro de resultados da Fase 0a (S1–S7)
└── arquitetura_biblioteca_opensource.md
```

---

## Licença

Licença proposta: **AGPLv3** (pendente de confirmação final antes do primeiro release público — ver Seção 12 da arquitetura).
