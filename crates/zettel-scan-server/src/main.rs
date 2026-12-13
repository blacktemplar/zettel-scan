//! zettel-scan's server: takes photos of receipts, reads and books them, keeps the review list
//! (docs/server.md).

#![forbid(unsafe_code)]

use std::{env, fs, net::SocketAddr, path::PathBuf, sync::Arc, thread, time::Duration};

use anyhow::Context;
use clap::Parser;
use zettel_scan_core::config::Config;
use zettel_scan_io::{flows::Io, llm::Llm};
use zettel_scan_paddle::Paddle;

use crate::{api::ApiToken, reader::Pipeline, service::Service, store::Store};

mod api;
mod notify;
mod reader;
mod service;
mod store;
#[cfg(test)]
mod test_support;

/// The environment variable holding the API's bearer token.
const TOKEN_VAR: &str = "ZETTEL_SCAN_TOKEN";

#[derive(Parser)]
#[command(about)]
struct Args {
    /// The configuration (TOML, as the CLI's): backend, LLM, accounts, `auto_book`, `notify`.
    #[arg(long)]
    config: PathBuf,
    /// The directory the receipts are kept in.
    #[arg(long)]
    data: PathBuf,
    /// The directory of PaddleOCR's models (scripts/fetch-paddle-models.sh downloads them).
    #[arg(long)]
    models: PathBuf,
    /// The address to listen on.
    #[arg(long, default_value = "127.0.0.1:8080")]
    listen: SocketAddr,
    /// The server's address as the user's devices reach it, such as
    /// `https://receipts.example.org`, for links in notifications.
    #[arg(long)]
    url: Option<String>,
    /// How long to wait for the LLM's reply to start, and then for each piece of it, in seconds.
    #[arg(long, default_value_t = 600)]
    llm_timeout: u64,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let token = env::var(TOKEN_VAR)
        .ok()
        .and_then(ApiToken::new)
        .with_context(|| {
            format!(
                "the API's bearer token is read from ${TOKEN_VAR}, at least {} characters \
                 (e.g. `openssl rand -hex 32`)",
                ApiToken::MIN_LEN
            )
        })?;
    let text = fs::read_to_string(&args.config)
        .with_context(|| format!("reading {}", args.config.display()))?;
    let config: Config =
        toml::from_str(&text).with_context(|| format!("parsing {}", args.config.display()))?;
    let backend = zettel_scan_io::backend::backend(
        config
            .backend
            .as_ref()
            .context("no backend to book to: configure [backend]")?,
    )?;
    let llm_config = config
        .llm
        .clone()
        .context("no LLM to read receipts: configure [llm]")?;
    let llm = Llm::new(llm_config, Duration::from_secs(args.llm_timeout))?;
    let paddle = Paddle::load(&args.models).with_context(|| {
        format!(
            "loading PaddleOCR's models from {} (run scripts/fetch-paddle-models.sh)",
            args.models.display()
        )
    })?;
    let io = Io::new()?;
    let notifier = config.notify.as_ref().map(|notify| {
        let token = env::var(notify::NTFY_TOKEN_VAR)
            .ok()
            .filter(|token| !token.is_empty());
        notify::notifier(notify, token, io.clone())
    });
    let store = Store::open(&args.data)
        .with_context(|| format!("opening the receipts in {}", args.data.display()))?;
    let reader = Pipeline {
        paddle,
        llm,
        config: config.clone(),
    };
    let mut service = Service::new(store, config, backend, io, Box::new(reader));
    if let Some(notifier) = notifier {
        service = service.with_notifier(notifier);
    }
    if let Some(url) = args.url {
        service = service.with_url(url);
    }
    let service = Arc::new(service);
    service.recover().context("taking up the receipts")?;
    let worker = Arc::clone(&service);
    thread::Builder::new()
        .name("reader".to_owned())
        .spawn(move || worker.work())
        .context("starting the reader")?;

    // The service's HTTP clients block, so it is built and dropped outside the runtime; the
    // runtime runs it on threads that may block.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("starting the runtime")?;
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(args.listen)
            .await
            .with_context(|| format!("listening on {}", args.listen))?;
        eprintln!("listening on {}", args.listen);
        axum::serve(listener, api::router(Arc::clone(&service), token))
            .await
            .context("serving")
    })
}
