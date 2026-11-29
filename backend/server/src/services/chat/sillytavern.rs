//! SillyTavern's `.jsonl` chat files.

use std::collections::HashMap;

use chrono::{DateTime, NaiveDateTime, Utc};
use lorealm_storage::models::{ChatRole, Conversation, ConversationMessage, Snowflake};
use serde::Deserialize;
use serde_json::{Value, json};

use super::transfer::{ExportedChat, ImportedChat, ImportedMessage};
use crate::services::cards::export::ExportWarning;

/// `create_date`, e.g. `2025-11-22@00h34m38s`.
const CREATE_DATE: &str = "%Y-%m-%d@%Hh%Mm%Ss";
/// `send_date`, e.g. `November 22, 2025 12:36am`.
const SEND_DATE: &str = "%B %d, %Y %I:%M%p";
const SEND_DATE_OUT: &str = "%B %-d, %Y %-I:%M%P";

/// Unsupported metadata keys in SillyTavern
const UNPORTABLE: &[&str] = &[
    "widgets",
    "tool_calls",
    "tool_results",
    "images",
    "actions",
    "events",
];

#[derive(Deserialize, Default)]
struct Header {
    create_date: Option<String>,
    chat_metadata: Option<HeaderMetadata>,
}

#[derive(Deserialize, Default)]
struct HeaderMetadata {
    note_prompt: Option<String>,
}

#[derive(Deserialize)]
struct Line {
    name: Option<String>,
    #[serde(default)]
    is_user: bool,
    #[serde(default)]
    is_system: bool,
    send_date: Option<Value>,
    mes: Option<String>,
    swipes: Option<Vec<String>>,
    swipe_id: Option<usize>,
    swipe_info: Option<Vec<SwipeInfo>>,
    extra: Option<Value>,
}

#[derive(Deserialize)]
struct SwipeInfo {
    send_date: Option<Value>,
    extra: Option<Value>,
}

type Take<'a> = (String, Option<&'a str>, Option<DateTime<Utc>>);

fn reasoning(extra: Option<&Value>) -> Option<&str> {
    extra?.get("reasoning")?.as_str().filter(|r| !r.is_empty())
}

fn has_attachment(extra: Option<&Value>) -> bool {
    let Some(extra) = extra else { return false };
    ["image", "file", "media"]
        .iter()
        .any(|k| match extra.get(k) {
            None | Some(Value::Null) => false,
            Some(Value::Array(a)) => !a.is_empty(),
            Some(Value::String(s)) => !s.is_empty(),
            Some(_) => true,
        })
}

fn parse_send_date(value: Option<&Value>) -> Option<DateTime<Utc>> {
    match value? {
        Value::Number(n) => DateTime::from_timestamp_millis(n.as_i64()?),
        Value::String(s) => DateTime::parse_from_rfc3339(s)
            .map(|d| d.to_utc())
            .ok()
            .or_else(|| {
                NaiveDateTime::parse_from_str(s.trim(), SEND_DATE)
                    .ok()
                    .map(|d| d.and_utc())
            }),
        _ => None,
    }
}

fn parse_create_date(value: &str) -> Option<DateTime<Utc>> {
    let value = value.split_once("s").map_or(value, |(head, _)| head);
    NaiveDateTime::parse_from_str(&format!("{value}s"), CREATE_DATE)
        .ok()
        .map(|d| d.and_utc())
}

fn warning(code: &'static str, message: String) -> ExportWarning {
    ExportWarning { code, message }
}

