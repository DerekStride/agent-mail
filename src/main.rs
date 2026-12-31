fn main() {
    if let Err(error) = agent_mail::run() {
        eprintln!("agent-mail: {error:#}");
        std::process::exit(1);
    }
}
