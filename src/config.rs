use crate::cli::Backend;
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::{env, fs, io::ErrorKind, path::PathBuf};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub backend: Option<Backend>,
    #[serde(default)]
    pub sqlite: Sqlite,
    #[serde(default)]
    pub http: Http,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Http {
    pub url: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sqlite {
    pub path: Option<PathBuf>,
}

fn base(variable: &str, fallback: &str) -> Option<PathBuf> {
    let absolute = |name: &str| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    absolute(variable).or_else(|| absolute("HOME").map(|home| home.join(fallback)))
}

pub fn database_path() -> Result<PathBuf> {
    Ok(base("XDG_DATA_HOME", ".local/share")
        .context("set an absolute XDG_DATA_HOME or HOME, or supply --sqlite-path")?
        .join("agent-mail/mail.sqlite3"))
}

pub fn load() -> Result<Config> {
    let base = base("XDG_CONFIG_HOME", ".config");
    let Some(base) = base else {
        return Ok(Config::default());
    };
    let dir = base.join("agent-mail");
    let file = dir.join("config.toml");
    let contents = match fs::read_to_string(&file) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Config::default()),
        result => result.with_context(|| format!("reading {}", file.display()))?,
    };
    let mut config: Config =
        toml::from_str(&contents).with_context(|| format!("invalid config {}", file.display()))?;
    if let Some(path) = &mut config.sqlite.path {
        ensure!(
            !path.as_os_str().is_empty(),
            "empty sqlite.path in {}",
            file.display()
        );
        *path = dir.join(&*path);
    }
    Ok(config)
}
