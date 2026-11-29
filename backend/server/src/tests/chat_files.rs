use lorealm_storage::{
    ConversationStorage, PersonaStorage,
    models::{ChatRole, ConversationMessage, Snowflake},
};
use serde_json::Value;

use crate::{errors::ChatError, services::chat::ChatFormat, tests::Harness};

const ST_CHAT: &str = r#"{"user_name":"Crux","character_name":"Aelithra","create_date":"2025-11-22@00h34m38s","chat_metadata":{"note_prompt":"Keep it short."}}
{"name":"Aelithra","is_user":false,"is_system":false,"send_date":"November 22, 2025 12:34am","mes":"Hello, Crux.","extra":{}}
{"name":"Crux","is_user":true,"is_system":false,"send_date":"November 22, 2025 12:36am","mes":"Hi!","extra":{}}
{"name":"Aelithra","is_user":false,"is_system":false,"send_date":"November 22, 2025 12:38am","mes":"Second take","swipe_id":1,"swipes":["First take","Second take"],"swipe_info":[{"send_date":"November 22, 2025 12:37am","extra":{}},{"send_date":"November 22, 2025 12:38am","extra":{}}],"extra":{}}
{"name":"Crux","is_user":true,"is_system":false,"send_date":"November 22, 2025 12:40am","mes":"Bye","extra":{}}"#;

async fn setup() -> (Harness, Snowflake) {
    let h = Harness::new().await;
    let me = h.persona(h.user, "Crux").await;
    h.store.set_active_persona(h.user, me).await.unwrap();
    let character = h.character(h.user, "Aelithra").await;
    (h, character)
}

fn shape(messages: &[ConversationMessage]) -> Vec<(Option<usize>, ChatRole, String)> {
    let mut sorted: Vec<_> = messages.iter().collect();
    sorted.sort_by_key(|m| m.id);
    let index = |id: Snowflake| sorted.iter().position(|m| m.id == id).unwrap();
    sorted
        .iter()
        .map(|m| (m.parent.map(index), m.role.clone(), m.content.clone()))
        .collect()
}

#[tokio::test]
async fn a_sillytavern_chat_imports_and_plays_on_and_exports_back() {
    let (h, character) = setup().await;

    let (convo, warnings) = h
        .chat
        .import_chat(h.user, character, ChatFormat::Sillytavern, ST_CHAT)
        .await
        .expect("imports");
    assert!(warnings.is_empty());

    let chat = h
        .chat
        .get_full_conversation(convo, h.user, false)
        .await
        .unwrap();

    assert_eq!(chat.metadata.character_id, Some(character));
    assert_eq!(chat.metadata.author_note, "Keep it short.");

    let path: Vec<_> = chat.messages.iter().map(|m| m.content.as_str()).collect();

    assert_eq!(path, ["Hello, Crux.", "Hi!", "Second take", "Bye"]);
    assert_eq!(
        h.chat.next_agent(convo, h.user).await.unwrap().as_deref(),
        Some("char")
    );

    let out = h
        .chat
        .export_chat(convo, h.user, ChatFormat::Sillytavern)
        .await
        .unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);

    let ours: Vec<Value> = out
        .content
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();

    let theirs: Vec<Value> = ST_CHAT
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();

    assert_eq!(ours.len(), theirs.len());

    for key in ["create_date", "user_name", "character_name"] {
        assert_eq!(ours[0][key], theirs[0][key], "{key}");
    }

    for (a, b) in ours.iter().zip(&theirs).skip(1) {
        for key in ["name", "is_user", "mes", "send_date", "swipes", "swipe_id"] {
            assert_eq!(a.get(key), b.get(key), "{key}");
        }
    }
}

#[tokio::test]
async fn lorealm_chat_files_keep_every_branch() {
    let (h, character) = setup().await;
    let (convo, _) = h
        .chat
        .import_chat(h.user, character, ChatFormat::Sillytavern, ST_CHAT)
        .await
        .unwrap();
    h.chat
        .rename_conversation(convo, h.user, Some("  Farewell  ".into()))
        .await
        .unwrap();

    let file = h
        .chat
        .export_chat(convo, h.user, ChatFormat::Lorealm)
        .await
        .unwrap();
    let (copy, _) = h
        .chat
        .import_chat(h.user, character, ChatFormat::Lorealm, &file.content)
        .await
        .expect("imports its own export");

    let original = h.store.get_conversation(convo).await.unwrap().unwrap();

    let imported = h.store.get_conversation(copy).await.unwrap().unwrap();
    assert_eq!(imported.title.as_deref(), Some("Farewell"));
    assert_eq!(imported.author_note, original.author_note);
    assert_eq!(imported.created_at, original.created_at);

    let before = h.store.list_messages(convo).await.unwrap();

    let after = h.store.list_messages(copy).await.unwrap();

    assert_eq!(shape(&after), shape(&before));
    let leaf = |messages: &[ConversationMessage], id| {
        messages
            .iter()
            .find(|m| Some(m.id) == id)
            .unwrap()
            .content
            .clone()
    };

    assert_eq!(
        leaf(&after, imported.active_leaf_id),
        leaf(&before, original.active_leaf_id)
    );
}

#[tokio::test]
async fn chats_stay_with_their_owner() {
    let (h, character) = setup().await;
    let (convo, _) = h
        .chat
        .import_chat(h.user, character, ChatFormat::Sillytavern, ST_CHAT)
        .await
        .unwrap();

    assert!(
        h.chat
            .import_chat(h.stranger, character, ChatFormat::Sillytavern, ST_CHAT)
            .await
            .is_err(),
        "someone else's character can't take an import"
    );
    assert!(matches!(
        h.chat
            .export_chat(convo, h.stranger, ChatFormat::Lorealm)
            .await,
        Err(ChatError::NotOwned(..))
    ));
    assert!(matches!(
        h.chat.rename_conversation(convo, h.stranger, None).await,
        Err(ChatError::NotOwned(..))
    ));
}

#[tokio::test]
async fn unreadable_files_create_nothing() {
    let (h, character) = setup().await;
    let before = h.store.list_conversations(h.user).await.unwrap().len();

    let result = h
        .chat
        .import_chat(
            h.user,
            character,
            ChatFormat::Sillytavern,
            "{\"user_name\":\"x\"}",
        )
        .await;
    assert!(matches!(result, Err(ChatError::BadChatFile(_))));
    assert_eq!(
        h.store.list_conversations(h.user).await.unwrap().len(),
        before
    );
}
