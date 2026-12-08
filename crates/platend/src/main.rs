//! platend — flatbed scanner daemon.
//!
//! Drives the scanner through SANE, polls its buttons, stores raw scans losslessly, runs the
//! image-processing worker and serves the web UI + HTTP API.

mod api;
mod app;
mod geometry;
mod guard;
mod image;
mod sane;
mod scanner;
mod store;
mod worker;

use anyhow::{Context, Result};
use clap::Parser;
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "platend",
    version,
    about = "Flatbed scanner daemon (SANE) with web UI"
)]
struct Args {
    /// Address to serve the web UI and API on
    #[arg(long, env = "PLATEN_LISTEN", default_value = "0.0.0.0:8480")]
    listen: SocketAddr,

    /// Where projects, scans and settings are stored [default: ~/.local/share/platen]
    #[arg(long, env = "PLATEN_DATA_DIR")]
    data_dir: Option<PathBuf>,

    /// Path to platen_worker.py [default: next to the binary, then ./worker]
    #[arg(long, env = "PLATEN_WORKER")]
    worker: Option<PathBuf>,

    /// Python interpreter for the worker (e.g. a venv's python)
    #[arg(long, env = "PLATEN_PYTHON", default_value = "python3")]
    python: PathBuf,

    /// Pin a SANE device name (e.g. pixma:04A91912_123456); default: the first local scanner
    #[arg(long, env = "PLATEN_DEVICE")]
    device: Option<String>,

    /// Extra host names the web UI may be opened with, comma-separated (e.g. a reverse proxy or
    /// Tailscale name). IP addresses, localhost and this machine's hostname always work.
    #[arg(long, env = "PLATEN_ALLOW_HOST", value_delimiter = ',')]
    allow_host: Vec<String>,

    /// Parallel processing jobs
    #[arg(long, env = "PLATEN_JOBS", default_value_t = 2)]
    jobs: usize,
}

fn default_data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(d).join("platen");
    }
    if let Some(h) = std::env::var_os("HOME") {
        return PathBuf::from(h).join(".local/share/platen");
    }
    PathBuf::from("platen-data")
}

fn find_worker() -> PathBuf {
    let mut c = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            c.push(d.join("worker/platen_worker.py"));
            c.push(d.join("../share/platen/worker/platen_worker.py"));
            c.push(d.join("../../worker/platen_worker.py"));
        }
    }
    c.push(PathBuf::from("worker/platen_worker.py"));
    c.iter()
        .find(|p| p.exists())
        .cloned()
        .unwrap_or_else(|| PathBuf::from("worker/platen_worker.py"))
}

fn main() -> Result<()> {
    // must happen while the process is single-threaded (see time::UtcOffset::current_local_offset)
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    let _ = app::LOCAL_OFFSET.set(offset);
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run())
}

async fn run() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,platend=info".into()),
        )
        .init();
    let args = Args::parse();
    let data = args.data_dir.unwrap_or_else(default_data_dir);
    let store = store::Store::open(data)?;
    if store.storage()["volatile"].as_bool() == Some(true) {
        tracing::warn!(
            "data dir {} is in RAM (tmpfs): scans are lost on reboot, use --data-dir on a disk",
            store.root.display()
        );
    }
    let worker_path = args.worker.unwrap_or_else(find_worker);
    tracing::info!(worker = %worker_path.display(), "worker");
    let worker = worker::Worker::new(args.python, worker_path, args.jobs);

    let scanner = scanner::start(args.device);
    let app = app::App::new(store, scanner, worker);

    {
        let app = app.clone();
        tokio::spawn(async move {
            let caps = app.worker.capabilities().await;
            tracing::info!(
                available = caps.available,
                ocr = caps.ocr,
                "worker capabilities"
            );
            *app.caps.lock().unwrap() = caps;
            app.emit_status();
            app::resume_interrupted(&app);
        });
    }
    app::spawn_buttons(app.clone());
    app::spawn_status(app.clone());

    let listener = tokio::net::TcpListener::bind(args.listen)
        .await
        .with_context(|| format!("listen on {}", args.listen))?;
    tracing::info!("web UI on http://{}", args.listen);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(
        listener,
        api::router(app, guard::HostGuard::new(&args.allow_host)),
    )
    .with_graceful_shutdown(async move {
        shutdown_signal().await;
        let _ = stop_tx.send(());
    });
    // open event streams never end on their own: give requests in flight a
    // moment, then exit instead of waiting for systemd's kill timeout
    tokio::select! {
        r = server => r?,
        _ = async {
            let _ = stop_rx.await;
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        } => tracing::info!("closed open streams"),
    }
    Ok(())
}

/// Ctrl-C or SIGTERM (systemd stop).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutting down");
}
