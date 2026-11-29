//! Realms, their versions, and conversation casts.

use lorealm_storage::models::*;
use lorealm_storage::{Storage, StorageError};
use serde_json::json;

use crate::support::*;

conformance!(
    deleted_realms_are_unlinked_from_conversations,
    restoring_a_realm_restores_its_tags,
    realms_round_trip_and_list,
    realm_versions_accumulate_and_restore,
    casts_belong_to_conversations,
);

fn agent(handle: &str, owner: Snowflake) -> RealmAgent {
    serde_json::from_value(json!({
        "handle": handle,
        "name": "Agent",
        "kind": "llm",
        "character_id": null,
        "char_version_id": null,
        "template_id": null,
        "profile_id": null,
        "persona_id": null,
        "user_id": owner,
        "properties": { "hp": 3 },
    }))
    .expect("agent")
}

fn realm(n: i64, owner: Snowflake, name: &str) -> Realm {
    Realm {
        id: id(n),
        owner_id: owner,
        current_version_id: id(n + 1),
        definition: RealmDefinition {
            name: name.into(),
            description: "description".into(),
            agents: vec![agent("one", owner), agent("two", owner)],
            tags: vec!["red".into()],
            ..Default::default()
        },
        tags: vec!["red".into()],
        origin: Some(RealmOrigin {
            blueprint_id: id(77),
            inputs: [("size".to_string(), json!(3))].into(),
        }),
    }
}

async fn realms_round_trip_and_list(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let other = user(s, 101).await;
    assert!(s.list_realms(owner).await.unwrap().is_empty());
    let world = realm(1000, owner, "world");
    let saved = s.save_realm(&world, VersionedSaveMode::NewVersion).await;
    assert_eq!(saved.unwrap(), world.current_version_id);
    assert_same(&s.get_realm(world.id).await.unwrap().unwrap(), &world);

    let listed = s.list_realms(owner).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "world");
    assert_eq!(listed[0].description, "description");
    assert_eq!(listed[0].tags, ["red"]);
    assert_same(&listed[0].origin, &world.origin);
    assert!(s.list_realms(other).await.unwrap().is_empty());

    assert!(s.delete_realm(world.id).await.unwrap());
    assert!(!s.delete_realm(world.id).await.unwrap());
    assert!(s.get_realm(world.id).await.unwrap().is_none());
    assert!(s.list_realms(owner).await.unwrap().is_empty());
    assert!(s.list_realm_versions(world.id).await.unwrap().is_empty());
}

async fn realm_versions_accumulate_and_restore(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let mut world = realm(1000, owner, "first");
    s.save_realm(&world, VersionedSaveMode::NewVersion)
        .await
        .unwrap();
    assert!(s.get_realm(world.id).await.unwrap().is_some());
    let first = world.current_version_id;

    world.current_version_id = id(1500);
    world.definition.name = "second".into();
    world.tags = vec!["blue".into()];
    s.save_realm(&world, VersionedSaveMode::NewVersion)
        .await
        .unwrap();
    world.definition.name = "second amended".into();
    s.save_realm(&world, VersionedSaveMode::UpdateCurrent)
        .await
        .unwrap();

    let head = s.get_realm(world.id).await.unwrap().unwrap();
    assert_eq!(head.definition.name, "second amended");
    assert_eq!(head.tags, ["blue"]);
    assert_eq!(s.list_realms(owner).await.unwrap()[0].tags, ["blue"]);

    let versions = s.list_realm_versions(world.id).await.unwrap();
    let numbered: Vec<_> = versions.iter().map(|v| (v.version_num, v.id)).collect();
    assert_eq!(numbered, [(2, id(1500)), (1, first)], "newest first");

    let old = s.get_realm_at_version(world.id, first).await.unwrap();
    assert_eq!(old.unwrap().definition.name, "first");
    let amended = s.get_realm_at_version(world.id, id(1500)).await.unwrap();
    assert_eq!(amended.unwrap().definition.name, "second amended");

    let restored = s.restore_realm_version(world.id, first, id(1600)).await;
    assert_eq!(restored.unwrap(), id(1600));
    let head = s.get_realm(world.id).await.unwrap().unwrap();
    assert_eq!(head.definition.name, "first");
    assert_eq!(head.current_version_id, id(1600));
    assert_eq!(s.list_realm_versions(world.id).await.unwrap().len(), 3);

    let missing = s.restore_realm_version(world.id, id(999), id(1700)).await;
    assert!(
        matches!(missing, Err(StorageError::NotFound(_))),
        "{missing:?}"
    );
}

async fn casts_belong_to_conversations(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.create_conversation(&conversation(200, owner))
        .await
        .unwrap();
    assert!(s.get_cast(id(200)).await.unwrap().is_none());

    let mut cast = RealmCast {
        version_id: None,
        agents: vec![agent("one", owner)],
        director: Some(Director::Script {
            source: "next".into(),
        }),
        scenario: None,
        config: RealmConfig::default(),
        modules: vec![id(7_318_349_284_733_321_217)],
    };
    s.put_cast(id(200), &cast).await.unwrap();
    assert_same(&s.get_cast(id(200)).await.unwrap().unwrap(), &cast);
    cast.agents.push(agent("two", owner));
    s.put_cast(id(200), &cast).await.unwrap();
    assert_same(&s.get_cast(id(200)).await.unwrap().unwrap(), &cast);

    assert!(s.delete_conversation(id(200)).await.unwrap());
    assert!(s.get_cast(id(200)).await.unwrap().is_none());
}

async fn restoring_a_realm_restores_its_tags(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let mut world = realm(1000, owner, "world");
    s.save_realm(&world, VersionedSaveMode::NewVersion)
        .await
        .unwrap();
    let first = world.current_version_id;
    world.current_version_id = id(1500);
    world.tags = vec!["blue".into()];
    world.definition.tags = vec!["blue".into()];
    s.save_realm(&world, VersionedSaveMode::NewVersion)
        .await
        .unwrap();

    s.restore_realm_version(world.id, first, id(1600))
        .await
        .unwrap();
    let head = s.get_realm(world.id).await.unwrap().unwrap();
    assert_eq!(head.tags, ["red"]);
}

async fn deleted_realms_are_unlinked_from_conversations(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let world = realm(1000, owner, "world");
    s.save_realm(&world, VersionedSaveMode::NewVersion)
        .await
        .unwrap();
    let mut chat = conversation(200, owner);
    chat.realm_id = Some(world.id);
    s.create_conversation(&chat).await.unwrap();
    let found = s.get_conversation(chat.id).await.unwrap().unwrap();
    assert_eq!(found.realm_id, Some(world.id));

    assert!(s.delete_realm(world.id).await.unwrap());
    let found = s.get_conversation(chat.id).await.unwrap().unwrap();
    assert_eq!(found.realm_id, None);
}
