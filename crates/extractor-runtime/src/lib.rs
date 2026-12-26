//! Runtime exclusivo do processo de extração isolado (`cerne-indexer-worker` / `ExtractorService`).
//!
//! `src-tauri` NUNCA deve depender deste crate (gate `cargo tree` previsto para o CI na Fase 1).

use std::sync::OnceLock;

static INIT_RESULT: OnceLock<Result<(), &'static str>> = OnceLock::new();

/// Inicialização idempotente e falível do runtime isolado.
/// No Spike S1/S2 receberá o singleton `OnceLock<Pdfium>` e a inicialização idempotente de `tracing`.
pub fn init_runtime() -> Result<(), &'static str> {
    *INIT_RESULT.get_or_init(|| Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_runtime_is_idempotent() {
        assert_eq!(init_runtime(), Ok(()));
        assert_eq!(init_runtime(), Ok(()));
    }
}
