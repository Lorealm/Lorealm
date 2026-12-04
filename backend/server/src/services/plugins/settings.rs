use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use weaver_lang::{
    EvalContext, EvalError, EvalErrorKind, InputDecl, InputType, Registry, Value, ValueDoc,
    ast::expr::Expr, bind_inputs, eval_expr_value, parse_value_doc,
};

use lorealm_storage::{
    Storage, StorageError,
    models::{RealmResourceKind, Snowflake},
};

use crate::util::weaver::{describe_parse_errors, json_to_weaver, weaver_to_json};

pub fn declarations(source: &str) -> Result<Vec<InputDecl>, String> {
    Ok(split(source)?.0)
}

fn split(source: &str) -> Result<(Vec<InputDecl>, Option<Expr>), String> {
    match parse_value_doc(&format!("{source}\n{{}}")) {
        Ok(doc) => Ok((doc.inputs, None)),
        Err(_) => parse(source).map(|doc| (doc.inputs, Some(doc.value))),
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Item {
    Input(String),
    Node(Node),
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Node {
    Group(String, Vec<Item>),
    Row(Vec<Item>),
    Column(Vec<Item>),
    Tabs(Vec<Tab>),
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Tab {
    Tab(String, Vec<Item>),
}

pub fn layout(
    source: &str,
    draft: &serde_json::Map<String, serde_json::Value>,
    keys: &Keys,
) -> Result<Option<Vec<Item>>, String> {
    let (decls, Some(value)) = split(source)? else {
        return Ok(None);
    };

    let registry = registry(keys);
    let mut ctx = KeyContext::new(keys);

    for decl in &decls {
        let one = std::slice::from_ref(decl);
        let value = draft
            .get(&decl.name)
            .and_then(|v| json_to_weaver(v).ok())
            .and_then(|v| {
                let given = BTreeMap::from([(decl.name.clone(), v)]);
                bind_inputs(one, &given, &mut ctx, &registry).ok()
            })
            .or_else(|| bind_inputs(one, &BTreeMap::new(), &mut ctx, &registry).ok())
            .and_then(|mut bound| bound.remove(&decl.name))
            .unwrap_or(Value::None);
        ctx.inputs.insert(decl.name.clone(), value);
    }

    let layout = eval_expr_value(&value, &mut ctx, &registry)
        .map_err(|e| format!("layout: {}", e.message))?;
    let json = weaver_to_json(&layout).map_err(|e| e.to_string())?;
    let items: Vec<Item> = serde_json::from_value(json).map_err(|e| format!("layout: {e}"))?;

    check(&items, &decls)?;

    Ok(Some(items))
}

fn check(items: &[Item], decls: &[InputDecl]) -> Result<(), String> {
    items.iter().try_for_each(|item| match item {
        Item::Input(name) if decls.iter().any(|d| &d.name == name) => Ok(()),
        Item::Input(name) => Err(format!("layout: no input named {name}")),
        Item::Node(Node::Group(_, items) | Node::Row(items) | Node::Column(items)) => {
            check(items, decls)
        }
        Item::Node(Node::Tabs(tabs)) => tabs
            .iter()
            .try_for_each(|Tab::Tab(_, items)| check(items, decls)),
    })
}

pub type Keys = BTreeMap<String, Vec<String>>;

pub async fn keys(
    storage: &dyn Storage,
    user_id: Snowflake,
    types: impl IntoIterator<Item = String>,
) -> Result<Keys, StorageError> {
    let mut keys: Keys = types.into_iter().map(|kind| (kind, Vec::new())).collect();
    for secret in storage.list_secrets_by_owner(user_id).await? {
        if let Some(ids) = keys.get_mut(&secret.provider) {
            ids.push(secret.id.to_string());
        }
    }
    use RealmResourceKind::*;
    let built_in = [
        (
            Character,
            ids(storage.list_characters_by_owner(user_id).await?, |c| c.id),
        ),
        (
            Lorebook,
            ids(storage.list_lorebooks_by_owner(user_id).await?, |l| l.id),
        ),
        (
            Template,
            ids(storage.list_templates(user_id).await?, |t| t.id),
        ),
        (Tool, ids(storage.list_tools(user_id).await?, |t| t.id)),
        (
            Persona,
            ids(storage.list_personas(user_id).await?, |p| p.id),
        ),
        (
            ConnectionProfile,
            ids(storage.list_profiles_by_owner(user_id).await?, |p| p.id),
        ),
        (Module, ids(storage.list_modules(user_id).await?, |m| m.id)),
    ];
    for (kind, ids) in built_in {
        keys.insert(kind.ref_name().into(), ids);
    }
    Ok(keys)
}

fn ids<T>(items: Vec<T>, id: impl Fn(&T) -> Snowflake) -> Vec<String> {
    items.iter().map(|item| id(item).to_string()).collect()
}

/// What the user saved for `handle`, unchecked.
pub async fn saved(
    storage: &dyn Storage,
    user_id: Snowflake,
    handle: &str,
) -> Result<serde_json::Map<String, serde_json::Value>, StorageError> {
    Ok(match storage.get_plugin_settings(user_id, handle).await? {
        Some(serde_json::Value::Object(values)) => values,
        _ => serde_json::Map::new(),
    })
}

/// Checks `values` against the declarations in `source`, and returns every
/// setting: the value given, or else its default.
pub fn resolve(
    source: &str,
    values: &serde_json::Map<String, serde_json::Value>,
    keys: &Keys,
) -> Result<serde_json::Value, String> {
    let decls = declarations(source)?;
    let mut given = BTreeMap::new();
    for (name, value) in values {
        let value = json_to_weaver(value).map_err(|e| format!("input {name}: {e}"))?;
        given.insert(name.clone(), value);
    }
    let settings = bind_inputs(&decls, &given, &mut KeyContext::new(keys), &registry(keys))
        .map_err(|e| describe(&decls, e))?;
    weaver_to_json(&Value::Object(settings)).map_err(|e| e.to_string())
}

pub use lorealm_plugins::URL_KIND;

pub fn url_of(value: &serde_json::Value) -> Option<reqwest::Url> {
    let map = value.as_object().filter(|map| map.len() == 1)?;
    let url = reqwest::Url::parse(map.get(URL_KIND)?.as_str()?).ok()?;
    let plain = matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none();
    plain.then_some(url)
}

/// The hosts of the URL settings in `settings`
pub fn granted_hosts(source: &str, settings: &serde_json::Value) -> Vec<String> {
    let Ok(decls) = declarations(source) else {
        return Vec::new();
    };
    let mut hosts = Vec::new();
    for decl in decls {
        if let Some(value) = settings.get(&decl.name) {
            collect_hosts(&decl.ty, value, &mut hosts);
        }
    }
    hosts
}

fn collect_hosts(ty: &InputType, value: &serde_json::Value, hosts: &mut Vec<String>) {
    match ty {
        InputType::Ref(kind) if kind == URL_KIND => {
            if let Some(url) = url_of(value) {
                let host = url.host_str().unwrap_or_default();
                hosts.push(match url.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_owned(),
                });
            }
        }
        InputType::List(inner) => {
            for item in value.as_array().into_iter().flatten() {
                collect_hosts(inner, item, hosts);
            }
        }
        InputType::Object(fields) => {
            for (name, ty) in fields {
                if let Some(field) = value.get(name) {
                    collect_hosts(ty, field, hosts);
                }
            }
        }
        _ => {}
    }
}

fn registry(keys: &Keys) -> Registry {
    let mut registry = Registry::new();
    registry.register_kind(URL_KIND);
    for kind in keys.keys() {
        registry.register_kind(kind);
    }
    registry
}

/// Settings have no variables, triggers or documents; only their `Ref<type>`
struct KeyContext {
    keys: Keys,
    inputs: BTreeMap<String, Value>,
}

impl KeyContext {
    fn new(keys: &Keys) -> Self {
        Self {
            keys: keys.clone(),
            inputs: BTreeMap::new(),
        }
    }
}

impl EvalContext for KeyContext {
    fn resolve_variable(&self, scope: &str, name: &str) -> Result<Option<Value>, EvalError> {
        Ok(match scope {
            "input" => self.inputs.get(name).cloned(),
            _ => None,
        })
    }

    fn set_variable(&mut self, _: &str, _: &str, _: Value) -> Result<(), EvalError> {
        Err(EvalError::host_error("settings can't set variables"))
    }

    fn fire_trigger(&mut self, _: &str, _: &Registry) -> Result<String, EvalError> {
        Err(EvalError::host_error("settings can't fire triggers"))
    }

    fn resolve_document(&mut self, _: &str, _: &Registry) -> Result<String, EvalError> {
        Err(EvalError::host_error("settings can't include documents"))
    }

    fn validate_input(&self, kind: &str, value: &Value) -> Result<(), EvalError> {
        if kind == URL_KIND {
            let valid = matches!(value, Value::None)
                || weaver_to_json(value).is_ok_and(|json| url_of(&json).is_some());
            return match valid {
                true => Ok(()),
                false => Err(EvalError::new(
                    EvalErrorKind::TypeError,
                    "enter an http or https address, like http://localhost:7860",
                )),
            };
        }
        let held = matches!(value, Value::None)
            || value.as_string().is_some_and(|id| {
                self.keys
                    .get(kind)
                    .is_some_and(|ids| ids.iter().any(|i| i == id))
            });
        if held {
            Ok(())
        } else if let Some(kind) = RealmResourceKind::from_ref_name(kind) {
            Err(EvalError::new(
                EvalErrorKind::TypeError,
                format!("pick one of your {}s", kind.as_str()),
            ))
        } else {
            Err(EvalError::new(
                EvalErrorKind::TypeError,
                format!("pick one of your {kind} keys"),
            ))
        }
    }
}

fn parse(source: &str) -> Result<ValueDoc, String> {
    parse_value_doc(source).map_err(|errors| describe_parse_errors(source, &errors))
}

/// Names the setting an error is about, where Weaver's message doesn't.
fn describe(decls: &[InputDecl], e: EvalError) -> String {
    let decl = decls.iter().find(|d| Some(d.span) == e.span);
    // Some of Weaver's messages already name it.
    let named = e.message.starts_with("input ") || e.message.starts_with("missing required input");
    match decl {
        Some(decl) if !named => format!("input {}: {}", decl.name, e.message),
        _ => e.message,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const SOURCE: &str = r#"#inputs
voice: enum("rachel", "adam") = "rachel"
speed: range(0.5, 2) = 1
autoplay: bool
"#;

    fn values(value: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn reads_declarations() {
        let names: Vec<_> = declarations(SOURCE)
            .unwrap()
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert_eq!(names, ["voice", "speed", "autoplay"]);
    }

    #[test]
    fn applies_defaults() {
        let settings = resolve(SOURCE, &values(json!({ "autoplay": true })), &Keys::new()).unwrap();
        assert_eq!(
            settings,
            json!({ "voice": "rachel", "speed": 1, "autoplay": true })
        );
    }

    #[test]
    fn rejects_invalid_values() {
        let cases = [
            (json!({}), "missing required input: autoplay"),
            (
                json!({ "autoplay": "yes" }),
                "input autoplay: expected bool",
            ),
            (json!({ "autoplay": true, "voice": "bob" }), "input voice"),
            (json!({ "autoplay": true, "speed": 3 }), "input speed"),
            (
                json!({ "autoplay": true, "volume": 1 }),
                "no such input: volume",
            ),
        ];
        for (given, expected) in cases {
            let err = resolve(SOURCE, &values(given), &Keys::new()).unwrap_err();
            assert!(err.contains(expected), "{err}");
        }
    }

    #[test]
    fn a_key_must_be_one_of_the_users() {
        let source = "#inputs\nkey: Ref<elevenlabs>\n";
        let keys = Keys::from([("elevenlabs".into(), vec!["1".into()])]);
        let resolve =
            |key: &str, keys: &Keys| resolve(source, &values(json!({ "key": key })), keys);

        assert_eq!(resolve("1", &keys).unwrap(), json!({ "key": "1" }));
        assert!(
            resolve("2", &keys)
                .unwrap_err()
                .contains("input key: pick one of your elevenlabs keys")
        );
        assert!(
            resolve("1", &Keys::new())
                .unwrap_err()
                .contains("unknown entity kind")
        );
        let optional = "#inputs\nkey: Ref<elevenlabs> = null\n";
        assert_eq!(
            super::resolve(optional, &values(json!({})), &keys).unwrap(),
            json!({ "key": null })
        );
    }

    #[test]
    fn a_profile_must_be_one_of_the_users() {
        let source = "#inputs\nprofile: Ref<ConnectionProfile> = null\n";
        let keys = Keys::from([("ConnectionProfile".into(), vec!["7".into()])]);
        let resolve = |given| super::resolve(source, &values(given), &keys);

        assert_eq!(
            resolve(json!({ "profile": "7" })).unwrap(),
            json!({ "profile": "7" })
        );
        assert_eq!(resolve(json!({})).unwrap(), json!({ "profile": null }));
        assert!(
            resolve(json!({ "profile": "8" }))
                .unwrap_err()
                .contains("input profile: pick one of your connection profiles")
        );
    }

    #[test]
    fn a_resource_must_be_one_of_the_users() {
        let source = "#inputs\nbooks: [Ref<Lorebook>]\nwho: Ref<Character> = null\n";
        let keys = Keys::from([
            ("Lorebook".into(), vec!["1".into(), "2".into()]),
            ("Character".into(), vec!["3".into()]),
        ]);
        let resolve = |given| super::resolve(source, &values(given), &keys);

        assert_eq!(
            resolve(json!({ "books": ["1", "2"], "who": "3" })).unwrap(),
            json!({ "books": ["1", "2"], "who": "3" })
        );
        assert!(
            resolve(json!({ "books": ["1", "4"] }))
                .unwrap_err()
                .contains("pick one of your lorebooks")
        );
        assert!(
            resolve(json!({ "books": [], "who": "1" }))
                .unwrap_err()
                .contains("input who: pick one of your characters")
        );
    }

    #[test]
    fn a_url_setting_holds_an_http_address() {
        let source = "#inputs\nbase: Ref<Url> = Url(\"http://localhost:7860\")\n";
        let resolve = |given| super::resolve(source, &values(given), &Keys::new());

        assert_eq!(
            resolve(json!({})).unwrap(),
            json!({ "base": { "Url": "http://localhost:7860" } })
        );
        assert!(resolve(json!({ "base": { "Url": "https://a.trycloudflare.com/" } })).is_ok());
        for bad in [
            json!({ "base": "http://localhost:7860" }),
            json!({ "base": { "Url": "ftp://example.com" } }),
            json!({ "base": { "Url": "localhost:7860" } }),
            json!({ "base": { "Url": "http://user:pass@example.com" } }),
            json!({ "base": { "Url": "http://a.com", "x": 1 } }),
        ] {
            let err = resolve(bad.clone()).unwrap_err();
            assert!(
                err.contains("input base: enter an http or https address"),
                "{bad}: {err}"
            );
        }
    }

    #[test]
    fn url_settings_grant_their_hosts() {
        let source = "#inputs\nbase: Ref<Url>\nmirrors: [Ref<Url>] = []\nname: string = \"x\"\n";
        let settings = json!({
            "base": { "Url": "http://localhost:7860/sdapi" },
            "mirrors": [{ "Url": "https://a.trycloudflare.com" }, { "Url": "http://[::1]:80/" }],
            "name": "x",
        });
        assert_eq!(
            granted_hosts(source, &settings),
            ["localhost:7860", "a.trycloudflare.com", "[::1]"]
        );
    }

    const LAYOUT: &str = r#"#inputs
provider: enum("elevenlabs", "openai") = "elevenlabs"
voice: string
model: string = "tts-1"

[
  "provider"
  {# if input:provider == "elevenlabs" #}
    Group("ElevenLabs", ["voice"])
  {# else #}
    Tabs([Tab("OpenAI", [Row(["model"])])])
  {# endif #}
]
"#;

    fn layout_of(source: &str, draft: serde_json::Value) -> Result<serde_json::Value, String> {
        let items = layout(source, &values(draft), &Keys::new())?;
        Ok(serde_json::to_value(items).unwrap())
    }

    #[test]
    fn a_layout_follows_the_draft() {
        assert_eq!(
            layout_of(LAYOUT, json!({})).unwrap(),
            json!(["provider", { "Group": ["ElevenLabs", ["voice"]] }])
        );
        assert_eq!(
            layout_of(LAYOUT, json!({ "provider": "openai" })).unwrap(),
            json!(["provider", { "Tabs": [{ "Tab": ["OpenAI", [{ "Row": ["model"] }]] }] }])
        );
        // A value that doesn't hold yet reads as the default.
        assert_eq!(
            layout_of(LAYOUT, json!({ "provider": "bob" })).unwrap(),
            layout_of(LAYOUT, json!({})).unwrap()
        );
    }

    #[test]
    fn settings_with_a_layout_resolve_as_without() {
        let settings = resolve(LAYOUT, &values(json!({ "voice": "rachel" })), &Keys::new());
        assert_eq!(
            settings.unwrap(),
            json!({ "provider": "elevenlabs", "voice": "rachel", "model": "tts-1" })
        );
        assert_eq!(layout_of(SOURCE, json!({})).unwrap(), json!(null));
    }

    #[test]
    fn a_layout_names_only_inputs() {
        let source = "#inputs\nx: bool\n\n[Row([\"x\", \"y\"])]";
        assert!(
            layout_of(source, json!({}))
                .unwrap_err()
                .contains("no input named y")
        );
        assert!(layout_of("#inputs\nx: bool\n\n[1]", json!({})).is_err());
    }
}