pub fn parse(text: &str) -> Result<ImportedChat, String> {
    let mut chat = ImportedChat::default();
    let mut tail: Option<usize> = None;
    let mut attachments = 0;

    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }

        let value: Value =
            serde_json::from_str(line).map_err(|_| format!("line {} isn't valid JSON", n + 1))?;

        if value.get("mes").is_none() {
            if n == 0 {
                let header: Header = serde_json::from_value(value)
                    .map_err(|e| format!("its header can't be read ({e})"))?;
                chat.created_at = header.create_date.as_deref().and_then(parse_create_date);
                chat.author_note = header
                    .chat_metadata
                    .and_then(|m| m.note_prompt)
                    .unwrap_or_default();
            }
            continue;
        }

        let line: Line = serde_json::from_value(value)
            .map_err(|e| format!("line {} can't be read ({e})", n + 1))?;

        let name = line.name.unwrap_or_default();
        let (role, metadata) = if line.is_system {
            (ChatRole::System, json!({}))
        } else if line.is_user {
            (
                ChatRole::User,
                json!({ "handle": "user", "agent_name": name }),
            )
        } else {
            (
                ChatRole::Assistant,
                json!({ "handle": "char", "agent_name": name }),
            )
        };

        let sent = parse_send_date(line.send_date.as_ref());
        if has_attachment(line.extra.as_ref()) {
            attachments += 1;
        }

        let swipes = line.swipes.unwrap_or_default();
        let info = line.swipe_info.unwrap_or_default();
        let chosen = line
            .swipe_id
            .unwrap_or(0)
            .min(swipes.len().saturating_sub(1));

        let takes: Vec<Take> = if swipes.len() > 1 {
            swipes
                .into_iter()
                .enumerate()
                .map(|(i, text)| {
                    let info = info.get(i);
                    let extra = info.and_then(|s| s.extra.as_ref());
                    let date = info.and_then(|s| parse_send_date(s.send_date.as_ref()));
                    if i == chosen {
                        // `mes` is what SillyTavern showed, should the two disagree.
                        let text = line.mes.clone().unwrap_or(text);
                        let thought = reasoning(line.extra.as_ref()).or(reasoning(extra));
                        (text, thought, sent.or(date))
                    } else {
                        (text, reasoning(extra), date.or(sent))
                    }
                })
                .collect()
        } else {
            let thought = reasoning(line.extra.as_ref());
            vec![(line.mes.clone().unwrap_or_default(), thought, sent)]
        };

        let first = chat.messages.len();
        for (content, thought, created_at) in takes {
            let mut metadata = metadata.clone();
            if let Some(thought) = thought {
                metadata["reasoning"] = json!(thought);
            }
            chat.messages.push(ImportedMessage {
                parent: tail,
                role: role.clone(),
                content,
                metadata,
                created_at,
            });
        }

        tail = Some(
            first
                + if chat.messages.len() - first > 1 {
                    chosen
                } else {
                    0
                },
        );
    }

    if chat.messages.is_empty() {
        return Err("it has no messages".into());
    }

    if attachments > 0 {
        chat.warnings.push(warning(
            "attachments",
            format!(
                "{attachments} message(s) had images or files attached, which weren't imported."
            ),
        ));
    }

    chat.active_leaf = tail;
    Ok(chat)
}

