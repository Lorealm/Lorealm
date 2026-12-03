use serde::{Deserialize, Serialize};

use crate::config::Config;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportConfig {
    /// The hosts characters and lorebooks may be imported from by URL.
    #[serde(default = "hosts")]
    pub hosts: Vec<String>,
}

fn hosts() -> Vec<String> {
    [
        "cdn.discordapp.com",
        "files.catbox.moe",
        "raw.githubusercontent.com",
        "char-archive.evulid.cc",
    ]
    .map(String::from)
    .to_vec()
}

impl Default for ImportConfig {
    fn default() -> Self {
        Self { hosts: hosts() }
    }
}

impl Config for ImportConfig {
    fn key() -> &'static str {
        "imports"
    }
}
