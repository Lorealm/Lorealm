//! Characters and their versions.

use lorealm_storage::models::*;
use lorealm_storage::{Storage, StorageError};

use crate::support::*;

conformance!(
    deleted_widgets_are_detached,
    deleted_attachments_are_detached,
    characters_round_trip_and_list,
    character_attachments_keep_their_order,
    character_versions_accumulate_and_restore,
    update_current_rewrites_the_head_version,
    deleting_a_character_removes_its_versions,
);

async fn characters_round_trip_and_list(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let other = user(s, 101).await;
    assert!(s.list_characters(owner).await.unwrap().is_empty());

    let aria = character(1000, owner, "Aria");
    let saved = s.save_character(&aria, VersionedSaveMode::NewVersion).await;
    assert_eq!(saved.unwrap(), aria.current_version_id);

    let mut found = s.get_character(aria.id).await.unwrap().unwrap();
    found.metadata.tags.sort();
    assert_same(&found, &aria);
    assert!(s.get_character(id(999)).await.unwrap().is_none());

    let listed = s.list_characters(owner).await.unwrap();
    assert_eq!(listed.len(), 1);

    let summary = &listed[0];
    assert_eq!((summary.id, summary.user_id), (aria.id, owner));
    assert_eq!(summary.name, "Aria");
    assert_eq!(summary.display_name.as_deref(), Some("Aria (display)"));
    assert_eq!(summary.avatar_uri.as_deref(), Some("sha256:avatar"));
    assert_eq!(summary.card_version, "1.2.0");
    assert_eq!(sorted(summary.tags.clone()), ["blue", "red"]);
    assert!(s.list_characters(other).await.unwrap().is_empty());

    let owned = s.list_characters_by_owner(owner).await.unwrap();
    assert_eq!(owned.len(), 1);
    assert_eq!(owned[0].definition.greetings.len(), 2);
}

async fn character_attachments_keep_their_order(s: &dyn Storage) {
    let owner = user(s, 100).await;
    for (n, name) in [(2000, "one"), (2100, "two")] {
        s.save_lorebook(&lorebook(n, owner, name), VersionedSaveMode::NewVersion)
            .await
            .unwrap();
    }

    s.save_tool(tool(3000, owner, "a")).await.unwrap();
    s.save_tool(tool(3001, owner, "b")).await.unwrap();

    let mut aria = character(1000, owner, "Aria");
    aria.lorebook_ids = vec![id(2100), id(2000)];
    aria.tool_ids = vec![id(3001), id(3000)];
    s.save_character(&aria, VersionedSaveMode::NewVersion)
        .await
        .unwrap();

    let found = s.get_character(aria.id).await.unwrap().unwrap();
    assert_eq!(found.lorebook_ids, aria.lorebook_ids);
    assert_eq!(found.tool_ids, aria.tool_ids);
}

async fn deleted_attachments_are_detached(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.save_lorebook(
        &lorebook(2000, owner, "book"),
        VersionedSaveMode::NewVersion,
    )
    .await
    .unwrap();
    s.save_tool(tool(3000, owner, "a")).await.unwrap();

    let mut aria = character(1000, owner, "Aria");
    aria.lorebook_ids = vec![id(2000)];
    aria.tool_ids = vec![id(3000)];
    s.save_character(&aria, VersionedSaveMode::NewVersion)
        .await
        .unwrap();

    assert!(s.get_character(aria.id).await.unwrap().is_some());

    assert!(s.delete_lorebook(id(2000)).await.unwrap());
    s.delete_tool(id(3000)).await.unwrap();
    let found = s.get_character(aria.id).await.unwrap().unwrap();
    assert!(found.lorebook_ids.is_empty(), "{:?}", found.lorebook_ids);
    assert!(found.tool_ids.is_empty(), "{:?}", found.tool_ids);
}

/// Saves a character as "V1" then "V2" and returns the two version ids.
async fn two_versions(s: &dyn Storage) -> (Character, Snowflake, Snowflake) {
    let owner = user(s, 100).await;
    let mut ch = character(1000, owner, "V1");
    s.save_character(&ch, VersionedSaveMode::NewVersion)
        .await
        .unwrap();
    assert!(s.get_character(ch.id).await.unwrap().is_some());
    assert_eq!(s.list_characters(owner).await.unwrap().len(), 1);

    let first = ch.current_version_id;
    ch.current_version_id = id(1500);
    ch.definition.name = "V2".into();
    s.save_character(&ch, VersionedSaveMode::NewVersion)
        .await
        .unwrap();
    (ch, first, id(1500))
}

