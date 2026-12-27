# Releases e Atualização Automática (Linux e Android)

Este projeto está configurado para publicar releases automaticamente via **GitHub Actions** ([`.github/workflows/release.yml`](../.github/workflows/release.yml)) sempre que uma tag `v*` é enviada.

## 1. Como publicar uma nova versão

```bash
git tag v0.2.0
git push origin v0.2.0
```

O workflow irá:
1. Compilar o frontend (`app/`) e os binários Rust (`cerne-desktop` e `cerne-indexer-worker`) em modo `--release`.
2. Empacotar `cerne-v0.2.0-linux-x86_64.tar.gz` + arquivo `.sha256`.
3. Gerar **`latest.json`** com versão, URL de download e hash SHA-256.
4. Publicar tudo automaticamente em **GitHub Releases**.

## 2. Secrets recomendados no GitHub

Em **Settings → Secrets and variables → Actions**, adicione (opcionalmente):
- `CERNE_GDRIVE_CLIENT_ID` — ativa automaticamente o botão **Entrar com Google (1 clique)** nos binários publicados.
- `CERNE_GDRIVE_CLIENT_SECRET` — opcional/correspondente ao Client ID Desktop.

> **Importante:** nunca faça commit de segredos ou chaves privadas no repositório.

## 3. Como funciona o auto-update

### Linux
- **Via AppImage + `tauri-plugin-updater`:** o app consulta `latest.json` no GitHub Releases, valida a assinatura **Ed25519**, baixa e atualiza ao reiniciar.
- **Via Arch Linux (`PKGBUILD`):** use [`packaging/arch/PKGBUILD`](../packaging/arch/PKGBUILD) com `makepkg -si`. Se publicar no AUR, `yay`/`paru` atualizam junto com o sistema.

### Android (APK)
- Fora da Google Play Store, o app pode consultar o mesmo `latest.json`, avisar *"Nova versão disponível"*, baixar o APK assinado e abrir o instalador nativo do Android com **1 toque**.
- Quando o projeto Android (`src-tauri/gen/android`) e a keystore de assinatura estiverem prontos, defina a variável de repositório `ENABLE_ANDROID_RELEASE=true` para ativar o job `build-android`.

## 4. Repositório privado vs público

Como o repositório `JhosefBeirigo/Cerne` é **privado**, o download direto de `latest.json` sem token só funciona se:
- o repositório se tornar **público**, ou
- for criado um repositório público separado apenas para publicar os binários/releases (ex.: `Cerne-releases`).
