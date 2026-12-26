# Roadmap de Interface — Cerne

Notas de funcionalidades planejadas para as próximas etapas visuais.

## Leitor de Livros (item 5 — futuro)
- **Modo foco total:** esconder barra superior e controles ao clicar no centro da página (toque/clique simples para mostrar novamente).
- **Personalização independente do tema do app:**
  - Temas de leitura dedicados: Papel (claro), Sépia, Escuro e AMOLED (preto puro).
  - Tipografia: alternância entre fonte serifada e sans-serif.
  - Controle de tamanho da fonte, largura máxima da coluna de texto e entrelinha/espaçamento entre parágrafos.
  - Margens ajustáveis (desktop e mobile).
- **Sincronização de páginas/progresso entre dispositivos:**
  - Integração com `ReadingV1` (`crates/sync-engine`) — merge LWW por `updated_hlc` por `entry_uuid`, preservando `position_ref` (EPUB CFI / página PDF) e `percent`.
