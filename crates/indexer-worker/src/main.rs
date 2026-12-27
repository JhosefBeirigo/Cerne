//! Binário isolado `cerne-indexer-worker`.
//!
//! Executa extração e sanitização de arquivos potencialmente hostis em um processo separado,
//! aplicando endurecimento Linux fail-closed antes de processar qualquer entrada.

use std::io::{BufReader, BufWriter};

use indexer_worker::{apply_linux_hardening, serve_loop};

fn main() {
    if let Err(err) = apply_linux_hardening() {
        eprintln!("cerne-indexer-worker: falha no endurecimento de processo: {err}");
        std::process::exit(1);
    }
    if let Err(err) = extractor_runtime::init_runtime() {
        eprintln!("cerne-indexer-worker: falha ao inicializar runtime: {err}");
        std::process::exit(1);
    }

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());

    if let Err(err) = serve_loop(&mut reader, &mut writer) {
        eprintln!("cerne-indexer-worker: {err}");
        std::process::exit(1);
    }
}
