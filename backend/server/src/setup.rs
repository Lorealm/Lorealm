use std::{io::IsTerminal, path::PathBuf, sync::Arc};

use anyhow::{Context, bail};
use dialoguer::{Confirm, Input, Password, Select, theme::ColorfulTheme};
use lorealm_storage::{BackendConfig, CacheConfig, StorageConfig, config::DEFAULT_MAX_BACKUPS};
use serde_json::json;

use crate::{
    config::{HostingConfig, MinMax, UserConfig},
    core::AppState,
    services::backup,
    telemetry::redact,
    util::scaffold_user,
};

enum StorageSetup {
    Local,
    Hosted,
    Advanced,
}

pub async fn run_storage_setup(state: &Arc<AppState>) -> anyhow::Result<()> {
    let theme = ColorfulTheme::default();

    let backends = [
        "Local Use (few users, local network only)",
        "Server Use (more users, hosted instance)",
        "Advanced (cherry pick your own)",
    ];
    let backend = match Select::with_theme(&theme)
        .with_prompt("How would you like to configure this server?")
        .items(backends)
        .default(0)
        .interact()?
    {
        0 => StorageSetup::Local,
        1 => StorageSetup::Hosted,
        _ => StorageSetup::Advanced,
    };

    let config = match backend {
        StorageSetup::Local => {
            state
                .config()
                .patch_by_key("users", json!({ "password_length": { "min": 1 } }))?;
            lorealm_storage::StorageConfig::local_default()
        }
        StorageSetup::Hosted => {
            let conn_string: String = Input::with_theme(&theme)
                .with_prompt("Postgres connection string")
                .default("postgresql://localhost/lorealm".to_string())
                .interact_text()?;

            let create_automatically: bool = Confirm::with_theme(&theme)
                .with_prompt("Create Postgres database automatically?")
                .default(true)
                .show_default(true)
                .interact()?;

            let backends = vec![BackendConfig::Postgres {
                connection_string: Some(conn_string),
                max_connections: 10,
                create_automatically,
            }];

            let data_dir: String = Input::with_theme(&theme)
                .with_prompt("Data directory (for file blobs)")
                .default("data".to_string())
                .interact_text()?;

            let cache = match Confirm::with_theme(&theme)
                .with_prompt("Configure Cache? (Redis)")
                .default(false)
                .show_default(true)
                .interact()?
            {
                true => {
                    let redis_url: String = Input::with_theme(&theme)
                        .with_prompt("Redis connection string")
                        .default("redis://localhost:6379".to_string())
                        .interact_text()?;

                    let key_prefix: String = Input::with_theme(&theme)
                        .with_prompt("Redis key prefix")
                        .default("lorealm".to_string())
                        .interact_text()?;

                    Some(CacheConfig {
                        redis_url,
                        ttl_seconds: 300,
                        key_prefix,
                    })
                }
                false => None,
            };

            lorealm_storage::StorageConfig {
                backends,
                data_directory: PathBuf::from(data_dir),
                require_postgres_fallback: true,
                max_backups: DEFAULT_MAX_BACKUPS,
                cache,
            }
        }
        StorageSetup::Advanced => {
            let users = prompt_user_config(&theme, state.config().get::<UserConfig>())?;
            state.config().patch_by_key("users", json!(users))?;
            prompt_storage_config(&theme)?
        }
    };

    apply_storage(state, config).await
}

