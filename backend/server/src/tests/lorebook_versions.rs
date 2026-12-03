use std::sync::Arc;

use lorealm_storage::{
    Storage, StorageCore,
    backends::{MemoryStorage, SqliteStorage},
    models::{CreateUser, Snowflake},
};

use crate::{
    config::LorebooksConfig,
    errors::ContextError,
    services::{
        lorebook::{CreateLorebook, LorebookService, UpdateLorebook},
        snowflake::SnowflakeService,
    },
};

struct Env {
    storage: Arc<dyn Storage>,
    snow: Arc<SnowflakeService>,
    _dir: Option<tempfile::TempDir>,
}

impl Env {
    fn lorebooks(&self, ttl: u64) -> LorebookService {
        let config = LorebooksConfig {
            edit_session_ttl: ttl,
        };
        LorebookService::new(Arc::clone(&self.storage), Arc::clone(&self.snow), config)
    }

    async fn user(&self, name: &str) -> Snowflake {
        let id = self.snow.generate();
        self.storage
            .create_user(&CreateUser {
                id,
                username: name.into(),
                email: None,
                password_hash: "hash".into(),
            })
            .await
            .unwrap();
        id
    }
}

async fn both() -> [Env; 2] {
    let dir = tempfile::tempdir().unwrap();
    let mut db = SqliteStorage::new(dir.path().join("test.db"), 5, true)
        .await
        .unwrap();
    db.initialize().await.unwrap();
    let env = |storage, _dir| Env {
        storage,
        snow: Arc::new(SnowflakeService::new(0)),
        _dir,
    };
    [
        env(Arc::new(MemoryStorage::new()) as Arc<dyn Storage>, None),
        env(Arc::new(db), Some(dir)),
    ]
}

fn named(name: &str) -> CreateLorebook {
    CreateLorebook {
        name: name.into(),
        description: None,
        _preset: None,
    }
}

fn rename(name: &str) -> UpdateLorebook {
    UpdateLorebook {
        name: Some(name.into()),
        description: None,
        config: None,
    }
}

#[tokio::test]
async fn edits_within_a_session_share_one_version() {
    for e in both().await {
        let lorebooks = e.lorebooks(600);
        let owner = e.user("owner").await;
        let book = lorebooks
            .create_lorebook(owner, named("first"))
            .await
            .unwrap();

        lorebooks
            .update_lorebook(book.id, owner, rename("second"))
            .await
            .unwrap();
        let entry = lorebooks.create_entry(book.id, owner).await.unwrap();
        lorebooks
            .delete_entry(book.id, entry.id, owner)
            .await
            .unwrap();

        let versions = lorebooks.list_versions(book.id, owner).await.unwrap();
        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0].id, book.current_version_id);
        let saved = lorebooks
            .load_version(book.id, book.current_version_id, owner)
            .await
            .unwrap();
        assert_eq!(saved.name, "second");
    }
}

#[tokio::test]
async fn an_expired_session_starts_a_new_version() {
    for e in both().await {
        let lorebooks = e.lorebooks(0);
        let owner = e.user("owner").await;
        let book = lorebooks
            .create_lorebook(owner, named("first"))
            .await
            .unwrap();
        let updated = lorebooks
            .update_lorebook(book.id, owner, rename("second"))
            .await
            .unwrap();

        assert_ne!(updated.current_version_id, book.current_version_id);
        let versions = lorebooks.list_versions(book.id, owner).await.unwrap();
        assert_eq!(versions.len(), 2);
        let old = lorebooks
            .load_version(book.id, book.current_version_id, owner)
            .await
            .unwrap();
        assert_eq!(old.name, "first");
    }
}

#[tokio::test]
async fn editing_a_copy_keeps_the_copy_as_it_was_made() {
    for e in both().await {
        let lorebooks = e.lorebooks(600);
        let owner = e.user("owner").await;
        let original = lorebooks
            .create_lorebook(owner, named("original"))
            .await
            .unwrap();
        let copy = lorebooks
            .duplicate_lorebook(original.id, owner)
            .await
            .unwrap();
        lorebooks
            .update_lorebook(copy.id, owner, rename("changed"))
            .await
            .unwrap();

        let made = lorebooks
            .load_version(copy.id, copy.current_version_id, owner)
            .await
            .unwrap();
        assert_eq!(made.name, "original (copy)");
        let versions = lorebooks.list_versions(copy.id, owner).await.unwrap();
        assert_eq!(versions.len(), 2);
    }
}

#[tokio::test]
async fn versions_are_only_shown_to_the_owner() {
    for e in both().await {
        let lorebooks = e.lorebooks(600);
        let owner = e.user("owner").await;
        let other = e.user("other").await;
        let book = lorebooks
            .create_lorebook(owner, named("private"))
            .await
            .unwrap();

        let listed = lorebooks.list_versions(book.id, other).await;
        assert!(matches!(listed, Err(ContextError::Lorebook(_))));
        let loaded = lorebooks
            .load_version(book.id, book.current_version_id, other)
            .await;
        assert!(matches!(loaded, Err(ContextError::Lorebook(_))));
    }
}
