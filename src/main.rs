mod cli;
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

    let store = mail::store(cli.backend)?;
    match cli.command {
        cli::Commands::Send(args) => mail::send(store.as_ref(), &args),
        cli::Commands::Scan(args) => mail::scan(store.as_ref(), &args),
        cli::Commands::Addr(args) => mail::addr(store.as_ref(), &args),
        cli::Commands::Read(args) => mail::read(store.as_ref(), &args),
        cli::Commands::Discard(args) => mail::discard(store.as_ref(), &args),
        cli::Commands::Receipt(args) => mail::receipt(store.as_ref(), &args),
        cli::Commands::Prime(args) => prime::execute(&args),
    }
}
