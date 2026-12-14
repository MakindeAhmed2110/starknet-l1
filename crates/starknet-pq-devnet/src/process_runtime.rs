//! What every binary of the devnet starts with: its logs and the runtime it runs on.

use tokio::runtime::Runtime;
use tracing::Level;

/// Starts the logs, at debug level if `verbose`, and the runtime a process runs on; `None`
/// when the runtime did not start, which is reported.
pub fn start_logs_and_runtime(verbose: bool) -> Option<Runtime> {
    // Status lines take stdout; logs go to stderr so that neither waits on the other.
    tracing_subscriber::fmt()
        .with_max_level(if verbose { Level::DEBUG } else { Level::INFO })
        .with_writer(std::io::stderr)
        .init();
    match Runtime::new() {
        Ok(runtime) => Some(runtime),
        Err(error) => {
            eprintln!("runtime failed to start: {error}");
            None
        }
    }
}
