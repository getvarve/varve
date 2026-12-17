//! Fills a data directory with Varve's demo records, for the native app:
//!
//! ```sh
//! cargo run -p varve-ffi --example demo-data -- /path/to/data-dir
//! VARVE_DATA_DIR=/path/to/data-dir VARVE_SECRETS=memory macos/build/Varve.app/Contents/MacOS/Varve
//! ```
//!
//! Refuses a directory whose workspace already has records.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

fn main() -> ExitCode {
    let Some(dir) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: demo-data <data directory>");
        return ExitCode::from(64);
    };
    match run(&dir) {
        Ok(()) => {
            println!("demo records written to {}", dir.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("demo-data: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(dir: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    let host = varve_services::build_host(&[])?;
    let store = Arc::new(varve_services::open_store(dir, &host)?);
    let services = varve_services::build_services(
        store,
        dir,
        &host,
        Arc::new(varve_secrets::MemoryStore::default()),
    )?;
    let tree = services.tree()?;
    if !(tree.folders.is_empty() && tree.connections.is_empty() && tree.queries.is_empty()) {
        return Err("this data directory has records already".into());
    }
    varve_ffi::demo::seed(&services)?;
    Ok(())
}
