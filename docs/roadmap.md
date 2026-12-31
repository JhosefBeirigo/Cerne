# Roadmap de Interface — Cerne

Estado das funcionalidades planejadas e entregas recentes (`v1.7.0`).

## Entregue
- **Modo foco total:** barra superior e controles ocultáveis ao tocar/clicar no centro da página.
- **Temas independentes de leitura:** Papel (claro), Sépia, Escuro e AMOLED (preto puro), além de tipografia serifada/sans-serif, tamanho de fonte, largura máxima, entrelinha e margens ajustáveis.
- **Sincronização de progresso, metadados e capas entre dispositivos:** LWW com Hybrid Logical Clock (`core_domain::Hlc`) via Syncthing, Google Drive BYOC, WebDAV e S3, preservando `position_ref` (EPUB CFI / página PDF), notas e favoritos.
- **Dicionário e tradutor offline em Rust:** índice SQLite read-only (`offline_dict_v1.db`), ativado por seleção/toque longo no desktop e Android.
- **Desempenho e fluidez:** protocolo binário `cerne-cover://` com thumbnails compactos, `list_library` assíncrono, lista/grade virtualizada adaptativa à escala de fonte e code-splitting com `React.lazy`.

## Próximos passos
- Modularização contínua dos componentes mais extensos (`SettingsModal`, `ReaderView`, `App.tsx`) em hooks e subcomponentes dedicados.
- Expansão da suíte de testes unitários frontend (`vitest`) e integração contínua no CI.