async fn name_of(s: &dyn Storage, character: Snowflake) -> String {
    let found = s.get_character(character).await.unwrap().unwrap();
    found.definition.name
}

async fn character_versions_accumulate_and_restore(s: &dyn Storage) {
    let (ch, first, second) = two_versions(s).await;
    assert_eq!(name_of(s, ch.id).await, "V2");
    assert_eq!(s.get_latest_version(ch.id).await.unwrap(), second);
    assert_eq!(s.list_characters(ch.user_id).await.unwrap()[0].name, "V2");

    let mut versions = s.list_character_versions(ch.id).await.unwrap();
    versions.sort_by_key(|v| v.version_num);
    let numbered: Vec<_> = versions.iter().map(|v| (v.version_num, v.id)).collect();
    assert_eq!(numbered, [(1, first), (2, second)]);

    let old = s.get_character_at_version(ch.id, first).await.unwrap();
    assert_eq!(old.unwrap().definition.name, "V1");
    let absent = s.get_character_at_version(ch.id, id(999)).await.unwrap();
    assert!(absent.is_none());

    let restored = s.restore_character_version(ch.id, first, id(1600)).await;
    assert_eq!(restored.unwrap(), id(1600));
    assert_eq!(name_of(s, ch.id).await, "V1");
    assert_eq!(s.list_characters(ch.user_id).await.unwrap()[0].name, "V1");
    assert_eq!(s.list_character_versions(ch.id).await.unwrap().len(), 3);

    let missing = s.restore_character_version(ch.id, id(999), id(1700)).await;
    assert!(
        matches!(missing, Err(StorageError::NotFound(_))),
        "{missing:?}"
    );
}

async fn update_current_rewrites_the_head_version(s: &dyn Storage) {
    let (mut ch, first, second) = two_versions(s).await;
    assert!(
        s.get_character_at_version(ch.id, second)
            .await
            .unwrap()
            .is_some()
    );

    ch.definition.name = "V2 amended".into();
    s.save_character(&ch, VersionedSaveMode::UpdateCurrent)
        .await
        .unwrap();

    assert_eq!(name_of(s, ch.id).await, "V2 amended");
    assert_eq!(s.list_character_versions(ch.id).await.unwrap().len(), 2);

    let at_second = s.get_character_at_version(ch.id, second).await.unwrap();
    assert_eq!(at_second.unwrap().definition.name, "V2 amended");

    let at_first = s.get_character_at_version(ch.id, first).await.unwrap();
    assert_eq!(at_first.unwrap().definition.name, "V1");
}

async fn deleting_a_character_removes_its_versions(s: &dyn Storage) {
    let (ch, first, _) = two_versions(s).await;
    assert!(s.get_character(ch.id).await.unwrap().is_some());
    assert!(
        s.get_character_at_version(ch.id, first)
            .await
            .unwrap()
            .is_some()
    );

    assert!(s.delete_character(ch.id).await.unwrap());
    assert!(!s.delete_character(ch.id).await.unwrap());
    assert!(s.get_character(ch.id).await.unwrap().is_none());
    assert!(s.list_characters(ch.user_id).await.unwrap().is_empty());
    assert!(s.list_character_versions(ch.id).await.unwrap().is_empty());
    let gone = s.get_character_at_version(ch.id, first).await.unwrap();
    assert!(gone.is_none());
}

async fn deleted_widgets_are_detached(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.save_widget(UserWidget {
        id: id(4000),
        user_id: owner,
        name: "hud".into(),
        description: String::new(),
        source: String::new(),
        prompt: String::new(),
        render: String::new(),
        tools: vec![],
        enabled: true,
        placement: WidgetPlacement::default(),
        mode: WidgetMode::default(),
        props: vec![],
        created_at: at(0),
        updated_at: at(0),
    })
    .await
    .unwrap();
    let mut aria = character(1000, owner, "Aria");
    aria.widget_ids = vec![id(4000)];
    s.save_character(&aria, VersionedSaveMode::NewVersion)
        .await
        .unwrap();
    let found = s.get_character(aria.id).await.unwrap().unwrap();
    assert_eq!(found.widget_ids, [id(4000)]);

    s.delete_widget(id(4000)).await.unwrap();
    let found = s.get_character(aria.id).await.unwrap().unwrap();
    assert!(found.widget_ids.is_empty(), "{:?}", found.widget_ids);
}