fn prompt_storage_config(theme: &ColorfulTheme) -> anyhow::Result<StorageConfig> {
    let postgres = Select::with_theme(theme)
        .with_prompt("Database")
        .items(["SQLite (single file)", "Postgres"])
        .default(0)
        .interact()?
        == 1;

    let backend = if postgres {
        BackendConfig::Postgres {
            connection_string: Some(
                Input::with_theme(theme)
                    .with_prompt("Postgres connection string")
                    .default("postgresql://localhost/lorealm".to_string())
                    .interact_text()?,
            ),
            max_connections: Input::with_theme(theme)
                .with_prompt("Max database connections")
                .default(10)
                .interact_text()?,
            create_automatically: Confirm::with_theme(theme)
                .with_prompt("Create Postgres database automatically?")
                .default(true)
                .interact()?,
        }
    } else {
        BackendConfig::Sqlite {
            path: PathBuf::from(
                Input::<String>::with_theme(theme)
                    .with_prompt("SQLite database file")
                    .default("data/lorealm.db".to_string())
                    .interact_text()?,
            ),
            max_connections: Input::with_theme(theme)
                .with_prompt("Max database connections")
                .default(5)
                .interact_text()?,
            create_automatically: Confirm::with_theme(theme)
                .with_prompt("Create SQLite database file automatically?")
                .default(true)
                .interact()?,
        }
    };

    let data_dir: String = Input::with_theme(theme)
        .with_prompt("Data directory (for file blobs)")
        .default("data".to_string())
        .interact_text()?;

    let cache = if Confirm::with_theme(theme)
        .with_prompt("Configure Cache? (Redis)")
        .default(false)
        .interact()?
    {
        let defaults = CacheConfig::default();
        Some(CacheConfig {
            redis_url: Input::with_theme(theme)
                .with_prompt("Redis connection string")
                .default(defaults.redis_url)
                .interact_text()?,
            ttl_seconds: Input::with_theme(theme)
                .with_prompt("Cache TTL (seconds)")
                .default(defaults.ttl_seconds)
                .interact_text()?,
            key_prefix: Input::with_theme(theme)
                .with_prompt("Redis key prefix")
                .default(defaults.key_prefix)
                .interact_text()?,
        })
    } else {
        None
    };

    Ok(StorageConfig {
        backends: vec![backend],
        data_directory: PathBuf::from(data_dir),
        require_postgres_fallback: postgres,
        max_backups: DEFAULT_MAX_BACKUPS,
        cache,
    })
}

fn prompt_user_config(theme: &ColorfulTheme, current: UserConfig) -> anyhow::Result<UserConfig> {
    Ok(UserConfig {
        password_length: prompt_min_max(theme, "Password length", current.password_length)?,
        username_length: prompt_min_max(theme, "Username length", current.username_length)?,
        disable_register: !Confirm::with_theme(theme)
            .with_prompt("Let anyone register without an invite?")
            .default(!current.disable_register)
            .interact()?,
        ..current
    })
}

fn prompt_min_max(theme: &ColorfulTheme, label: &str, current: MinMax) -> anyhow::Result<MinMax> {
    let min: usize = Input::with_theme(theme)
        .with_prompt(format!("{label}: minimum"))
        .default(current.min)
        .validate_with(|v: &usize| {
            if *v >= 1 {
                Ok(())
            } else {
                Err("Must be at least 1")
            }
        })
        .interact_text()?;

    let max: usize = Input::with_theme(theme)
        .with_prompt(format!("{label}: maximum"))
        .default(current.max.max(min))
        .validate_with(|v: &usize| {
            if *v >= min {
                Ok(())
            } else {
                Err("Must not be below the minimum")
            }
        })
        .interact_text()?;

    Ok(MinMax { min, max })
}

async fn apply_storage(state: &Arc<AppState>, config: StorageConfig) -> anyhow::Result<()> {
    state.config().patch_by_key("storage", json!(config))?;
    state.init_storage(config).await?;

    Ok(())
}

/// Postgres when `LOREALM_POSTGRES_URL` is set, SQLite otherwise.
fn env_storage_config() -> StorageConfig {
    if env("LOREALM_POSTGRES_URL").is_none() {
        return StorageConfig::local_default();
    }

    StorageConfig {
        backends: vec![BackendConfig::Postgres {
            connection_string: None,
            max_connections: 10,
            create_automatically: true,
        }],
        data_directory: PathBuf::from("data"),
        require_postgres_fallback: true,
        max_backups: DEFAULT_MAX_BACKUPS,
        cache: env("LOREALM_REDIS_URL").map(|redis_url| CacheConfig {
            redis_url,
            ..CacheConfig::default()
        }),
    }
}

