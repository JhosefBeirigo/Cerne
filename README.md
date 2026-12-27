# Cerne

**Biblioteca pessoal open source, offline-first, leve e com criptografia ponta a ponta opcional — para Linux (Arch Linux & AppImage) e Android.**

O **Cerne** reúne livros digitais, PDFs, documentos do dia a dia (boletos, notas fiscais, contratos), planilhas e notas em Markdown em um **único aplicativo rápido e sem servidor central**. A sincronização em nuvem usa a **própria conta do Google Drive do usuário** (`drive.file`).

> **Licença:** `AGPL-3.0-or-later` · **Núcleo:** Rust (10 membros, `unsafe_code = "deny"`) + Tauri v2 + React/TypeScript/Tailwind  
> **Documentação:** [arquitetura_biblioteca_opensource.md](arquitetura_biblioteca_opensource.md) · [docs/RELEASES_E_AUTO_UPDATE.md](docs/RELEASES_E_AUTO_UPDATE.md) · [docs/roadmap.md](docs/roadmap.md)

---

## O que torna o Cerne diferente dos outros apps?

A maioria das opções força uma escolha ruim: **Calibre** é pesado e datado; **apps de leitura na nuvem** trancam seus livros em servidores de terceiros; **gerenciadores de notas** não leem bem PDF/EPUB nem organizam boletos/planilhas.

O **Cerne** une o melhor de cada nicho **reaproveitando motores maduros e prontos** (sem reinventar a roda):

| Formato / Recurso | Motor / Inspiração | Diferencial no Cerne |
| :--- | :--- | :--- |
| **Livros EPUB** *(+ base MOBI/AZW3/FB2/CBZ)* | **`foliate-js`** (MIT) com UX inspirada no **Moon+ Reader** | Tela cheia imersiva (respeita recorte de câmera no Android), barras flutuantes sem *reflow*, rodapé minimalista (`Capítulo · pág. · hora · %`), toque `35/30/35`, swipe curto, **Volume +/-** no Android, gaveta de sumário e progresso via `CFI` |
| **PDFs** | **`MuPDF` (`mutool`)** no Linux + **`pdfjs-dist`** offline no Android/Cofre, UX inspirada no **SumatraPDF** | Leve, toolbar minimalista com **Zoom `− / % / +`** real, atalhos (`Ctrl+Scroll`, `Ctrl+1/2/3`, `Ctrl+/-/0`, `g`, `r`, `f`, `j/k`, `Space`, `?`), modo paginado e rolagem contínua |
| **Notas Markdown** | **`react-markdown` + `remark-gfm`** (MIT) | Renderização segura (zero `dangerouslySetInnerHTML`), edição integrada com auto-save e histórico de versões |
| **Planilhas (`.xlsx`)** | **`read-excel-file`** (MIT) | Prévia tabular somente-leitura leve, com **múltiplas abas** e resumo de linhas/colunas |
| **Higiene & Organização** | **Sanitizar Biblioteca** | Limpa nomes sujos (`z-lib`, `Anna's Archive`, `_`, `(1)`), padroniza livros como **`Nome da Obra — Escritor`** (OPF offline ou Google Books/Open Library em português), gera capas automáticas (**com fallback da 1ª página**) e remove duplicados exatos via **SHA-256** |
| **Resumo Inteligente** | Local, sem IA na nuvem | Identifica **Boleto**, **Nota Fiscal**, **Contrato**, **Relatório** e **Livro** direto na lista e no painel de detalhes, destacando **Valor (R$)**, **Vencimento** e **Emissão** |
| **Cofre E2EE** | **Argon2id + XChaCha20-Poly1305 STREAM + Padmé** | Criptografia ponta a ponta real antes do upload, nomes ofuscados na nuvem, zero indexação em `library.db` e auto-lock |
| **Nuvem & Credenciais** | **BYOC Google Drive (`drive.file`)** | Sem servidor central; tokens guardados nativamente no **KWallet** / Secret Service (Linux) e **Android Keystore** AES-256-GCM (Android) |

---

## Plataformas e Empacotamento

- **Linux (`x86_64`):** distribuído **apenas** em:
  - **Arch Linux** via [`packaging/arch/PKGBUILD`](packaging/arch/PKGBUILD) (tarball `.tar.gz` + `.sha256`)
  - **`AppImage`** universal portátil
- **Android (`arm64-v8a`):** APK release otimizado (~**14 MB**, alinhamento ELF **16 KB** compatível com Android 15/16+, fullscreen imersivo com suporte a *display cutout* e troca de páginas por **Volume +/-**).

---

## Arquitetura do Monorepo

```text
Cerne/
├── Cargo.toml                  # Workspace Rust (edition 2024, MSRV 1.85, unsafe_code = "deny")
├── crates/
│   ├── core-domain/            # Entidades, HLC, validação de caminhos e conflitos
│   ├── storage-db/             # SQLite bundled WAL + FTS5 bipartido (Zona Pública)
│   ├── extractor-runtime/      # Init idempotente e isolamento do extrator
│   ├── vault-crypto/           # Header CVHD, Recovery Key, STREAM + Padmé
│   ├── sync-engine/            # Codec CVCT/CVRD, merge causal e SyncProvider
│   ├── gdrive-provider/        # OAuth 2.0 PKCE + Google Drive API v3 (drive.file)
│   ├── epub-sanitize/          # Sanitizador XHTML/CSS/URL por allowlist
│   ├── extractors/             # Extratores endurecidos contra ZIP bombs
│   └── indexer-worker/         # Worker isolado em subprocesso (IPC framed)
├── src-tauri/                  # Shell Tauri v2 (Linux & Android)
├── app/                        # Frontend React 18 + TypeScript + Vite + Tailwind
├── packaging/arch/PKGBUILD     # Empacotamento nativo Arch Linux
└── docs/                       # Roadmap, spikes e guia de releases
```

---

## Como rodar localmente

### Testes e build do núcleo Rust
```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

### Interface em modo desenvolvimento (desktop ou rede local)
```bash
cd app
npm install
npm run dev
# ou para testar pelo navegador do celular na mesma rede:
npm run dev:lan
```

### Gerar AppImage (Linux)
```bash
cd app && npm run build && cd ..
./app/node_modules/.bin/tauri build --bundles appimage
```

### Gerar APK Android (`arm64-v8a`)
```bash
cd app && npm run build && cd ..
./app/node_modules/.bin/tauri android build --apk --target aarch64
```
