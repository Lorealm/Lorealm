//! Conversations, the message tree, and per-message records.

use std::collections::HashMap;

use lorealm_storage::models::*;
use lorealm_storage::{Storage, StorageError};
use serde_json::json;

use crate::support::*;

conformance!(
    setting_the_active_leaf_is_visible,
    deleted_conversations_lose_their_messages,
    deleting_the_active_leaf_clears_it,
    deleted_descendants_are_not_returned,
    deleted_messages_lose_their_state,
    conversations_round_trip_update_and_delete,
    creation_keeps_author_note_and_timestamps,
    titles_change_without_moving_the_leaf,
    conversations_are_listed_most_recent_first,
    message_tree_paths_and_children,
    messages_are_edited_in_place,
    deleting_a_message_removes_its_subtree,
    revisions_only_move_when_bumped,
    message_contexts_are_replaced,
    message_states_are_fetched_in_batches,
);

async fn chat(s: &dyn Storage) -> Snowflake {
    let owner = user(s, 100).await;
    s.create_conversation(&conversation(200, owner))
        .await
        .unwrap();
    id(200)
}

/// 1 → (2, 3); 2 → 4. The siblings are added out of order.
async fn tree(s: &dyn Storage) -> Snowflake {
    let c = chat(s).await;
    for m in [
        message(1, c, None, 0),
        message(3, c, Some(id(1)), 1),
        message(2, c, Some(id(1)), 0),
        message(4, c, Some(id(2)), 0),
    ] {
        s.add_message(&m).await.unwrap();
    }
    c
}

fn ids(messages: &[ConversationMessage]) -> Vec<i64> {
    messages.iter().map(|m| m.id.0).collect()
}

async fn conversations_round_trip_update_and_delete(s: &dyn Storage) {
    let c = chat(s).await;
    let found = s.get_conversation(c).await.unwrap().unwrap();
    assert_same(&found, &conversation(200, id(100)));

    s.add_message(&message(1, c, None, 0)).await.unwrap();
    s.update_conversation(c, Some("renamed"), Some(id(1)))
        .await
        .unwrap();
    s.set_author_note(c, "note").await.unwrap();

    let found = s.get_conversation(c).await.unwrap().unwrap();
    assert_eq!(found.title.as_deref(), Some("renamed"));
    assert_eq!(found.active_leaf_id, Some(id(1)));
    assert_eq!(found.author_note, "note");

    // Both fields are replaced, so `None` clears them.
    s.update_conversation(c, None, None).await.unwrap();
    let found = s.get_conversation(c).await.unwrap().unwrap();

    assert_eq!(found.title, None);
    assert_eq!(found.active_leaf_id, None);

    s.set_active_leaf(c, Some(id(1))).await.unwrap();
    s.set_active_leaf(c, None).await.unwrap();
    let found = s.get_conversation(c).await.unwrap().unwrap();
    assert_eq!(found.active_leaf_id, None);

    let missing = s.update_conversation(id(999), Some("x"), None).await;
    assert!(
        matches!(missing, Err(StorageError::NotFound(_))),
        "{missing:?}"
    );

    assert!(s.delete_conversation(c).await.unwrap());
    assert!(!s.delete_conversation(c).await.unwrap());
    assert!(s.get_conversation(c).await.unwrap().is_none());
    assert!(s.get_message(id(1)).await.unwrap().is_none());
}

async fn creation_keeps_author_note_and_timestamps(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let c = s
        .create_conversation(&Conversation {
            author_note: "keep me".into(),
            ..conversation(200, owner)
        })
        .await
        .unwrap();
    s.add_message(&message(1, c, None, 0)).await.unwrap();
    s.append_and_advance(&message(2, c, Some(id(1)), 0))
        .await
        .unwrap();

    let found = s.get_conversation(c).await.unwrap().unwrap();
    assert_eq!(found.author_note, "keep me");
    assert_eq!(found.created_at, at(200));
    let messages = s.list_messages(c).await.unwrap();
    for m in &messages {
        assert_eq!(m.created_at, at(m.id.0), "message {}", m.id.0);
        assert_eq!(m.updated_at, at(m.id.0), "message {}", m.id.0);
    }
    assert_eq!(messages.len(), 2);
}

async fn titles_change_without_moving_the_leaf(s: &dyn Storage) {
    let c = chat(s).await;
    s.append_and_advance(&message(1, c, None, 0)).await.unwrap();

    s.set_title(c, Some("renamed")).await.unwrap();
    let found = s.get_conversation(c).await.unwrap().unwrap();
    assert_eq!(found.title.as_deref(), Some("renamed"));
    assert_eq!(found.active_leaf_id, Some(id(1)));

    s.set_title(c, None).await.unwrap();
    let found = s.get_conversation(c).await.unwrap().unwrap();
    assert_eq!(found.title, None);
    assert_eq!(found.active_leaf_id, Some(id(1)));
}

