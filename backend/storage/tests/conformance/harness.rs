use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use lorealm_storage::backends::{CachedStorage, MemoryStorage, PostgresStorage, SqliteStorage};
use lorealm_storage::{Storage, StorageCore};
use sqlx::migrate::MigrateDatabase;
use tempfile::TempDir;

const POSTGRES_URL: &str = "LOREALM_TEST_POSTGRES_URL";
const REDIS_URL: &str = "LOREALM_TEST_REDIS_URL";

/// An empty, migrated store plus whatever has to outlive it.
pub struct Backend {
    pub store: Box<dyn Storage>,
    _dir: Option<TempDir>,
    database_url: Option<String>,
}

impl Backend {
    pub async fn memory() -> Self {
        Self {
            store: Box::new(MemoryStorage::new()),
            _dir: None,
            database_url: None,
        }
    }

    pub async fn sqlite() -> Self {
        let (store, dir) = sqlite_store().await;
        Self {
            store: Box::new(store),
            _dir: Some(dir),
            database_url: None,
        }
    }

    pub async fn postgres() -> Self {
        let url = with_database(&required_env(POSTGRES_URL), &unique_name());
        let mut store = PostgresStorage::new(&url, 2, true)
            .await
            .expect("connect to postgres");
        store.initialize().await.expect("migrate postgres");
        Self {
            store: Box::new(store),
            _dir: None,
            database_url: Some(url),
        }
    }

    /// The Redis cache over SQLite.
    pub async fn cached() -> Self {
        let redis_url = required_env(REDIS_URL);
        let (inner, dir) = sqlite_store().await;
        let store = CachedStorage::new(Arc::new(inner), &redis_url, 60, unique_name())
            .await
            .expect("connect to redis");
        assert!(store.is_available().await, "redis does not answer");
        Self {
            store: Box::new(store),
            _dir: Some(dir),
            database_url: None,
        }
    }

    /// Drops the per-test database.
    pub async fn finish(self) {
        drop(self.store);
        if let Some(url) = self.database_url {
            sqlx::Postgres::force_drop_database(&url)
                .await
                .expect("drop test database");
        }
    }
}

async fn sqlite_store() -> (SqliteStorage, TempDir) {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut store = SqliteStorage::new(dir.path().join("test.db"), 5, true)
        .await
        .expect("open sqlite");
    store.initialize().await.expect("migrate sqlite");
    (store, dir)
}

fn required_env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} must be set to run this test"))
}

/// Unique across tests and runs; names databases and cache prefixes.
fn unique_name() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    format!(
        "conformance_{nanos}_{}",
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// `url` pointed at another database, keeping any query parameters.
fn with_database(url: &str, database: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (url, None),
    };
    let authority = base.find("://").expect("postgres URL") + 3;
    let end = base[authority..]
        .find('/')
        .map_or(base.len(), |i| authority + i);
    let mut out = format!("{}/{database}", &base[..end]);
    if let Some(query) = query {
        out.push('?');
        out.push_str(query);
    }
    out
}

macro_rules! conformance {
    ($($case:ident),* $(,)?) => {$(
        mod $case {
            use crate::harness::Backend;

            #[tokio::test]
            async fn memory() {
                let backend = Backend::memory().await;
                super::$case(&*backend.store).await;
                backend.finish().await;
            }

            #[tokio::test]
            async fn sqlite() {
                let backend = Backend::sqlite().await;
                super::$case(&*backend.store).await;
                backend.finish().await;
            }

            #[tokio::test]
            #[ignore = "needs LOREALM_TEST_POSTGRES_URL"]
            async fn postgres() {
                let backend = Backend::postgres().await;
                super::$case(&*backend.store).await;
                backend.finish().await;
            }

            #[tokio::test]
            #[ignore = "needs LOREALM_TEST_REDIS_URL"]
            async fn cached() {
                let backend = Backend::cached().await;
                super::$case(&*backend.store).await;
                backend.finish().await;
            }
        }
    )*};
}