/// Write the active path as a SillyTavern chat.
pub fn render(
    convo: &Conversation,
    user_name: &str,
    char_name: &str,
    messages: &[ConversationMessage],
) -> ExportedChat {
    let expand = |text: &str| {
        text.replace("{{user:name}}", user_name)
            .replace("{{char:name}}", char_name)
    };
    let send_date = |m: &ConversationMessage| m.created_at.format(SEND_DATE_OUT).to_string();

    let by_id: HashMap<Snowflake, &ConversationMessage> =
        messages.iter().map(|m| (m.id, m)).collect();

    let mut children: HashMap<Option<Snowflake>, Vec<&ConversationMessage>> = HashMap::new();
    for m in messages {
        children.entry(m.parent).or_default().push(m);
    }
   
    for list in children.values_mut() {
        list.sort_by_key(|m| m.order);
    }

    let mut path = Vec::new();
    let mut cur = convo.active_leaf_id.and_then(|id| by_id.get(&id).copied());

    while let Some(m) = cur {
        path.push(m);
        cur = m.parent.and_then(|p| by_id.get(&p).copied());
    }

    path.reverse();

    let mut lines = vec![json!({
        "user_name": user_name,
        "character_name": char_name,
        "create_date": convo.created_at.format(CREATE_DATE).to_string(),
        "chat_metadata": { "note_prompt": convo.author_note },
    })];

    let mut written = 0;
    let mut unportable = false;

    for m in &path {
        let extra = match m.metadata.get("reasoning").and_then(Value::as_str) {
            Some(r) => json!({ "reasoning": r }),
            None => json!({}),
        };

        let mut line = json!({
            "name": match m.role {
                ChatRole::User => user_name,
                ChatRole::Assistant => char_name,
                ChatRole::System => "System",
            },
            "is_user": m.role == ChatRole::User,
            "is_system": m.role == ChatRole::System,
            "send_date": send_date(m),
            "mes": expand(&m.content),
            "extra": extra,
        });

        written += 1;
        unportable |= UNPORTABLE.iter().any(|k| m.metadata.get(k).is_some());

        let swipes: Vec<&ConversationMessage> = children
            .get(&m.parent)
            .into_iter()
            .flatten()
            .copied()
            .filter(|s| s.role == ChatRole::Assistant)
            .collect();

        if m.role == ChatRole::Assistant && swipes.len() > 1 {
            line["swipe_id"] = json!(swipes.iter().position(|s| s.id == m.id));
            line["swipes"] = json!(
                swipes
                    .iter()
                    .map(|s| expand(&s.content))
                    .collect::<Vec<_>>()
            );
            line["swipe_info"] = json!(
                swipes
                    .iter()
                    .map(|s| {
                        let extra = match s.metadata.get("reasoning").and_then(Value::as_str) {
                            Some(r) => json!({ "reasoning": r }),
                            None => json!({}),
                        };
                        json!({ "send_date": send_date(s), "extra": extra })
                    })
                    .collect::<Vec<_>>()
            );

            written += swipes.len() - 1;
        }
        lines.push(line);
    }

    let mut warnings = Vec::new();
    let dropped = messages.len() - written;

    if dropped > 0 {
        warnings.push(warning(
            "branches",
            format!(
                "{dropped} message(s) on other branches won't be included. SillyTavern only keeps \
                 the current path and the swipes of its replies."
            ),
        ));
    }

    if unportable {
        warnings.push(warning(
            "metadata",
            "Widgets, tool calls and images won't be included.".into(),
        ));
    }

    let content = lines
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    ExportedChat { content, warnings }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"{"user_name":"Crux","character_name":"Aelithra","create_date":"2025-11-22@00h34m38s","chat_metadata":{"integrity":"x","chat_id_hash":1,"note_prompt":"Keep it short.","note_interval":1,"note_position":1,"note_depth":4,"note_role":0,"timedWorldInfo":{"sticky":{},"cooldown":{}},"tainted":false,"lastInContextMessageId":0}}
{"name":"Aelithra","is_user":false,"is_system":false,"send_date":"November 22, 2025 12:34am","mes":"Hello, Crux.","extra":{}}
{"name":"Crux","is_user":true,"is_system":false,"send_date":"November 22, 2025 12:36am","mes":"Hi!","extra":{"image":"/user/images/a.png"}}
{"name":"Aelithra","is_user":false,"is_system":false,"send_date":"November 22, 2025 1:05pm","mes":"Second take","swipe_id":1,"swipes":["First take","Second take","Third take"],"swipe_info":[{"send_date":"November 22, 2025 12:37am","extra":{"reasoning":"hmm"}},{"send_date":"November 22, 2025 1:05pm","extra":{}},{"send_date":"November 22, 2025 1:06pm","extra":{}}],"extra":{"reasoning":"thought"}}
{"name":"System","is_user":false,"is_system":true,"send_date":"November 22, 2025 1:07pm","mes":"A note.","extra":{}}
{"name":"Crux","is_user":true,"is_system":false,"send_date":"November 22, 2025 1:08pm","mes":"Bye","extra":null}
"#;

    fn date(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> DateTime<Utc> {
        NaiveDateTime::new(
            chrono::NaiveDate::from_ymd_opt(y, mo, d).unwrap(),
            chrono::NaiveTime::from_hms_opt(h, mi, s).unwrap(),
        )
        .and_utc()
    }

    #[test]
    fn parses_header_messages_and_swipes() {
        let chat = parse(FIXTURE).unwrap();

        assert_eq!(chat.author_note, "Keep it short.");
        assert_eq!(chat.created_at, Some(date(2025, 11, 22, 0, 34, 38)));

        let shape: Vec<_> = chat
            .messages
            .iter()
            .map(|m| (m.parent, m.role.clone(), m.content.as_str()))
            .collect();

        use ChatRole::*;
        assert_eq!(
            shape,
            [
                (None, Assistant, "Hello, Crux."),
                (Some(0), User, "Hi!"),
                (Some(1), Assistant, "First take"),
                (Some(1), Assistant, "Second take"),
                (Some(1), Assistant, "Third take"),
                // The chat goes on from the chosen swipe.
                (Some(3), System, "A note."),
                (Some(5), User, "Bye"),
            ]
        );
        assert_eq!(chat.active_leaf, Some(6));

        assert_eq!(chat.messages[0].metadata["handle"], "char");
        assert_eq!(chat.messages[0].metadata["agent_name"], "Aelithra");
        assert_eq!(chat.messages[1].metadata["handle"], "user");
        assert_eq!(chat.messages[2].metadata["reasoning"], "hmm");
        assert_eq!(chat.messages[3].metadata["reasoning"], "thought");
        assert!(chat.messages[4].metadata.get("reasoning").is_none());

        assert_eq!(
            chat.messages[1].created_at,
            Some(date(2025, 11, 22, 0, 36, 0))
        );
        assert_eq!(
            chat.messages[2].created_at,
            Some(date(2025, 11, 22, 0, 37, 0))
        );
        assert_eq!(
            chat.messages[3].created_at,
            Some(date(2025, 11, 22, 13, 5, 0))
        );

        let codes: Vec<_> = chat.warnings.iter().map(|w| w.code).collect();
        assert_eq!(codes, ["attachments"]);
    }

    #[test]
    fn reads_other_date_spellings() {
        let iso = json!("2025-11-22T00:36:00.000Z");
        assert_eq!(
            parse_send_date(Some(&iso)),
            Some(date(2025, 11, 22, 0, 36, 0))
        );

        let millis = json!(date(2025, 11, 22, 0, 36, 0).timestamp_millis());
        assert_eq!(
            parse_send_date(Some(&millis)),
            Some(date(2025, 11, 22, 0, 36, 0))
        );

        let upper = json!("November 2, 2025 9:05PM");
        assert_eq!(
            parse_send_date(Some(&upper)),
            Some(date(2025, 11, 2, 21, 5, 0))
        );
       
        assert_eq!(parse_send_date(Some(&json!("yesterday"))), None);
        assert_eq!(
            parse_create_date("2025-11-22@00h34m38s123ms"),
            Some(date(2025, 11, 22, 0, 34, 38))
        );
    }

    #[test]
    fn rejects_files_without_messages() {
        assert!(parse(FIXTURE.lines().next().unwrap()).is_err());
        assert!(parse("not json").is_err());
    }

    fn stored(chat: &ImportedChat) -> (Conversation, Vec<ConversationMessage>) {
        let mut orders: HashMap<Option<usize>, i32> = HashMap::new();

        let messages: Vec<_> = chat
            .messages
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let order = orders.entry(m.parent).or_default();
                *order += 1;
                ConversationMessage {
                    id: Snowflake(i as i64 + 1),
                    conversation_id: Snowflake(99),
                    parent: m.parent.map(|p| Snowflake(p as i64 + 1)),
                    role: m.role.clone(),
                    content: m.content.clone(),
                    order: *order,
                    metadata: m.metadata.clone(),
                    created_at: m.created_at.unwrap(),
                    updated_at: Utc::now(),
                }
            })
            .collect();

        let convo = Conversation {
            id: Snowflake(99),
            user_id: Snowflake(1),
            character_id: Some(Snowflake(2)),
            char_version_id: Some(Snowflake(3)),
            realm_id: None,
            active_leaf_id: chat.active_leaf.map(|i| Snowflake(i as i64 + 1)),
            title: None,
            author_note: chat.author_note.clone(),
            created_at: chat.created_at.unwrap(),
            updated_at: Utc::now(),
        };

        (convo, messages)
    }

    #[test]
    fn round_trips_through_sillytavern() {
        let chat = parse(FIXTURE).unwrap();
        let (convo, messages) = stored(&chat);
        let out = render(&convo, "Crux", "Aelithra", &messages);
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);

        let ours: Vec<Value> = out
            .content
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let theirs: Vec<Value> = FIXTURE
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(ours.len(), theirs.len());

        assert_eq!(ours[0]["user_name"], "Crux");
        assert_eq!(ours[0]["character_name"], "Aelithra");
        assert_eq!(ours[0]["create_date"], theirs[0]["create_date"]);
        assert_eq!(ours[0]["chat_metadata"]["note_prompt"], "Keep it short.");

        for key in [
            "name",
            "is_user",
            "is_system",
            "send_date",
            "mes",
            "swipe_id",
            "swipes",
        ] {
            for (i, (a, b)) in ours.iter().zip(&theirs).enumerate().skip(1) {
                assert_eq!(a.get(key), b.get(key), "line {i}, {key}");
            }
        }
        assert_eq!(ours[3]["extra"]["reasoning"], "thought");
        assert_eq!(ours[3]["swipe_info"][0]["extra"]["reasoning"], "hmm");
    }

    #[test]
    fn export_fills_in_names_and_reports_what_it_drops() {
        let chat = parse(FIXTURE).unwrap();
        let (mut convo, mut messages) = stored(&chat);
        messages[0].content = "{{char:name}} greets {{user:name}}.".into();
        messages[1].metadata["images"] = json!(["sha256:a"]);

        let off_path = ConversationMessage {
            id: Snowflake(50),
            parent: Some(Snowflake(3)),
            ..messages[6].clone()
        };

        messages.push(off_path);
        convo.title = Some("ignored".into());

        let out = render(&convo, "Crux", "Aelithra", &messages);
        let first: Value = serde_json::from_str(out.content.lines().nth(1).unwrap()).unwrap();
        assert_eq!(first["mes"], "Aelithra greets Crux.");

        let codes: Vec<_> = out.warnings.iter().map(|w| w.code).collect();
        assert_eq!(codes, ["branches", "metadata"]);
        assert!(out.warnings[0].message.starts_with("1 message"));
    }
}