async fn conversations_are_listed_most_recent_first(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let other = user(s, 101).await;
    for n in [200, 201] {
        s.create_conversation(&conversation(n, owner))
            .await
            .unwrap();
        // Recency is stamped by the backend, at millisecond precision or better.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    s.create_conversation(&conversation(300, other))
        .await
        .unwrap();

    let listed = s.list_conversations(owner).await.unwrap();

    assert_eq!(
        listed.iter().map(|c| c.id.0).collect::<Vec<_>>(),
        [201, 200]
    );
    assert_eq!(listed[0].length, 0);

    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    s.append_and_advance(&message(1, id(200), None, 0))
        .await
        .unwrap();
    s.append_and_advance(&message(2, id(200), Some(id(1)), 0))
        .await
        .unwrap();
    let listed = s.list_conversations(owner).await.unwrap();
    assert_eq!(
        listed.iter().map(|c| c.id.0).collect::<Vec<_>>(),
        [200, 201]
    );
    assert_eq!(listed[0].length, 2);
}

async fn message_tree_paths_and_children(s: &dyn Storage) {
    let c = tree(s).await;
    let found = s.get_message(id(3)).await.unwrap().unwrap();
    assert_same(&found, &message(3, c, Some(id(1)), 1));

    let all = s.list_messages(c).await.unwrap();
    assert_eq!(sorted(ids(&all)), [1, 2, 3, 4]);
    assert_eq!(ids(&s.get_children(c, None).await.unwrap()), [1]);
    assert_eq!(ids(&s.get_children(c, Some(id(1))).await.unwrap()), [2, 3]);
    assert_eq!(ids(&s.get_path_to(c, id(4)).await.unwrap()), [1, 2, 4]);

    assert!(s.get_active_path(c).await.unwrap().is_empty());
    s.set_active_leaf(c, Some(id(4))).await.unwrap();
    assert_eq!(ids(&s.get_active_path(c).await.unwrap()), [1, 2, 4]);

    s.append_and_advance(&message(5, c, Some(id(3)), 0))
        .await
        .unwrap();
    assert_eq!(ids(&s.get_active_path(c).await.unwrap()), [1, 3, 5]);
    assert_eq!(s.list_messages(c).await.unwrap().len(), 5);
}

async fn messages_are_edited_in_place(s: &dyn Storage) {
    let c = tree(s).await;
    assert_eq!(s.list_messages(c).await.unwrap().len(), 4);
    assert!(s.get_message(id(2)).await.unwrap().is_some());

    let edit = MessageEdit {
        content: Some("edited".into()),
        metadata: None,
    };
    s.update_message(id(2), &edit).await.unwrap();

    let found = s.get_message(id(2)).await.unwrap().unwrap();
    assert_eq!(found.content, "edited");
    assert_eq!(found.metadata, json!({ "n": 2 }));

    let listed = s.list_messages(c).await.unwrap();
    let listed = listed.iter().find(|m| m.id == id(2)).unwrap();
    assert_eq!(listed.content, "edited");

    let edit = MessageEdit {
        content: None,
        metadata: Some(json!({ "big": 9_007_199_254_740_993_i64 })),
    };

    s.update_message(id(2), &edit).await.unwrap();
    let found = s.get_message(id(2)).await.unwrap().unwrap();

    assert_eq!(found.content, "edited");
    assert_eq!(found.metadata, json!({ "big": 9_007_199_254_740_993_i64 }));

    let missing = s.update_message(id(999), &edit).await;
    assert!(
        matches!(missing, Err(StorageError::NotFound(_))),
        "{missing:?}"
    );
}

async fn deleting_a_message_removes_its_subtree(s: &dyn Storage) {
    let c = tree(s).await;
    s.set_active_leaf(c, Some(id(4))).await.unwrap();
    assert_eq!(s.list_messages(c).await.unwrap().len(), 4);
    assert!(s.get_message(id(4)).await.unwrap().is_some());
    assert!(s.get_conversation(c).await.unwrap().is_some());

    assert!(s.delete_message(id(2)).await.unwrap());
    assert!(!s.delete_message(id(2)).await.unwrap());
    assert_eq!(sorted(ids(&s.list_messages(c).await.unwrap())), [1, 3]);
}

async fn revisions_only_move_when_bumped(s: &dyn Storage) {
    let c = chat(s).await;
    let start = s.conversation_revision(c).await.unwrap().expect("revision");
    let bumped = s.bump_conversation_revision(c).await.unwrap();

    assert_eq!(bumped, Some(start + 1));
    assert_eq!(s.conversation_revision(c).await.unwrap(), Some(start + 1));
    assert_eq!(s.conversation_revision(id(999)).await.unwrap(), None);
    assert_eq!(s.bump_conversation_revision(id(999)).await.unwrap(), None);
}

async fn message_contexts_are_replaced(s: &dyn Storage) {
    tree(s).await;
    assert_eq!(s.get_message_context(id(4)).await.unwrap(), None);

    for content in ["first", "second"] {
        let context = json!([{ "role": "system", "content": content }]);
        s.put_message_context(id(4), &context).await.unwrap();
        assert_eq!(s.get_message_context(id(4)).await.unwrap(), Some(context));
    }

    assert!(s.delete_message(id(2)).await.unwrap());
    assert_eq!(s.get_message_context(id(4)).await.unwrap(), None);
}

fn state(message_id: Snowflake, gold: i64) -> MessageState {
    let activation = ActivationState {
        last_activated: HashMap::from([("entry".into(), 2)]),
        sticky_remaining: HashMap::new(),
        current_turn: 3,
    };
    MessageState {
        message_id,
        activation: HashMap::from([(id(7_318_349_284_733_321_217), activation)]),
        persistent: StateDelta {
            writes: HashMap::from([(
                "nation".into(),
                HashMap::from([("gold".into(), json!(gold))]),
            )]),
            deletes: HashMap::from([("nation".into(), vec!["debt".into()])]),
        },
    }
}

async fn message_states_are_fetched_in_batches(s: &dyn Storage) {
    tree(s).await;
    assert!(s.get_message_state(id(1)).await.unwrap().is_none());
    s.put_message_state(&state(id(1), 1)).await.unwrap();
    s.put_message_state(&state(id(2), 2)).await.unwrap();

    assert_same(
        &s.get_message_state(id(1)).await.unwrap().unwrap(),
        &state(id(1), 1),
    );
    s.put_message_state(&state(id(1), 10)).await.unwrap();

    assert_same(
        &s.get_message_state(id(1)).await.unwrap().unwrap(),
        &state(id(1), 10),
    );

    let got = s.get_message_states(&[id(1), id(2), id(3)]).await.unwrap();
    assert_eq!(sorted(got.keys().copied()), [id(1), id(2)]);
    assert_same(&got[&id(1)], &state(id(1), 10));
    assert!(s.get_message_states(&[]).await.unwrap().is_empty());
}

async fn deleted_descendants_are_not_returned(s: &dyn Storage) {
    tree(s).await;
    assert!(s.get_message(id(4)).await.unwrap().is_some());
    assert!(s.delete_message(id(2)).await.unwrap());
    assert!(s.get_message(id(4)).await.unwrap().is_none());
}

async fn deleted_messages_lose_their_state(s: &dyn Storage) {
    tree(s).await;
    s.put_message_state(&state(id(2), 2)).await.unwrap();
    assert!(s.get_message_state(id(2)).await.unwrap().is_some());
    assert!(s.delete_message(id(1)).await.unwrap());
    assert!(s.get_message_state(id(2)).await.unwrap().is_none());
}

async fn deleting_the_active_leaf_clears_it(s: &dyn Storage) {
    let c = tree(s).await;
    s.set_active_leaf(c, Some(id(4))).await.unwrap();
    assert!(s.get_conversation(c).await.unwrap().is_some());
    assert!(s.delete_message(id(2)).await.unwrap());
    let leaf = s.get_conversation(c).await.unwrap().unwrap().active_leaf_id;
    assert_eq!(leaf, None);
}

async fn setting_the_active_leaf_is_visible(s: &dyn Storage) {
    let c = tree(s).await;
    assert!(s.get_conversation(c).await.unwrap().is_some());
    s.set_active_leaf(c, Some(id(4))).await.unwrap();
    let leaf = s.get_conversation(c).await.unwrap().unwrap().active_leaf_id;
    assert_eq!(leaf, Some(id(4)));
}

async fn deleted_conversations_lose_their_messages(s: &dyn Storage) {
    let c = tree(s).await;
    assert!(s.get_message(id(1)).await.unwrap().is_some());
    assert!(s.delete_conversation(c).await.unwrap());
    assert!(s.get_message(id(1)).await.unwrap().is_none());
}
