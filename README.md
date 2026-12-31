<p align="center">
  <img src="docs/cerne-logo.png" alt="Logo Cerne" width="180" />
</p>

# Cerne

**Biblioteca pessoal open source, offline-first, leve e com criptografia ponta a ponta opcional — para Linux (Arch Linux & AppImage) e Android.**

O **Cerne** reúne seus **livros (EPUB), PDFs, documentos do dia a dia (boletos, notas fiscais, contratos), planilhas (`.xlsx`) e notas em Markdown** em um único aplicativo rápido, gratuito e **sem servidor central**.

> **Licença:** `AGPL-3.0-or-later` · **Versão atual:** `v1.7.0`  
> **Stack:** Rust (SQLite WAL + FTS5, `unsafe_code = "deny"`) · Tauri v2 · React 18 + TypeScript + Tailwind  
> **Downloads:** [GitHub Releases](https://github.com/JhosefBeirigo/Cerne/releases/latest)

---

## O que é o Cerne?

A maioria das opções força uma escolha ruim: **Calibre** é pesado e datado; **apps na nuvem** prendem seus livros em servidores de terceiros; **gerenciadores de notas** não leem bem PDF/EPUB nem organizam documentos do dia a dia.

O **Cerne** une tudo isso reaproveitando **motores maduros e prontos**:

| Formato / Recurso | Motor / Inspiração | Diferencial no Cerne |
| :--- | :--- | :--- |
| **Livros EPUB** | **`foliate-js`** (MIT), UX inspirada no **Moon+ Reader** | Tela cheia imersiva (respeita recorte da câmera no Android), busca dentro do livro, gaveta de sumário, toque `35/30/35`, swipe curto, **Volume +/-** no Android e progresso preciso via `CFI` |
| **PDFs** | **`MuPDF` (`mutool`) / Poppler** no Linux + **`pdfjs-dist`** offline | Leve e rápido, estilo **SumatraPDF**, com zoom (`− / % / +`, `Ctrl+Scroll`, `Ctrl+1/2/3`), rotação (`0°/90°/180°/270°`) e modo paginado ou rolagem contínua |
| **Notas Markdown** | **`react-markdown` + `remark-gfm`** | Renderização segura (sem `dangerouslySetInnerHTML`), edição integrada com auto-save |
| **Planilhas (`.xlsx`)** | **`read-excel-file`** | Prévia tabular leve com suporte a múltiplas abas e aviso de truncamento |
| **Higiene & Organização** | **Sanitizar Biblioteca + Pilhas** | Barra lateral em **Pilhas** (`PDF`, `Planilhas`, `Notas`, `Livros`), capas automáticas (com print da 1ª página como fallback), limpeza de nomes no padrão **`Obra — Escritor`** (OPF, Google Books e Open Library) e remoção de duplicados via **SHA-256** |
| **Resumo Inteligente** | Local (sem IA na nuvem) | Reconhece **Boleto**, **Nota Fiscal**, **Contrato**, **Relatório** e **Livro**, destacando valor, vencimento e emissão |
| **Cofre E2EE** | **Argon2id + XChaCha20-Poly1305 STREAM + Padmé** | Espaço cifrado separado com Recovery Key, zero indexação em `library.db` e auto-lock |
| **Sincronização livre** | **Sem servidor central** | **Google Drive BYOC** (`drive.file`, Linux & Android), **WebDAV** (Koofr, InfiniCLOUD, Nextcloud), **S3-compatível** (Cloudflare R2, Backblaze B2 — AWS SigV4 nativo em Rust), **Syncthing** (P2P grátis) ou **100% local** |

---

## Como instalar

Todos os instaladores oficiais ficam em **[GitHub Releases](https://github.com/JhosefBeirigo/Cerne/releases/latest)**:

### 1. Android (`arm64-v8a`, ~14 MB)
1. Baixe o arquivo **`cerne-android-release.apk`** na [última release](https://github.com/JhosefBeirigo/Cerne/releases/latest).
2. Abra o arquivo no celular e permita instalar de fonte desconhecida (se solicitado).
3. Pronto! Na primeira abertura o assistente configura tema, fonte, tamanho, Pilhas e modo de sincronização.

### 2. Linux — AppImage (qualquer distro `x86_64`)
1. Baixe o arquivo **`Cerne_*.AppImage`** na [última release](https://github.com/JhosefBeirigo/Cerne/releases/latest).
2. Dê permissão de execução e abra:
```bash
chmod +x Cerne_*.AppImage
./Cerne_*.AppImage
```

### 3. Arch Linux (`PKGBUILD` + tarball)
Você pode instalar pelo tarball oficial (`.tar.gz` + `.sha256` em [Releases](https://github.com/JhosefBeirigo/Cerne/releases/latest)) ou compilar via `packaging/arch/PKGBUILD`:
```bash
git clone https://github.com/JhosefBeirigo/Cerne.git
cd Cerne/packaging/arch
makepkg -si
```
**Dica opcional (PDF ultra-rápido no Linux):**
```bash
sudo pacman -S mupdf-tools kwallet
```

---

## Sincronização (resumo prático)

- **Syncthing (Linux & Android):** opção mais simples hoje para manter computador e celular em dia sem nuvem de terceiros.
- **WebDAV (Linux):** compatível com Koofr (10 GB grátis), InfiniCLOUD (20 GB) e Nextcloud — basta URL, usuário e senha de app.
- **S3-compatível (Linux):** compatível com Cloudflare R2 (10 GB grátis), Backblaze B2 (10 GB) e MinIO — assinatura AWS SigV4 nativa em Rust.
- **Google Drive BYOC (Linux):** escopo restrito `drive.file`, com passo a passo completo em **Ajuda (`F1`) → Google Drive** dentro do app.

> **Privacidade:** senhas e tokens nunca ficam em texto claro em `library.db` — são guardados exclusivamente no **KWallet / Secret Service** (Linux) e no **Android Keystore AES-256-GCM** (Android).

---

## Compilar a partir do código-fonte

```bash
# Testes do núcleo Rust
cargo test --workspace

# Interface em desenvolvimento (ou acessível na rede local)
cd app && npm install
npm run dev        # local
npm run dev:lan    # testar pelo navegador do celular na mesma rede

# Gerar AppImage (Linux)
cd app && npm run build && cd ..
./app/node_modules/.bin/tauri build --bundles appimage

# Gerar APK Android (arm64-v8a)
cd app && npm run build && cd ..
./app/node_modules/.bin/tauri android build --apk --target aarch64
```

---

## Créditos
- **Autoria e desenvolvimento:** Jhosef Beirigo
- **Coautoria:** Gemini
- **Ícone oficial e tema Lis:** Elisama

---

## Documentação adicional
- [arquitetura_biblioteca_opensource.md](arquitetura_biblioteca_opensource.md) — arquitetura detalhada
- [docs/RELEASES_E_AUTO_UPDATE.md](docs/RELEASES_E_AUTO_UPDATE.md) — fluxo de releases e empacotamento
- [docs/roadmap.md](docs/roadmap.md) — histórico e próximos passos

Licenciado sob **[GNU AGPL-3.0-or-later](LICENSE)**.