/// Admin credentials for unattended setup, if they are set.
fn env_admin() -> anyhow::Result<Option<(String, String)>> {
    match (env("LOREALM_ADMIN_USERNAME"), env("LOREALM_ADMIN_PASSWORD")) {
        (Some(username), Some(password)) => Ok(Some((username, password))),
        (None, None) => Ok(None),
        _ => bail!("set both LOREALM_ADMIN_USERNAME and LOREALM_ADMIN_PASSWORD, or neither"),
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

async fn create_admin(
    state: &Arc<AppState>,
    username: String,
    password: String,
    scaffold: bool,
) -> anyhow::Result<()> {
    let user = state
        .services()
        .users()
        .register(username, None, password)
        .await?;

    state
        .services()
        .permissions()
        .claim_administrator_if_unclaimed(user.id)
        .await?;

    if scaffold {
        scaffold_user(state, &user).await?;
    }

    Ok(())
}

pub async fn run_admin_setup(state: &Arc<AppState>) -> anyhow::Result<()> {
    let theme = ColorfulTheme::default();

    let admin_user: String = Input::with_theme(&theme)
        .with_prompt("Admin username")
        .validate_with(|input: &String| {
            if input.trim().len() >= 3 {
                Ok(())
            } else {
                Err("Username must be at least 3 characters")
            }
        })
        .interact_text()?;

    let admin_password = Password::with_theme(&theme)
        .with_prompt("Admin password")
        .with_confirmation("Confirm password", "Passwords don't match")
        .interact()?;

    let scaffold = Confirm::with_theme(&theme)
        .with_prompt("Would you like to scaffold default resources?")
        .default(true)
        .interact()?;

    create_admin(state, admin_user, admin_password, scaffold).await
}

pub async fn run_setup(state: Arc<AppState>) -> anyhow::Result<()> {
    let mut cfg_host = state.config().get::<HostingConfig>();

    let curr_version = env!("CARGO_PKG_VERSION");

    if cfg_host.last_setup_version.is_none() {
        if let Some((username, password)) = env_admin()? {
            tracing::info!("running first-time setup from environment variables");
            apply_storage(&state, env_storage_config()).await?;
            let scaffold = state.config().get::<UserConfig>().create_default_resources;
            create_admin(&state, username, password, scaffold).await?;
        } else if std::io::stderr().is_terminal() {
            run_storage_setup(&state).await?;
            run_admin_setup(&state).await?;
        } else {
            bail!(
                "first-time setup needs a terminal; run interactively once, or set \
                 LOREALM_ADMIN_USERNAME and LOREALM_ADMIN_PASSWORD"
            );
        }

        cfg_host.last_setup_version = Some(curr_version.to_string());
        state.config().patch_by_key("hosting", json!(cfg_host))?;
        return Ok(());
    }

    let cfg_storage = state.config().get::<StorageConfig>();
    let last_version = cfg_host.last_setup_version.clone().unwrap();
    let upgrading = last_version != curr_version;

    if upgrading {
        let label = format!("v{last_version}-to-v{curr_version}");
        let path = backup::create(&cfg_storage, state.config().path(), &label)
            .await
            .context("could not back up the server before updating")?;
        tracing::info!(path = %redact::path(&path), "backed up the server before updating");
        if let Err(e) = backup::prune(&cfg_storage).await {
            tracing::warn!("could not delete old backups: {e:#}");
        }
    }

    state.init_storage(cfg_storage).await?;

    if upgrading {
        cfg_host.last_setup_version = Some(curr_version.to_string());
        state.config().patch_by_key("hosting", json!(cfg_host))?;
    }

    Ok(())
}
