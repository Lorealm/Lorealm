use std::collections::HashMap;

use chrono::{DateTime, Utc};
use lorealm_storage::models::{ChatRole, Conversation, ConversationMessage, Snowflake};
use serde::{Deserialize, Serialize};

use crate::services::{cards::export::ExportWarning, transfer::TRANSFER_VERSION};

/// The formats a chat can be imported from and exported to.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatFormat {
    Lorealm,
    Sillytavern,
}

#[derive(Debug, Default)]
pub struct ImportedChat {
    pub title: Option<String>,
    pub author_note: String,
    pub created_at: Option<DateTime<Utc>>,
    pub messages: Vec<ImportedMessage>,
    pub active_leaf: Option<usize>,
    pub warnings: Vec<ExportWarning>,
}

#[derive(Debug)]
pub struct ImportedMessage {
    pub parent: Option<usize>,
    pub role: ChatRole,
    pub content: String,
    pub metadata: serde_json::Value,
    pub created_at: Option<DateTime<Utc>>,
}

#[derive(Serialize)]
pub struct ExportedChat {
    pub content: String,
    pub warnings: Vec<ExportWarning>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ChatFileKind {
    Conversation,
}

#[derive(Serialize, Deserialize)]
struct ChatFile {
    lorealm: u32,
    kind: ChatFileKind,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    author_note: String,
    #[serde(default)]
    character_name: Option<String>,
    #[serde(default)]
    created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    active_leaf: Option<Snowflake>,
    messages: Vec<ChatFileMessage>,
}

#[derive(Serialize, Deserialize)]
struct ChatFileMessage {
    id: Snowflake,
    #[serde(default)]
    parent: Option<Snowflake>,
    role: ChatRole,
    content: String,
    #[serde(default)]
    metadata: serde_json::Value,
    #[serde(default)]
    created_at: Option<DateTime<Utc>>,
}

pub fn tree_order(messages: &[ConversationMessage]) -> Vec<&ConversationMessage> {
    let mut children: HashMap<Option<Snowflake>, Vec<&ConversationMessage>> = HashMap::new();
    for m in messages {
        children.entry(m.parent).or_default().push(m);
    }

    for list in children.values_mut() {
        list.sort_by_key(|m| m.order);
    }

    let mut out = Vec::with_capacity(messages.len());
    let mut stack: Vec<&ConversationMessage> = children
        .get(&None)
        .map(|roots| roots.iter().rev().copied().collect())
        .unwrap_or_default();

    while let Some(m) = stack.pop() {
        out.push(m);
        if let Some(kids) = children.get(&Some(m.id)) {
            stack.extend(kids.iter().rev());
        }
    }
    
    out
}

pub fn to_lorealm(
    convo: &Conversation,
    character_name: Option<String>,
    messages: &[ConversationMessage],
) -> String {
    let file = ChatFile {
        lorealm: TRANSFER_VERSION,
        kind: ChatFileKind::Conversation,
        title: convo.title.clone(),
        author_note: convo.author_note.clone(),
        character_name,
        created_at: Some(convo.created_at),
        active_leaf: convo.active_leaf_id,
        messages: tree_order(messages)
            .into_iter()
            .map(|m| ChatFileMessage {
                id: m.id,
                parent: m.parent,
                role: m.role.clone(),
                content: m.content.clone(),
                metadata: m.metadata.clone(),
                created_at: Some(m.created_at),
            })
            .collect(),
    };
    serde_json::to_string_pretty(&file).expect("chat files serialize")
}

pub fn from_lorealm(text: &str) -> Result<ImportedChat, String> {
    let file: ChatFile =
        serde_json::from_str(text).map_err(|e| format!("it isn't a Lorealm chat file ({e})"))?;

    if file.lorealm > TRANSFER_VERSION {
        return Err("it was made by a newer version of Lorealm".into());
    }

    let mut index = HashMap::new();
    let mut messages = Vec::with_capacity(file.messages.len());

    for m in file.messages {
        let parent = match m.parent {
            None => None,
            Some(p) => Some(
                *index
                    .get(&p)
                    .ok_or_else(|| format!("message {} comes before its parent", m.id.0))?,
            ),
        };
        index.insert(m.id, messages.len());
        messages.push(ImportedMessage {
            parent,
            role: m.role,
            content: m.content,
            metadata: m.metadata,
            created_at: m.created_at,
        });
    }

    Ok(ImportedChat {
        title: file.title,
        author_note: file.author_note,
        created_at: file.created_at,
        active_leaf: file.active_leaf.and_then(|id| index.get(&id).copied()),
        messages,
        warnings: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn message(id: i64, parent: Option<i64>, order: i32) -> ConversationMessage {
        ConversationMessage {
            id: Snowflake(id),
            conversation_id: Snowflake(1),
            parent: parent.map(Snowflake),
            role: ChatRole::User,
            content: format!("m{id}"),
            order,
            metadata: json!({ "n": id }),
            created_at: DateTime::from_timestamp(1_700_000_000 + id, 0).unwrap(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn tree_order_puts_parents_first_and_siblings_in_order() {
        let messages = [
            message(40, Some(20), 0),
            message(30, Some(10), 1),
            message(10, None, 0),
            message(20, Some(10), 0),
        ];
        let ids: Vec<i64> = tree_order(&messages).iter().map(|m| m.id.0).collect();
        assert_eq!(ids, [10, 20, 40, 30]);
    }

    #[test]
    fn lorealm_files_round_trip_the_tree() {
        let messages = [
            message(10, None, 0),
            message(20, Some(10), 0),
            message(30, Some(10), 1),
        ];
        let convo = Conversation {
            id: Snowflake(1),
            user_id: Snowflake(2),
            character_id: Some(Snowflake(3)),
            char_version_id: Some(Snowflake(4)),
            realm_id: None,
            active_leaf_id: Some(Snowflake(30)),
            title: Some("t".into()),
            author_note: "note".into(),
            created_at: DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
            updated_at: Utc::now(),
        };

        let chat = from_lorealm(&to_lorealm(&convo, Some("Aelithra".into()), &messages)).unwrap();

        assert_eq!(chat.title.as_deref(), Some("t"));
        assert_eq!(chat.author_note, "note");
        assert_eq!(chat.created_at, Some(convo.created_at));
        assert_eq!(chat.active_leaf, Some(2));
        let shape: Vec<_> = chat
            .messages
            .iter()
            .map(|m| (m.parent, m.content.as_str(), m.metadata["n"].as_i64()))
            .collect();
        assert_eq!(
            shape,
            [
                (None, "m10", Some(10)),
                (Some(0), "m20", Some(20)),
                (Some(0), "m30", Some(30))
            ]
        );
        assert_eq!(chat.messages[1].created_at, Some(messages[1].created_at));
    }

    #[test]
    fn lorealm_files_reject_children_before_parents() {
        let text = json!({
            "lorealm": 1, "kind": "conversation",
            "messages": [
                { "id": "2", "parent": "1", "role": "user", "content": "" },
                { "id": "1", "role": "user", "content": "" }
            ]
        })
        .to_string();
        assert!(from_lorealm(&text).is_err());
    }
}
