//! Whole-server backups, kept under `{data_directory}/backups`.

use std::path::{Path, PathBuf};

use anyhow::Context;
use lorealm_storage::{BackendConfig, StorageConfig, backends::SqliteStorage};

/// Back up the server into a new `{data_directory}/backups/{timestamp}-{label}`.
///
/// Postgres databases are not included.
pub async fn create(
    storage: &StorageConfig,
    config_path: &Path,
    label: &str,
) -> anyhow::Result<PathBuf> {
    let data = storage.data_directory.canonicalize()?;
    let backups = data.join("backups");
    let name = format!("{}-{label}", chrono::Utc::now().format("%Y%m%dT%H%M%SZ"));
    let dest = backups.join(name);
    
    tokio::fs::create_dir_all(&backups).await?;
    tokio::fs::create_dir(&dest)
        .await
        .with_context(|| format!("could not create {dest:?}"))?;

    let mut databases = Vec::new();
    
    for backend in &storage.backends {
        match backend {
            BackendConfig::Sqlite { path, .. } if path.exists() => {
                databases.push(path.canonicalize()?);
            }
            BackendConfig::Postgres { .. } => {
                tracing::warn!("backups do not include Postgres databases, use pg_dump for those");
            }
            _ => {}
        }
    }

    // Live databases are snapshotted below, a raw copy of them could be torn.
    let skip = {
        let (data, databases) = (data.clone(), databases.clone());
        move |path: &Path| {
            let s = path.to_string_lossy();
            let base = s
                .strip_suffix("-wal")
                .or_else(|| s.strip_suffix("-shm"))
                .unwrap_or(&s);
            path == data.join("backups")
                || path == data.join("tmp")
                || databases.iter().any(|db| Path::new(base) == db)
        }
    };
    
    let (from, to) = (data.clone(), dest.clone());
    tokio::task::spawn_blocking(move || copy_tree(&from, &to, &skip)).await??;

    for db in &databases {
        let target = match db.strip_prefix(&data) {
            Ok(relative) => dest.join(relative),
            Err(_) => dest.join(db.file_name().unwrap_or_default()),
        };
        
        if let Some(parent) = target.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        
        SqliteStorage::snapshot(db, &target).await?;
    }

    if let Some(file_name) = config_path.file_name() {
        tokio::fs::copy(config_path, dest.join(file_name)).await?;
    }

    Ok(dest)
}

/// Delete the oldest automatic backups past `storage.max_backups`.
///
/// Manual backups and folders this module did not make are kept.
pub async fn prune(storage: &StorageConfig) -> anyhow::Result<()> {
    if storage.max_backups == 0 {
        return Ok(());
    }

    let mut automatic = Vec::new();
    let mut entries = tokio::fs::read_dir(storage.data_directory.join("backups")).await?;
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().await?.is_dir() && name.get(16..).is_some_and(|l| l.starts_with("-v"))
        {
            automatic.push(entry.path());
        }
    }

    // Names start with a UTC timestamp, so they sort oldest first.
    automatic.sort();
    let excess = automatic.len().saturating_sub(storage.max_backups);
    for path in &automatic[..excess] {
        tokio::fs::remove_dir_all(path).await?;
    }

    Ok(())
}

fn copy_tree(src: &Path, dest: &Path, skip: &dyn Fn(&Path) -> bool) -> std::io::Result<()> {
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        
        if skip(&path) {
            continue;
        }
        
        let to = dest.join(entry.file_name());
        
        if entry.file_type()?.is_dir() {
            std::fs::create_dir(&to)?;
            copy_tree(&path, &to, skip)?;
        } else {
            std::fs::copy(&path, &to)?;
        }
    }
    
    Ok(())
}
