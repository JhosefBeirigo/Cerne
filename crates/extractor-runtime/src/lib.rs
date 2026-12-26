//! Runtime exclusivo do processo de extração isolado (`cerne-indexer-worker` / `ExtractorService`).
//!
//! `src-tauri` NUNCA deve depender deste crate (verificado via `cargo tree` no CI).

use std::sync::Once;

static INIT: Once = Once::new();

/// Inicialização idempotente do runtime isolado.
/// No Spike S1/S2 receberá o singleton `OnceLock<Pdfium>` e a inicialização idempotente de `tracing`.
pub fn init_runtime() {
    INIT.call_once(|| {
        // Placeholder até o Spike S1/S2.
    });
}
