use std::io::{BufWriter, stdin, stdout};
use std::process::ExitCode;

use ardia_engine_ipc::EngineEpoch;
use ardia_engine_ipc::engine::serve_reference_engine;
use ardia_engine_ipc::process::EPOCH_ENV;

fn main() -> ExitCode {
    let Some(epoch) = std::env::var(EPOCH_ENV)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|&value| value > 0)
    else {
        eprintln!("ardia-engine-stub: {EPOCH_ENV} must name the epoch the shell assigned");
        return ExitCode::from(2);
    };
    match serve_reference_engine(
        EngineEpoch(epoch),
        stdin().lock(),
        BufWriter::new(stdout().lock()),
    ) {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ardia-engine-stub: {error}");
            ExitCode::from(1)
        }
    }
}
