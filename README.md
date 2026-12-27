# Cerne

**Biblioteca pessoal open source, offline-first e com criptografia ponta a ponta opcional, para Linux e Android.**

O **Cerne** unifica livros digitais, documentos, planilhas e notas próprias em Markdown em um único aplicativo rápido, com busca por conteúdo e sincronização em nuvem usando a **própria conta do Google Drive do usuário** — sem servidores centrais mantidos pelo projeto.

> **Status:** Workspace Rust com **10 membros** (**9 crates core + shell `cerne-desktop` Tauri v2**, `clippy -D warnings` limpo, `unsafe_code = "deny"`) + interface **React 18 + TypeScript + Vite + Tailwind** em [`app/`](app/).  
> **Arquitetura completa (v3.5):** [arquitetura_biblioteca_opensource.md](arquitetura_biblioteca_opensource.md) · **Roadmap de UI:** [docs/roadmap.md](docs/roadmap.md)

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
| **UI / Frontend** | **React 18 + TypeScript + Vite + Tailwind CSS** (8 temas: Cerne Escuro/Claro, Dracula, Catppuccin Mocha/Latte, Nord, Gruvbox Dark, Solarized Light) |
| **Shell Multiplataforma** | Tauri v2 (Linux x86_64/aarch64 & Android `minSdk 26`, NDK r28+ 16 KB — *build APK previsto para o final*) |
| **Núcleo Rust** | `core-domain`, `storage-db` (SQLite *bundled* WAL + FTS5 bipartido), `vault-crypto`, `sync-engine`, `gdrive-provider`, `extractor-runtime`, `epub-sanitize`, `extractors`, `indexer-worker` |
| **Nuvem** | Google Drive API v3 (`drive.file`, `changes.list`, upload resumível, `keepRevisionForever` em `.md`) |

### Formatos Suportados
- **Edição nativa:** Markdown (`.md`), TXT.
- **Leitura nativa offline:** EPUB (`epubjs` + `DOMPurify`), PDF (`pdfjs-dist` v6 com canvas cap e `useWasm: false`).
- **Indexação e extração atual:** `.txt`, `.md`, `.html`/`.xhtml`, `.epub` (OPF spine, 100:1), `.docx`, `.odt`, `.xlsx`, `.ods`, `.xls` (`calamine` com pré-validação ZIP).
- **Fases futuras:** PDF escaneado via **Tesseract OCR** (feature Cargo `ocr`, desligada por padrão) e build Android APK.

---

## O que já está pronto

### Interface ([`app/`](app/))
- Design minimalista com **Cofre E2EE** no topo da barra lateral e modal de desbloqueio (senha-mestra ou **Recovery Key** `11×5` Crockford Base32).
- Visualização em **grade com capas** (`2:3`, upload de capa personalizada e capa tipográfica automática) e em **lista**.
- Estante recolhível **Continuar lendo**, filtro compacto por tipo (`PDF`, `EPUB`, `DOCX`, `MD`, `TXT`), gestão de pastas (criar, renomear inline, excluir) e botão **Nova nota**.
- **Command Palette (`⌘K` / `Ctrl+K`)** para buscar documentos e executar ações (`>`).
- **Drag-and-drop** (arrastar itens para pastas e soltar arquivos do computador para importar) e **menu de contexto** (botão direito).
- **Auto-organização 100% offline** (regras por formato/palavra-chave, agrupamento por metadados de autor e termos frequentes FTS5, com pré-visualização e **Desfazer**).

### Estrutura do Monorepo

```text
cerne/
├── Cargo.toml                  # Cargo Workspace (edition 2024, MSRV 1.85, unsafe_code = "deny")
├── crates/
│   ├── core-domain/            # Entidades, HLC, validação de caminhos e conflitos
│   ├── storage-db/             # SQLite bundled WAL + FTS5 bipartido (Zona Pública)
│   ├── extractor-runtime/      # Init idempotente e isolamento do extrator
│   ├── vault-crypto/           # Header CVHD (226 B), Recovery Key, STREAM + Padmé, CVST, ContainerReader (Read+Seek)
│   ├── sync-engine/            # Codec CVCT/CVRD, merge causal determinístico, GC e SyncProvider tipado
│   ├── gdrive-provider/        # OAuth 2.0 PKCE + cliente Google Drive API v3 (drive.file, streaming, changes)
│   ├── epub-sanitize/          # Sanitizador XHTML/CSS/URL por allowlist estrita (quick-xml + cssparser)
│   ├── extractors/             # Extratores UTF-8/HTML/EPUB/DOCX/ODT/XLSX/ODS endurecidos contra ZIP bombs
│   └── indexer-worker/         # Processo worker isolado (IPC framed, O_NOFOLLOW, PR_SET_DUMPABLE=0)
├── src-tauri/                  # Shell desktop Tauri v2 (isolado: sem extractors/epub-sanitize/zip)
├── app/                        # Frontend React 18 + TypeScript + Vite + Tailwind
├── LICENSE                     # AGPL-3.0-or-later
├── deny.toml                   # Política cargo-deny (licenças e advisories)
├── docs/
│   ├── spikes.md               # Registro de resultados da Fase 0a (S1–S7)
│   └── roadmap.md              # Roadmap de interface (incl. Leitor de Livros)
└── arquitetura_biblioteca_opensource.md
```

---

## Como rodar localmente

### Testes do núcleo Rust
```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

### Interface web (protótipo)
```bash
cd app
npm install
npm run dev
```
Abra `http://localhost:5173` (use `⌘K` / `Ctrl+K` para a paleta de comandos).

---

## Roadmap

| Fase | Marco | Foco |
| :--- | :--- | :--- |
| **0a** | Fundação & Spikes | Workspace Rust (7 crates verdes) e validação Linux S1 |
| **1** | v0.1 | Shell **Tauri v2** Linux ligando `app/` aos crates Rust, leitor de livros ([docs/roadmap.md](docs/roadmap.md)) e editor MD |
| **2** | v0.2 (MVP) | Sync Google Drive real, resolução de conflitos e indexação ociosa |
| **3** | v1.0 | Cofre E2EE integrado ponta a ponta, revisão criptográfica e empacotamento Linux |
| **4** | Android | Build APK (`isolatedProcess`, NDK r28+ 16 KB) e testes em dispositivo |
| **5** | v1.x | Tesseract OCR opcional (feature `ocr`) |

---

## Licença

Licença proposta: **AGPLv3** (`AGPL-3.0-or-later`, pendente de confirmação final antes do primeiro release público — ver Seção 12 da arquitetura).
