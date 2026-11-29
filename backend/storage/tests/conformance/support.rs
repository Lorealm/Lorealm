//! Fixtures and comparisons shared by the cases.

use std::fmt::Debug;

use chrono::{DateTime, Utc};
use lorealm_storage::Storage;
use lorealm_storage::models::*;
use serde::Serialize;
use serde_json::{Value, json};

pub fn id(n: i64) -> Snowflake {
    Snowflake(n)
}

/// A fixed whole-second instant, so no backend's precision can alter it.
pub fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_700_000_000 + seconds, 0).expect("timestamp")
}

/// `value` as JSON without the timestamps a backend may stamp itself.
fn comparable<T: Serialize>(value: &T) -> Value {
    fn strip(value: &mut Value) {
        match value {
            Value::Object(map) => {
                map.remove("created_at");
                map.remove("updated_at");
                map.values_mut().for_each(strip);
            }
            Value::Array(items) => items.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut value = serde_json::to_value(value).expect("serializable");
    strip(&mut value);
    value
}

#[track_caller]
pub fn assert_same<T: Serialize>(actual: &T, expected: &T) {
    assert_eq!(comparable(actual), comparable(expected));
}

/// For listings whose order is unspecified.
pub fn sorted<T: Ord + Debug>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut items: Vec<T> = items.into_iter().collect();
    items.sort();
    items
}

pub async fn user(s: &dyn Storage, n: i64) -> Snowflake {
    s.create_user(&CreateUser {
        id: id(n),
        username: format!("user{n}"),
        email: Some(format!("user{n}@example.com")),
        password_hash: "hash".into(),
    })
    .await
    .expect("create user");
    id(n)
}

pub fn conversation(n: i64, owner: Snowflake) -> Conversation {
    Conversation {
        id: id(n),
        user_id: owner,
        character_id: None,
        char_version_id: None,
        realm_id: None,
        active_leaf_id: None,
        title: Some(format!("chat {n}")),
        author_note: String::new(),
        created_at: at(n),
        updated_at: at(n),
    }
}

pub fn message(
    n: i64,
    conversation: Snowflake,
    parent: Option<Snowflake>,
    order: i32,
) -> ConversationMessage {
    ConversationMessage {
        id: id(n),
        conversation_id: conversation,
        parent,
        role: ChatRole::User,
        content: format!("message {n}"),
        order,
        metadata: json!({ "n": n }),
        created_at: at(n),
        updated_at: at(n),
    }
}

pub fn character(n: i64, owner: Snowflake, name: &str) -> Character {
    Character {
        id: id(n),
        user_id: owner,
        current_version_id: id(n + 1),
        metadata: CharacterMetadata {
            display_name: Some(format!("{name} (display)")),
            alt_names: vec!["alias".into()],
            tags: vec!["blue".into(), "red".into()],
            creator: "tester".into(),
            creator_notes: "notes".into(),
            card_version: "1.2.0".into(),
            avatar_uri: Some("sha256:avatar".into()),
            created_at: at(0),
            updated_at: at(0),
        },
        definition: CharacterDefinition {
            name: name.into(),
            description: "description".into(),
            personality: "personality".into(),
            scenario: "scenario".into(),
            system_prompt: "system".into(),
            post_history_instructions: "post".into(),
            example_messages: vec![ExampleDialogue {
                id: id(n + 2),
                order: 0,
                content: "example".into(),
            }],
            greetings: vec![
                Greeting {
                    id: id(n + 3),
                    order: 0,
                    text: "first".into(),
                },
                Greeting {
                    id: id(n + 4),
                    order: 1,
                    text: "second".into(),
                },
            ],
            template_injection: "{{template}}".into(),
        },
        lorebook_ids: vec![],
        tool_ids: vec![],
        widget_ids: vec![],
        extensions: json!({ "x": [1, null, "two"] }),
    }
}

pub fn lorebook(n: i64, owner: Snowflake, name: &str) -> Lorebook {
    Lorebook {
        id: id(n),
        owner_id: owner,
        current_version_id: id(n + 1),
        name: name.into(),
        description: "description".into(),
        config_yaml: "version: \"2\"\n".into(),
        schema_version: 1,
        created_at: at(0),
        updated_at: at(0),
        entries: vec![LorebookEntry {
            id: id(n + 2),
            lorebook_id: id(n),
            entry_id: "entry".into(),
            source: "source".into(),
        }],
    }
}

pub fn tool(n: i64, owner: Snowflake, name: &str) -> UserTool {
    UserTool {
        user_id: owner,
        name: name.into(),
        id: id(n),
        display_name: Some("Display".into()),
        description: "description".into(),
        params: vec![Param {
            name: "sides".into(),
            ty: ParamType::Array(Box::new(ParamType::Number)),
            description: None,
            required: true,
            resource: Some(ResourceKind::Character),
        }],
        body: "body".into(),
        surface: ToolSurface::Both,
        enabled: true,
        created_at: at(n),
        updated_at: at(n),
    }
}
