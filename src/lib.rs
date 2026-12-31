mod cli;
mod config;
mod mail;
mod prime;

pub use mail::http;

use anyhow::Result;
use clap::Parser;

pub fn run() -> Result<()> {
    let cli = cli::Cli::parse();
    if let cli::Commands::Prime(args) = &cli.command {
        return prime::execute(args);
    }

    let config = config::load()?;
    let backend = cli
        .backend
        .or(config.backend)
        .unwrap_or(cli::Backend::Filesystem);
    let store = mail::store(
        backend,
        cli.sqlite_path.or(config.sqlite.path),
        cli.http_url.or(config.http.url),
    )?;
    match cli.command {
        cli::Commands::Send(args) => mail::send(store.as_ref(), &args),
        cli::Commands::Scan(args) => mail::scan(store.as_ref(), &args),
        cli::Commands::Watch { to } => mail::watch(store.as_ref(), &to),
        cli::Commands::Addr(args) => mail::addr(store.as_ref(), &args),
        cli::Commands::Read(args) => mail::read(store.as_ref(), &args),
        cli::Commands::Discard(args) => mail::discard(store.as_ref(), &args),
        cli::Commands::Receipt(args) => mail::receipt(store.as_ref(), &args),
        cli::Commands::Prime(_) => unreachable!(),
    }
}
