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
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sqlite {
    pub path: Option<PathBuf>,
}

pub fn load() -> Result<Config> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|v| PathBuf::from(v).join(".config"))
        });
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
