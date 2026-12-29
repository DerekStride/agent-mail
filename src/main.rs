mod cli;
mod config;
mod mail;
mod prime;

use anyhow::Result;
use clap::Parser;

fn main() {
    if let Err(error) = run() {
        eprintln!("agent-mail: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = cli::Cli::parse();

    let config = config::load()?;
    let backend = cli
        .backend
        .or(config.backend)
        .unwrap_or(cli::Backend::Filesystem);
    let store = mail::store(backend, cli.sqlite_path.or(config.sqlite.path))?;
    match cli.command {
        cli::Commands::Send(args) => mail::send(store.as_ref(), &args),
        cli::Commands::Scan(args) => mail::scan(store.as_ref(), &args),
        cli::Commands::Watch { to } => mail::watch(store.as_ref(), &to),
        cli::Commands::Addr(args) => mail::addr(store.as_ref(), &args),
        cli::Commands::Read(args) => mail::read(store.as_ref(), &args),
        cli::Commands::Discard(args) => mail::discard(store.as_ref(), &args),
        cli::Commands::Receipt(args) => mail::receipt(store.as_ref(), &args),
        cli::Commands::Prime(args) => prime::execute(&args),
    }
}
