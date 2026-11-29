//! Lorebooks, their versions, and the globally enabled set.

use lorealm_storage::models::*;
use lorealm_storage::{Storage, StorageError};

use crate::support::*;

conformance!(
    update_current_rewrites_the_head_lorebook_version,
    lorebook_listing_counts_entries,
    unset_enabled_lorebooks_read_as_empty,
    deleted_lorebooks_are_disabled,
    lorebooks_round_trip_and_list,
    lorebook_versions_accumulate_and_restore,
    enabled_lorebooks_keep_their_order,
);

async fn lorebooks_round_trip_and_list(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let book = lorebook(1000, owner, "atlas");
    let saved = s
        .save_lorebook(&book, VersionedSaveMode::NewVersion)
        .await
        .unwrap();
    assert_eq!(saved, book.current_version_id);
    let found = s.get_lorebook(book.id).await.unwrap().unwrap();
    assert_same(&found, &book);

    let listed = s.list_lorebooks_by_owner(owner).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, book.id);
    assert_eq!(listed[0].name, "atlas");

    assert!(s.delete_lorebook(book.id).await.unwrap());
    assert!(!s.delete_lorebook(book.id).await.unwrap());
    assert!(s.get_lorebook(book.id).await.unwrap().is_none());
    assert!(s.list_lorebooks_by_owner(owner).await.unwrap().is_empty());
    assert!(s.list_lorebook_versions(book.id).await.unwrap().is_empty());
}

async fn lorebook_versions_accumulate_and_restore(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let mut book = lorebook(1000, owner, "first");
    s.save_lorebook(&book, VersionedSaveMode::NewVersion)
        .await
        .unwrap();
    assert!(s.get_lorebook(book.id).await.unwrap().is_some());
    let first = book.current_version_id;

    book.current_version_id = id(1500);
    book.name = "second".into();
    book.entries[0].source = "rewritten".into();
    s.save_lorebook(&book, VersionedSaveMode::NewVersion)
        .await
        .unwrap();
    let head = s.get_lorebook(book.id).await.unwrap().unwrap();
    assert_eq!(head.name, "second");
    assert_eq!(head.entries[0].source, "rewritten");

    let mut versions = s.list_lorebook_versions(book.id).await.unwrap();
    versions.sort_by_key(|v| v.version_num);
    let numbered: Vec<_> = versions
        .iter()
        .map(|v| (v.version_num, v.id, v.book_version.as_str()))
        .collect();
    assert_eq!(numbered, [(1, first, "2"), (2, id(1500), "2")]);

    let old = s.get_lorebook_at_version(book.id, first).await.unwrap();
    let old = old.unwrap();
    assert_eq!(old.name, "first");
    assert_eq!(old.entries[0].source, "source");

    let restored = s.restore_lorebook_version(book.id, first, id(1600)).await;
    assert_eq!(restored.unwrap(), id(1600));
    let head = s.get_lorebook(book.id).await.unwrap().unwrap();
    assert_eq!(head.name, "first");
    assert_eq!(head.current_version_id, id(1600));
    assert_eq!(s.list_lorebook_versions(book.id).await.unwrap().len(), 3);

    let missing = s.restore_lorebook_version(book.id, id(999), id(1700)).await;
    assert!(
        matches!(missing, Err(StorageError::NotFound(_))),
        "{missing:?}"
    );
}

async fn enabled_lorebooks_keep_their_order(s: &dyn Storage) {
    let owner = user(s, 100).await;
    for n in [1000, 2000] {
        s.save_lorebook(&lorebook(n, owner, "book"), VersionedSaveMode::NewVersion)
            .await
            .unwrap();
    }
    for order in [vec![id(2000), id(1000)], vec![id(1000), id(2000)]] {
        s.set_enabled_lorebooks(owner, &order).await.unwrap();
        assert_eq!(s.list_enabled_lorebooks(owner).await.unwrap(), order);
    }
    s.set_enabled_lorebooks(owner, &[]).await.unwrap();
    assert!(s.list_enabled_lorebooks(owner).await.unwrap().is_empty());
}

async fn unset_enabled_lorebooks_read_as_empty(s: &dyn Storage) {
    let owner = user(s, 100).await;
    // `NotFound` is accepted: the state service reads it as "none".
    let enabled = s.list_enabled_lorebooks(owner).await;
    assert!(
        matches!(&enabled, Ok(ids) if ids.is_empty())
            || matches!(enabled, Err(StorageError::NotFound(_))),
        "{enabled:?}"
    );
}

async fn deleted_lorebooks_are_disabled(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.save_lorebook(
        &lorebook(1000, owner, "book"),
        VersionedSaveMode::NewVersion,
    )
    .await
    .unwrap();
    s.set_enabled_lorebooks(owner, &[id(1000)]).await.unwrap();
    assert_eq!(s.list_enabled_lorebooks(owner).await.unwrap(), [id(1000)]);
    assert!(s.delete_lorebook(id(1000)).await.unwrap());
    assert!(s.list_enabled_lorebooks(owner).await.unwrap().is_empty());
}

async fn lorebook_listing_counts_entries(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.save_lorebook(
        &lorebook(1000, owner, "atlas"),
        VersionedSaveMode::NewVersion,
    )
    .await
    .unwrap();
    let listed = s.list_lorebooks_by_owner(owner).await.unwrap();
    assert_eq!(listed[0].entry_count, 1);
}

async fn update_current_rewrites_the_head_lorebook_version(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let mut book = lorebook(1000, owner, "first");
    s.save_lorebook(&book, VersionedSaveMode::NewVersion)
        .await
        .unwrap();
    let first = book.current_version_id;
    book.current_version_id = id(1500);
    book.name = "second".into();
    s.save_lorebook(&book, VersionedSaveMode::NewVersion)
        .await
        .unwrap();
    // Read it first, so a cache has the version before it changes.
    let cached = s.get_lorebook_at_version(book.id, id(1500)).await.unwrap();
    assert_eq!(cached.unwrap().name, "second");

    book.name = "second amended".into();
    s.save_lorebook(&book, VersionedSaveMode::UpdateCurrent)
        .await
        .unwrap();
    let head = s.get_lorebook(book.id).await.unwrap().unwrap();
    assert_eq!(head.name, "second amended");
    let amended = s.get_lorebook_at_version(book.id, id(1500)).await.unwrap();
    assert_eq!(amended.unwrap().name, "second amended");
    let old = s.get_lorebook_at_version(book.id, first).await.unwrap();
    assert_eq!(old.unwrap().name, "first");
    assert_eq!(s.list_lorebook_versions(book.id).await.unwrap().len(), 2);

    book.current_version_id = id(999);
    book.name = "nowhere".into();
    let missing = s
        .save_lorebook(&book, VersionedSaveMode::UpdateCurrent)
        .await;
    assert!(
        matches!(missing, Err(StorageError::NotFound(_))),
        "{missing:?}"
    );
    let head = s.get_lorebook(book.id).await.unwrap().unwrap();
    assert_eq!(head.name, "second amended");
}
