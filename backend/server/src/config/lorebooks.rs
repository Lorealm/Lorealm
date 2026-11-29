use serde::{Deserialize, Serialize};

use crate::config::Config;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LorebooksConfig {
    /// Seconds of inactivity after which the next edit starts a new version.
    #[serde(default = "edit_session_ttl")]
    pub edit_session_ttl: u64,
}

fn edit_session_ttl() -> u64 {
    600
}

impl Default for LorebooksConfig {
    fn default() -> Self {
        Self {
            edit_session_ttl: edit_session_ttl(),
        }
    }
}

impl Config for LorebooksConfig {
    fn key() -> &'static str {
        "lorebooks"
    }
}
