use assert_cmd::Command;
use tempfile::TempDir;

pub fn cli(root: &TempDir, backend: Option<&str>) -> Command {
    let mut command = Command::cargo_bin("agent-mail").unwrap();
    command
        .env("AGENT_MAIL_ROOT", root.path())
        .env("XDG_DATA_HOME", root.path())
        .env_remove("AGENT_MAIL_ID")
        .env_remove("AGENT_MAIL_SQLITE_PATH")
        .env_remove("AGENT_MAIL_HTTP_URL")
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("PATH", "/usr/bin:/bin");
    match backend {
        Some(name) => command.env("AGENT_MAIL_BACKEND", name),
        None => command.env_remove("AGENT_MAIL_BACKEND"),
    };
    command
}

pub fn json(cmd: &mut Command) -> serde_json::Value {
    serde_json::from_slice(&cmd.assert().success().get_output().stdout).unwrap()
}
