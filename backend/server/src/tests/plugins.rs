use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use lorealm_plugins::Version;
use lorealm_storage::{
    ConnectionStorage, ConversationStorage, PersonaStorage, PluginStorage,
    models::{PluginLog, PluginLogLevel, PluginLogSource, Snowflake},
};
use tokio::sync::OnceCell;

use crate::{
    config::PluginConfig,
    errors::PluginError,
    services::{
        chat::{CancelGuard, PromptMessage},
        commands::Generation,
        context_template::PromptRole,
        plugins::{LoadProblem, PluginService, UserVocabulary},
        state::StateService,
        weaver::{WeaverHost, WeaverProfile, compile_template},
    },
    tests::Harness,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../plugins/tests/fixtures")
        .join(name)
}

/// An empty plugins directory of its own.
fn fresh_dir() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("lorealm-plugins-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A plugin service over the harness's storage, reading plugins from `dir`.
fn service(h: &Harness, dir: PathBuf, config: PluginConfig) -> Arc<PluginService> {
    let storage = Arc::clone(&h.store) as Arc<dyn lorealm_storage::Storage>;
    Arc::new(PluginService::new(
        Arc::clone(&storage),
        Arc::clone(&h.blobs),
        Arc::clone(&h.snow),
        Arc::new(StateService::new(storage)),
        Arc::clone(&h.connection),
        config,
        dir,
    ))
}

/// The fixtures, installed from source once per test run.
async fn installed_dir() -> PathBuf {
    static DIR: OnceCell<PathBuf> = OnceCell::const_new();
    DIR.get_or_init(|| async {
        let h = Harness::new().await;
        let dir = fresh_dir();
        let plugins = service(&h, dir.clone(), PluginConfig::default());
        // `hello` first: the others reuse its build output.
        for name in [
            "hello",
            "hello_addon",
            "hello_rival",
            "no_data",
            "unpermitted",
        ] {
            plugins
                .install_from_source(Snowflake(0), fixture(name))
                .await
                .unwrap_or_else(|e| panic!("installing {name}: {e}"));
        }
        dir
    })
    .await
    .clone()
}

/// A harness with the fixtures installed, whose user has an active persona
/// called Ada.
async fn harness() -> Harness {
    let mut h = Harness::new().await;
    h.plugins = service(&h, installed_dir().await, PluginConfig::default());
    let persona = h.persona(h.user, "Ada").await;
    h.store.set_active_persona(h.user, persona).await.unwrap();
    h
}

fn prompt() -> Vec<PromptMessage> {
    ask("Hi")
}

fn ask(content: &str) -> Vec<PromptMessage> {
    vec![PromptMessage {
        role: PromptRole::User,
        content: content.into(),
    }]
}

/// Whether an entry from `source` at `level` contains `text`.
fn logged(logs: &[PluginLog], source: PluginLogSource, level: PluginLogLevel, text: &str) -> bool {
    logs.iter()
        .any(|l| l.source == source && l.level == level && l.message.contains(text))
}

#[tokio::test]
async fn enabled_plugin_edits_the_prompt() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();

    let out = h.plugins.prompt_build(h.user, None, prompt()).await;

    assert_eq!(out.len(), 2);
    assert_eq!(out[1].role, PromptRole::System);
    assert_eq!(out[1].content, "Hello, Ada! #1");
}

#[tokio::test]
async fn disabling_unmounts_the_plugin() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.prompt_build(h.user, None, prompt()).await;

    h.plugins.disable(h.user, "hello").await.unwrap();
    let out = h.plugins.prompt_build(h.user, None, prompt()).await;

    assert_eq!(out.len(), 1);
}

#[tokio::test]
async fn plugins_are_per_user() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();

    let out = h.plugins.prompt_build(h.stranger, None, prompt()).await;

    assert_eq!(out.len(), 1);
}

#[tokio::test]
async fn plugin_that_fails_init_is_skipped() {
    let h = harness().await;
    h.plugins.enable(h.user, "unpermitted").await.unwrap();

    let out = h.plugins.prompt_build(h.user, None, prompt()).await;

    assert_eq!(out.len(), 1);
}

#[tokio::test]
async fn only_installed_plugins_can_be_enabled() {
    let h = harness().await;

    for handle in ["missing", "../fixtures/hello", ""] {
        let result = h.plugins.enable(h.user, handle).await;
        assert!(
            matches!(result, Err(PluginError::NotFound(_))),
            "{handle:?}"
        );
    }
}

#[tokio::test]
async fn list_marks_enabled_plugins() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();

    let plugins = h.plugins.list(h.user, false).await.unwrap();
    let enabled: Vec<_> = plugins
        .iter()
        .map(|p| (p.info.handle.as_str(), p.enabled))
        .collect();

    assert!(enabled.contains(&("hello", true)), "{enabled:?}");
    assert!(enabled.contains(&("unpermitted", false)), "{enabled:?}");
}

#[tokio::test]
async fn persisted_data_survives_remounting() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.prompt_build(h.user, None, prompt()).await;

    h.plugins.disable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello").await.unwrap();
    let out = h.plugins.prompt_build(h.user, None, prompt()).await;

    assert_eq!(out[1].content, "Hello, Ada! #2");
}

#[tokio::test]
async fn persisted_data_is_per_user() {
    let h = harness().await;
    let persona = h.persona(h.stranger, "Bo").await;
    h.store
        .set_active_persona(h.stranger, persona)
        .await
        .unwrap();
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.stranger, "hello").await.unwrap();
    h.plugins.prompt_build(h.user, None, prompt()).await;

    let out = h.plugins.prompt_build(h.stranger, None, prompt()).await;

    assert_eq!(out[1].content, "Hello, Bo! #1");
}

#[tokio::test]
async fn plugin_logs_are_stored_per_user() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();

    h.plugins.prompt_build(h.user, None, prompt()).await;
    let logs = h.plugins.logs(h.user, "hello").await.unwrap();
    let theirs = h.plugins.logs(h.stranger, "hello").await.unwrap();

    use PluginLogLevel::Info;
    use PluginLogSource::Guest;
    assert!(logged(&logs, Guest, Info, "greeting #1"), "{logs:#?}");
    assert!(
        logged(&logs, Guest, Info, "printed greeting #1"),
        "{logs:#?}"
    );
    assert!(theirs.is_empty());
}

#[tokio::test]
async fn crashing_plugin_is_logged_and_stopped() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();

    h.plugins.prompt_build(h.user, None, ask("crash")).await;
    let logs = h.plugins.logs(h.user, "hello").await.unwrap();

    use PluginLogSource::{Guest, Host};
    assert!(logged(
        &logs,
        Guest,
        PluginLogLevel::Warn,
        "crashed on purpose"
    ));
    assert!(logged(&logs, Host, PluginLogLevel::Error, ""));
    assert!(logs[0].message.starts_with("Plugin stopped"), "{logs:#?}");
}

#[tokio::test]
async fn enabled_plugin_that_is_not_installed_is_logged() {
    let h = harness().await;
    h.store
        .enable_user_plugin(h.user, "missing", "0.1.0")
        .await
        .unwrap();

    h.plugins.prompt_build(h.user, None, prompt()).await;
    let logs = h.plugins.logs(h.user, "missing").await.unwrap();

    assert!(
        logged(
            &logs,
            PluginLogSource::Host,
            PluginLogLevel::Error,
            "not installed"
        ),
        "{logs:#?}"
    );
}

#[tokio::test]
async fn log_keeps_only_the_newest_entries() {
    let h = harness().await;
    let plugins = service(
        &h,
        installed_dir().await,
        PluginConfig {
            log_cap: 3,
            ..Default::default()
        },
    );
    plugins.enable(h.user, "hello").await.unwrap();

    for _ in 0..3 {
        plugins.prompt_build(h.user, None, prompt()).await;
    }
    let logs = plugins.logs(h.user, "hello").await.unwrap();
    let messages: Vec<_> = logs.iter().map(|l| l.message.as_str()).collect();

    assert_eq!(
        messages,
        ["printed greeting #3", "greeting #3", "printed greeting #2"]
    );
}

#[tokio::test]
async fn a_plugin_cannot_be_enabled_before_its_requirement() {
    let h = harness().await;

    let result = h.plugins.enable(h.user, "hello_addon").await;

    assert!(
        matches!(&result, Err(PluginError::CannotEnable(_, reason)) if reason.contains("requires `hello`")),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_plugin_loads_after_its_requirement() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();

    let out = h.plugins.prompt_build(h.user, None, prompt()).await;

    assert_eq!(out.len(), 3);
}

#[tokio::test]
async fn a_required_plugin_cannot_be_disabled() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();

    let result = h.plugins.disable(h.user, "hello").await;

    assert!(
        matches!(&result, Err(PluginError::Required(_, by)) if by == &["hello_addon"]),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_conflicting_plugin_cannot_be_enabled() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();

    let result = h.plugins.enable(h.user, "hello_rival").await;

    assert!(
        matches!(&result, Err(PluginError::CannotEnable(_, reason)) if reason == "conflicts with `hello`"),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_conflict_that_got_past_enabling_is_skipped_and_logged() {
    let h = harness().await;
    h.store
        .enable_user_plugin(h.user, "hello", "0.1.0")
        .await
        .unwrap();
    h.store
        .enable_user_plugin(h.user, "hello_rival", "0.1.0")
        .await
        .unwrap();

    let out = h.plugins.prompt_build(h.user, None, prompt()).await;
    let logs = h.plugins.logs(h.user, "hello_rival").await.unwrap();

    assert_eq!(out.len(), 2);
    assert!(
        logged(
            &logs,
            PluginLogSource::Host,
            PluginLogLevel::Error,
            "Not loaded: it conflicts with `hello`."
        ),
        "{logs:#?}"
    );
}

fn handles(order: &[&str]) -> Vec<String> {
    order.iter().map(|&h| h.to_owned()).collect()
}

/// All five installed fixtures.
const INSTALLED: [&str; 5] = [
    "unpermitted",
    "no_data",
    "hello_rival",
    "hello_addon",
    "hello",
];

async fn listed(h: &Harness) -> Vec<String> {
    let plugins = h.plugins.list(h.user, false).await.unwrap();
    plugins.into_iter().map(|p| p.info.handle).collect()
}

async fn load_order(h: &Harness) -> Vec<String> {
    let plugins = h.store.list_user_plugins(h.user).await.unwrap();
    plugins.into_iter().map(|p| p.handle).collect()
}

#[tokio::test]
async fn load_order_must_list_exactly_the_installed_plugins() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();

    for order in [
        &INSTALLED[..4],
        &["hello"][..],
        &[INSTALLED.as_slice(), &["missing"]].concat(),
        &[INSTALLED.as_slice(), &["hello"]].concat(),
    ] {
        let result = h.plugins.set_order(h.user, handles(order)).await;
        assert!(
            matches!(result, Err(PluginError::InvalidOrder)),
            "{order:?}: {result:?}"
        );
    }

    h.plugins
        .set_order(h.user, handles(&INSTALLED))
        .await
        .unwrap();

    assert_eq!(listed(&h).await, INSTALLED);
}

#[tokio::test]
async fn an_enabled_plugin_loads_where_it_was_placed() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins
        .set_order(h.user, handles(&INSTALLED))
        .await
        .unwrap();

    h.plugins.enable(h.user, "unpermitted").await.unwrap();

    assert_eq!(load_order(&h).await, ["unpermitted", "hello"]);
}

#[tokio::test]
async fn an_order_against_the_manifests_is_kept_and_reported() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();

    // `hello_addon` requires `hello`, so it can't load first.
    h.plugins
        .set_order(h.user, handles(&INSTALLED))
        .await
        .unwrap();

    let plugins = h.plugins.list(h.user, false).await.unwrap();
    let addon = plugins
        .iter()
        .find(|p| p.info.handle == "hello_addon")
        .unwrap();
    assert_eq!(listed(&h).await, INSTALLED);
    assert_eq!(addon.load_after, ["hello"]);
    assert_eq!(load_order(&h).await, ["hello_addon", "hello"]);
}

async fn with_hello() -> (Harness, UserVocabulary) {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    let plugins = h.plugins.vocabulary(h.user).await.unwrap();
    (h, plugins)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_processor_runs_in_a_template() {
    let (_h, plugins) = with_hello().await;
    let host = WeaverHost::builder()
        .profile(WeaverProfile::ChatTurn)
        .plugins(Some(plugins))
        .build();

    let body = compile_template(r#"@[hello.shout(text: "hi")]"#).unwrap();
    let outcome = host.evaluate(body).await.unwrap();

    assert_eq!(outcome.to_output_string(), "HI!");
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_callables_run_in_inline_hosts() {
    let (_h, plugins) = with_hello().await;
    let host = WeaverHost::builder()
        .profile(WeaverProfile::RealmCondition)
        .plugins(Some(plugins))
        .build();

    let body = compile_template(r#"@[hello.shout(text: "hi")]"#).unwrap();
    let outcome = host.evaluate_inline(body).unwrap();

    assert_eq!(outcome.to_output_string(), "HI!");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_command_runs_under_its_handle() {
    let (_h, plugins) = with_hello().await;
    let host = WeaverHost::builder()
        .profile(WeaverProfile::ChatTurn)
        .plugins(Some(plugins))
        .build();

    let body = compile_template(r#"$[hello.greet("Ada")]"#).unwrap();
    let outcome = host.evaluate(body).await.unwrap();

    let signature = host.registry().command_signature("hello.greet").unwrap();
    assert_eq!(signature.params[0].name, "name");
    assert_eq!(outcome.to_output_string(), "Hello, Ada!");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_plugin_command_is_an_evaluation_error() {
    let (_h, plugins) = with_hello().await;
    let host = WeaverHost::builder()
        .profile(WeaverProfile::Command)
        .plugins(Some(plugins))
        .build();

    let body = compile_template("$[hello.greet(42)]").unwrap();
    let err = host.evaluate(body).await.unwrap_err();

    assert!(err.to_string().contains("expected a string"), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_tool_runs_from_its_row_and_attaches_images() {
    use crate::services::commands::CommandEffect;
    use lorealm_storage::models::ToolSurface;
    use weaver_lang::Value;

    let (h, plugins) = with_hello().await;
    let rows = plugins.tool_rows(h.user);
    let row = &rows[0];
    assert_eq!(
        (row.name.as_str(), row.surface),
        ("sketch", ToolSurface::Both)
    );
    assert!(row.id.0 < 0, "{:?}", row.id);
    assert_eq!(plugins.tool_row(h.user, row.id).unwrap().name, "sketch");

    let args = std::collections::HashMap::from([
        ("prompt".to_owned(), Value::None),
        ("rest".to_owned(), Value::String("a fox".into())),
    ]);
    let host = WeaverHost::builder()
        .profile(WeaverProfile::Command)
        .args(args)
        .plugins(Some(plugins.in_conversation(Some(Snowflake(7)))))
        .build();
    let outcome = host
        .evaluate(compile_template(&row.body).unwrap())
        .await
        .unwrap();

    assert_eq!(outcome.to_output_string(), "Sketched a fox in Some(7)");
    assert!(
        matches!(outcome.effects.as_slice(), [CommandEffect::Image { uri }] if uri.starts_with("sha256:")),
        "{:?}",
        outcome.effects
    );
}

#[tokio::test]
async fn plugin_sources_are_listed_under_their_handle() {
    let (_h, plugins) = with_hello().await;

    let sources: Vec<_> = plugins.sources().map(|s| s.definition()).collect();

    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].source_id, "plugin:hello");
    assert_eq!(sources[0].name, "Hello");
    assert_eq!(sources[0].nodes[0].node_id, "greeting");
}

#[tokio::test]
async fn only_a_registered_source_node_reaches_the_plugin() {
    let (h, plugins) = with_hello().await;

    let known = plugins
        .source_blocks("hello", "greeting", r#"{"name":"Ada"}"#)
        .await;
    let dropped = plugins.source_blocks("hello", "farewell", "{}").await;

    assert_eq!(known[0].content, "Greetings, Ada.");
    assert!(dropped.is_empty());
    let logs = h.plugins.logs(h.user, "hello").await.unwrap();
    assert!(logged(
        &logs,
        PluginLogSource::Host,
        PluginLogLevel::Warn,
        "the node `farewell`"
    ));
}

#[tokio::test]
async fn a_user_without_plugins_has_no_vocabulary() {
    let h = harness().await;

    assert!(h.plugins.vocabulary(h.user).await.is_none());
}

/// A pool with `tally:n` set to 41.
fn tally_pool() -> Arc<std::sync::Mutex<crate::services::state::StatePool>> {
    let mut pool = crate::services::state::StatePool::new();
    pool.entry("tally".into())
        .or_default()
        .insert("n".into(), serde_json::json!(41));
    Arc::new(std::sync::Mutex::new(pool))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plugin_command_reads_and_writes_state() {
    let (_h, plugins) = with_hello().await;
    let host = WeaverHost::builder()
        .profile(WeaverProfile::ChatTurn)
        .pool(tally_pool())
        .plugins(Some(plugins))
        .build();

    let body = compile_template(r#"$[hello.tally("n")]"#).unwrap();
    let outcome = host.evaluate(body).await.unwrap();

    let signature = host.registry().command_signature("hello.tally").unwrap();
    assert!(signature.mutates_context);
    assert_eq!(outcome.to_output_string(), "42");
    assert_eq!(outcome._pool["tally"]["n"], serde_json::json!(42));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_only_host_refuses_a_plugin_write() {
    let (_h, plugins) = with_hello().await;
    let host = WeaverHost::builder()
        .profile(WeaverProfile::RealmCondition)
        .pool(tally_pool())
        .plugins(Some(plugins))
        .build();

    let body = compile_template(r#"$[hello.tally("n")]"#).unwrap();
    let err = host.evaluate_inline(body).unwrap_err();

    assert!(err.to_string().contains("read-only"), "{err}");
}

#[tokio::test]
async fn a_declared_frontend_entry_is_served_to_users_who_enabled_it() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();

    let html = h
        .plugins
        .frontend_entry(h.user, "hello", "inspector.html", false)
        .await
        .unwrap();
    let theirs = h
        .plugins
        .frontend_entry(h.stranger, "hello", "inspector.html", false)
        .await;
    let undeclared = h
        .plugins
        .frontend_entry(h.user, "hello", "../manifest.toml", false)
        .await;

    assert!(html.contains("lorealm.call('greet'"));
    assert!(matches!(theirs, Err(PluginError::NotFound(_))));
    assert!(matches!(undeclared, Err(PluginError::NotFound(_))));
}

#[tokio::test]
async fn the_frontend_reaches_its_own_backend() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();

    let greeting = h
        .plugins
        .call_frontend(
            h.user,
            "hello",
            "greet".into(),
            serde_json::json!({"name": "Ada"}),
            None,
            None,
            false,
        )
        .await
        .unwrap();
    let unknown = h
        .plugins
        .call_frontend(
            h.user,
            "hello",
            "nope".into(),
            serde_json::json!({}),
            None,
            None,
            false,
        )
        .await;
    let not_enabled = h
        .plugins
        .call_frontend(
            h.stranger,
            "hello",
            "greet".into(),
            serde_json::json!({}),
            None,
            None,
            false,
        )
        .await;

    assert_eq!(greeting, serde_json::json!("Hello, Ada!"));
    assert!(matches!(unknown, Err(PluginError::CallFailed(_, _))));
    assert!(matches!(not_enabled, Err(PluginError::NotFound(_))));
}

#[tokio::test]
async fn the_backend_reaches_only_its_users_frontend() {
    use futures_util::StreamExt;

    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    let mut mine = std::pin::pin!(h.plugins.frontend_events(h.user));
    let mut theirs = std::pin::pin!(h.plugins.frontend_events(h.stranger));

    h.plugins
        .call_frontend(
            h.user,
            "hello",
            "send".into(),
            serde_json::json!({"n": 1}),
            None,
            None,
            false,
        )
        .await
        .unwrap();

    let event = mine.next().await.unwrap();
    assert_eq!(
        (event.handle.as_str(), event.name.as_str(), event.payload),
        ("hello", "echo", serde_json::json!({"n": 1}))
    );
    let leaked = tokio::time::timeout(std::time::Duration::from_millis(50), theirs.next()).await;
    assert!(leaked.is_err());
}

#[tokio::test]
async fn the_plugin_list_carries_frontend_slots() {
    let h = harness().await;

    let plugins = h.plugins.list(h.user, false).await.unwrap();
    let hello = plugins.iter().find(|p| p.info.handle == "hello").unwrap();

    assert_eq!(hello.slots[0].slot, "inspector");
    assert_eq!(hello.slots[0].entry, "inspector.html");
}

/// The entries of `handle`'s slots in the user's plugin list.
async fn listed_entries(h: &Harness, handle: &str, allow_unsafe: bool) -> Vec<String> {
    let plugins = h.plugins.list(h.user, allow_unsafe).await.unwrap();
    let plugin = plugins.iter().find(|p| p.info.handle == handle).unwrap();
    plugin.slots.iter().map(|s| s.entry.clone()).collect()
}

#[tokio::test]
async fn unsafe_slots_need_a_user_allowed_them() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();

    let refused = h
        .plugins
        .frontend_entry(h.user, "hello", "panel.js", false)
        .await;
    let module = h
        .plugins
        .frontend_entry(h.user, "hello", "panel.js", true)
        .await
        .unwrap();

    assert!(
        !listed_entries(&h, "hello", false)
            .await
            .contains(&"panel.js".into())
    );
    assert!(
        listed_entries(&h, "hello", true)
            .await
            .contains(&"panel.js".into())
    );
    assert!(matches!(refused, Err(PluginError::NotFound(_))));
    assert!(module.contains("export function mount"));
}

#[tokio::test]
async fn unsafe_slots_need_the_plugins_permission() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();

    let refused = h
        .plugins
        .frontend_entry(h.user, "hello_addon", "panel.js", true)
        .await;

    assert!(listed_entries(&h, "hello_addon", true).await.is_empty());
    assert!(matches!(refused, Err(PluginError::NotFound(_))));
}

/// A source for `hello` at `version`, reusing the fixture's build output.
fn hello_source(version: &str) -> PathBuf {
    let dir = fresh_dir();
    let wasm = fixture("hello/target/wasm32-wasip2/release/hello.wasm");
    let manifest = format!(
        r#"
        [plugin]
        name = "Hello"
        handle = "hello"
        description = ""
        author = "Lorealm"
        version = "{version}"
        api = "0.4.0"
        permissions = ["prompt:write", "chat:read", "chat:write", "tools:write", "persona:read", "data:persist"]

        [structure]
        backend = "{}"
        "#,
        wasm.display()
    );
    std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
    dir
}

#[tokio::test]
async fn installing_builds_and_stages_the_plugin() {
    let h = harness().await;
    let dir = fresh_dir();
    let plugins = service(&h, dir.clone(), PluginConfig::default());

    let report = plugins
        .install_from_source(h.user, fixture("hello"))
        .await
        .unwrap();
    let again = plugins.install_from_source(h.user, fixture("hello")).await;

    let installed = dir.join("hello@0.1.0");
    assert_eq!(
        (report.handle.as_str(), report.version.as_str()),
        ("hello", "0.1.0")
    );
    assert!(report.log.contains("$ cargo build"), "{}", report.log);
    assert!(installed.join("backend.wasm").is_file());
    assert!(installed.join("frontend/inspector.html").is_file());
    assert!(!installed.join("src").exists(), "sources aren't installed");
    assert!(matches!(again, Err(PluginError::AlreadyInstalled(_))));
}

#[tokio::test]
async fn a_plugin_built_for_another_api_is_refused() {
    let h = harness().await;
    let dir = fresh_dir();
    let plugins = service(&h, dir.clone(), PluginConfig::default());
    let source = hello_source("0.1.0");
    let manifest = std::fs::read_to_string(source.join("manifest.toml")).unwrap();
    std::fs::write(
        source.join("manifest.toml"),
        manifest.replace(r#"api = "0.4.0""#, r#"api = "0.0.9""#),
    )
    .unwrap();

    let result = plugins.install_prebuilt(h.user, source).await.err();

    assert!(
        matches!(&result, Some(PluginError::InvalidSource(r)) if r.contains("plugin API 0.0.9")),
        "{result:?}"
    );
    assert!(!dir.join("hello@0.1.0").exists());
}

#[tokio::test]
async fn an_installed_plugin_that_cannot_load_is_still_listed() {
    let h = harness().await;
    let dir = fresh_dir();
    let before = service(&h, dir.clone(), PluginConfig::default());
    before
        .install_from_source(h.user, hello_source("0.1.0"))
        .await
        .unwrap();
    before.enable(h.user, "hello").await.unwrap();
    let path = dir.join("hello@0.1.0/manifest.toml");
    let manifest = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        manifest.replace(r#"api = "0.4.0""#, r#"api = "0.0.9""#),
    )
    .unwrap();

    // A new service, as after a server upgrade.
    let plugins = service(&h, dir, PluginConfig::default());
    let outdated = plugins.list(h.user, false).await.unwrap();
    std::fs::write(&path, "not a manifest").unwrap();
    let unreadable = plugins.list(h.user, false).await.unwrap();
    plugins.disable(h.user, "hello").await.unwrap();
    let disabled = plugins.list(h.user, false).await.unwrap();

    assert_eq!(outdated[0].info.name, "Hello");
    assert!(outdated[0].enabled);
    assert!(
        matches!(&outdated[0].problem, Some(LoadProblem::Api { api }) if api.to_string() == "0.0.9")
    );
    assert_eq!(unreadable[0].info.handle, "hello");
    assert!(matches!(unreadable[0].problem, Some(LoadProblem::Broken)));
    assert!(!disabled[0].enabled);
}

#[tokio::test]
async fn a_failed_build_is_reported_and_logged() {
    let h = harness().await;
    let plugins = service(&h, fresh_dir(), PluginConfig::default());
    let source = fresh_dir();
    std::fs::write(
        source.join("manifest.toml"),
        r#"
        [plugin]
        name = "Broken"
        handle = "broken"
        description = ""
        author = "Lorealm"
        version = "0.1.0"
        api = "0.4.0"

        [build]
        backend = ["sh", "-c", "echo compiling; exit 3"]
        "#,
    )
    .unwrap();

    let result = plugins.install_from_source(h.user, source).await;
    let logs = plugins.logs(h.user, "broken").await.unwrap();

    assert!(matches!(result, Err(PluginError::BuildFailed(_))));
    assert!(logs[0].message.starts_with("Build failed"), "{logs:#?}");
    assert!(logs[0].message.contains("compiling"), "{logs:#?}");
}

#[tokio::test]
async fn users_stay_on_their_version_until_they_update() {
    let h = harness().await;
    let dir = fresh_dir();
    let plugins = service(&h, dir.clone(), PluginConfig::default());
    plugins
        .install_from_source(h.user, hello_source("0.1.0"))
        .await
        .unwrap();
    plugins.enable(h.user, "hello").await.unwrap();

    plugins
        .install_from_source(h.user, hello_source("0.2.0"))
        .await
        .unwrap();
    plugins.enable(h.stranger, "hello").await.unwrap();
    let mine = plugins.list(h.user, false).await.unwrap();

    assert_eq!(mine[0].info.version.to_string(), "0.1.0");
    assert_eq!(mine[0].latest.as_ref().unwrap().to_string(), "0.2.0");
    assert_eq!(
        h.store.list_user_plugins(h.stranger).await.unwrap()[0].version,
        "0.2.0"
    );

    plugins.update(h.user, "hello", None).await.unwrap();

    assert_eq!(
        h.store.list_user_plugins(h.user).await.unwrap()[0].version,
        "0.2.0"
    );
    assert!(!dir.join("hello@0.1.0").exists(), "no one is on it anymore");
}

#[tokio::test]
async fn a_prebuilt_plugin_installs_without_building() {
    let h = harness().await;
    let dir = fresh_dir();
    let plugins = service(&h, dir.clone(), PluginConfig::default());
    // An installed plugin is itself a pre-built one.
    let built = installed_dir().await.join("hello@0.1.0");

    let report = plugins.install_prebuilt(h.user, built).await.unwrap();

    assert_eq!(report.handle, "hello");
    assert!(report.log.is_empty());
    assert!(dir.join("hello@0.1.0/frontend/inspector.html").is_file());
}

/// A zip holding `files`, each with its contents.
fn zipped(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    use std::io::Write;

    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, contents) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(contents).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[tokio::test]
async fn an_unbuilt_zip_needs_the_build_permission() {
    let h = harness().await;
    let plugins = service(&h, fresh_dir(), PluginConfig::default());
    let zip = zipped(&[(
        "hello/manifest.toml",
        std::fs::read(fixture("hello/manifest.toml")).unwrap(),
    )]);

    let result = plugins.install_zip(h.user, zip, false).await.err();

    assert!(
        matches!(result, Some(PluginError::BuildForbidden(_))),
        "{result:?}"
    );
}

#[tokio::test]
async fn an_unbuilt_zip_is_built() {
    let h = harness().await;
    let dir = fresh_dir();
    let plugins = service(&h, dir.clone(), PluginConfig::default());
    let wasm = fixture("hello/target/wasm32-wasip2/release/hello.wasm");
    let manifest = format!(
        r#"
        [plugin]
        name = "Hello"
        handle = "hello"
        description = ""
        author = "Lorealm"
        version = "0.4.0"
        api = "0.4.0"
        permissions = ["prompt:write", "chat:read", "chat:write", "tools:write", "persona:read", "data:persist"]

        [build]
        backend = ["cp", "{}", "plugin.wasm"]
        "#,
        wasm.display()
    );
    let zip = zipped(&[("hello/manifest.toml", manifest.into_bytes())]);

    let report = plugins.install_zip(h.user, zip, true).await.unwrap();

    assert!(report.log.contains("$ cp"), "{}", report.log);
    assert!(dir.join("hello@0.4.0/backend.wasm").is_file());
}

#[tokio::test]
async fn a_prebuilt_plugin_cannot_reach_outside_itself() {
    let h = harness().await;
    let plugins = service(&h, fresh_dir(), PluginConfig::default());

    // Its backend is an absolute path into the fixtures.
    let result = plugins
        .install_prebuilt(h.user, hello_source("0.1.0"))
        .await
        .err();

    assert!(
        matches!(&result, Some(PluginError::InvalidSource(r)) if r.contains("outside the plugin")),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_folder_is_built_only_if_it_has_build_commands() {
    let h = harness().await;
    let dir = fresh_dir();
    let plugins = service(&h, dir.clone(), PluginConfig::default());
    let source = fixture("hello").to_string_lossy().into_owned();
    let built = installed_dir().await.join("hello@0.1.0");

    let refused = plugins.install(h.user, &source, false).await.err();
    let report = plugins
        .install(h.user, &built.to_string_lossy(), false)
        .await
        .unwrap();

    assert!(matches!(refused, Some(PluginError::BuildForbidden(_))));
    assert!(report.log.is_empty(), "not built: {}", report.log);
    assert!(dir.join("hello@0.1.0/backend.wasm").is_file());
}

#[tokio::test]
async fn a_zipped_plugin_installs_from_its_folder() {
    use std::io::Write;

    let h = harness().await;
    let dir = fresh_dir();
    let plugins = service(&h, dir.clone(), PluginConfig::default());
    let built = installed_dir().await.join("hello@0.1.0");
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for file in ["manifest.toml", "backend.wasm", "frontend/inspector.html"] {
        zip.start_file(format!("hello/{file}"), options).unwrap();
        zip.write_all(&std::fs::read(built.join(file)).unwrap())
            .unwrap();
    }
    zip.start_file("../escaped", options).unwrap();
    let zip = zip.finish().unwrap().into_inner();

    let report = plugins.install_zip(h.user, zip, false).await.unwrap();

    assert_eq!(report.handle, "hello");
    assert!(dir.join("hello@0.1.0/frontend/inspector.html").is_file());
    assert!(!dir.parent().unwrap().join("escaped").exists());
}

#[tokio::test]
async fn a_git_repository_is_cloned_and_built() {
    let h = harness().await;
    let dir = fresh_dir();
    let plugins = service(&h, dir.clone(), PluginConfig::default());
    let repo = fresh_dir();
    let wasm = fixture("hello/target/wasm32-wasip2/release/hello.wasm");
    std::fs::write(
        repo.join("manifest.toml"),
        format!(
            r#"
            [plugin]
            name = "Hello"
            handle = "hello"
            description = ""
            author = "Lorealm"
            version = "0.3.0"
            api = "0.4.0"
            permissions = ["prompt:write", "chat:read", "chat:write", "tools:write", "persona:read", "data:persist"]

            [build]
            backend = ["cp", "{}", "plugin.wasm"]
            "#,
            wasm.display()
        ),
    )
    .unwrap();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(["-c", "user.name=Lorealm", "-c", "user.email=test@lorealm"])
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap()
            .status;
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "--initial-branch", "release"]);
    git(&["add", "."]);
    git(&["commit", "-m", "init"]);

    let report = plugins
        .install_git(h.user, &repo.to_string_lossy(), Some("release"))
        .await
        .unwrap();

    assert_eq!(report.version, "0.3.0");
    assert!(report.log.contains("$ git clone"), "{}", report.log);
    assert!(dir.join("hello@0.3.0/backend.wasm").is_file());
}

/// A plugin folder whose build copies the built `hello` into place, with
/// `readme` as its README.
fn hello_dev(readme: &str) -> PathBuf {
    let dir = fresh_dir();
    let wasm = fixture("hello/target/wasm32-wasip2/release/hello.wasm");
    let manifest = format!(
        r#"
        [plugin]
        name = "Hello"
        handle = "hello"
        description = ""
        author = "Lorealm"
        version = "0.1.0"
        api = "0.4.0"
        permissions = ["prompt:write", "chat:read", "chat:write", "tools:write", "persona:read", "data:persist"]

        [build]
        backend = ["cp", "{}", "plugin.wasm"]
        "#,
        wasm.display()
    );
    std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
    std::fs::write(dir.join("README.md"), readme).unwrap();
    dir
}

#[tokio::test]
async fn a_development_plugin_reloads_from_its_folder() {
    let h = harness().await;
    let dir = fresh_dir();
    let plugins = service(&h, dir.clone(), PluginConfig::default());
    let source = hello_dev("first");
    plugins
        .install_dev(h.user, &source.to_string_lossy())
        .await
        .unwrap();
    plugins.enable(h.user, "hello").await.unwrap();
    plugins.prompt_build(h.user, None, prompt()).await;

    std::fs::write(source.join("README.md"), "second").unwrap();
    let report = plugins.reload(h.user, "hello").await.unwrap();
    let logs = plugins.logs(h.user, "hello").await.unwrap();
    let listed = plugins.list(h.user, false).await.unwrap();

    assert!(report.log.contains("$ cp"), "{}", report.log);
    assert_eq!(plugins.readme(h.user, "hello").await.unwrap(), "second");
    assert!(
        logged(
            &logs,
            PluginLogSource::Guest,
            PluginLogLevel::Info,
            "shutting down"
        ),
        "the running copy was unloaded: {logs:#?}"
    );
    assert!(listed[0].dev);
}

#[tokio::test]
async fn only_development_plugins_reload() {
    let h = harness().await;
    let plugins = service(&h, fresh_dir(), PluginConfig::default());
    plugins
        .install_from_source(h.user, hello_dev("readme"))
        .await
        .unwrap();

    let result = plugins.reload(h.user, "hello").await.err();

    assert!(
        matches!(result, Some(PluginError::NotInDevelopment(_))),
        "{result:?}"
    );
}

#[tokio::test]
async fn an_update_that_breaks_a_dependent_is_refused() {
    let h = harness().await;
    let plugins = service(&h, fresh_dir(), PluginConfig::default());
    plugins
        .install_from_source(h.user, fixture("hello"))
        .await
        .unwrap();
    plugins
        .install_from_source(h.user, fixture("hello_addon"))
        .await
        .unwrap();
    plugins.enable(h.user, "hello").await.unwrap();
    plugins.enable(h.user, "hello_addon").await.unwrap();
    plugins
        .install_from_source(h.user, hello_source("0.2.0"))
        .await
        .unwrap();

    let result = plugins.update(h.user, "hello", None).await;

    assert!(
        matches!(&result, Err(PluginError::CannotUpdate(_, reason)) if reason.starts_with("`hello_addon` requires `hello` ^0.1")),
        "{result:?}"
    );
}

#[tokio::test]
async fn uninstalling_keeps_versions_users_are_on() {
    let h = harness().await;
    let dir = fresh_dir();
    let plugins = service(&h, dir.clone(), PluginConfig::default());
    plugins
        .install_from_source(h.user, hello_source("0.1.0"))
        .await
        .unwrap();
    plugins.enable(h.user, "hello").await.unwrap();

    plugins.uninstall("hello").await.unwrap();
    let kept = dir.join("hello@0.1.0").exists();
    let theirs = plugins.enable(h.stranger, "hello").await;
    let out = plugins.prompt_build(h.user, None, prompt()).await;
    plugins.disable(h.user, "hello").await.unwrap();

    assert!(kept);
    assert!(matches!(theirs, Err(PluginError::NotFound(_))));
    assert_eq!(out.len(), 2, "still runs for the user on it");
    assert!(!dir.join("hello@0.1.0").exists());
}

#[tokio::test]
async fn an_installed_plugin_serves_its_readme() {
    let h = harness().await;

    let readme = h.plugins.readme(h.user, "hello").await.unwrap();
    let none = h.plugins.readme(h.user, "hello_addon").await;

    assert!(readme.starts_with("# Hello"), "{readme}");
    assert!(matches!(none, Err(PluginError::NotFound(_))));
}

#[tokio::test]
async fn settings_are_checked_and_saved() {
    let h = harness().await;
    let values = |v: serde_json::Value| v.as_object().unwrap().clone();
    let save = |v: serde_json::Value| h.plugins.save_settings(h.user, "hello", values(v));

    // Key types come from enabled plugins.
    let early = h
        .connection
        .create_secret(h.user, "elevenlabs".into(), "Mine".into(), "sk".into(), &[])
        .await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    let key_types = h.plugins.key_types(h.user).await.unwrap();
    let key = h
        .connection
        .create_secret(
            h.user,
            "elevenlabs".into(),
            "Mine".into(),
            "sk".into(),
            &key_types,
        )
        .await
        .unwrap();
    let theirs = h
        .connection
        .create_secret(
            h.stranger,
            "elevenlabs".into(),
            "Theirs".into(),
            "sk".into(),
            &key_types,
        )
        .await
        .unwrap();

    let blank = h.plugins.settings(h.user, "hello").await.unwrap();
    let wrong_type = save(serde_json::json!({ "greeting": 1, "key": key.id })).await;
    let wrong_key = save(serde_json::json!({ "greeting": "hi", "key": theirs.id })).await;
    save(serde_json::json!({ "greeting": "hi", "key": key.id }))
        .await
        .unwrap();
    let saved = h.plugins.settings(h.user, "hello").await.unwrap();
    let none = h.plugins.settings(h.user, "hello_addon").await.unwrap();

    assert!(early.is_err());
    assert_eq!(key_types, ["elevenlabs"]);
    assert_eq!(blank.inputs.len(), 3);
    assert!(matches!(
        wrong_type,
        Err(PluginError::InvalidSettings(_, _))
    ));
    assert!(
        matches!(&wrong_key, Err(PluginError::InvalidSettings(_, r)) if r.contains("pick one of your elevenlabs keys")),
        "{wrong_key:?}"
    );
    assert_eq!(
        serde_json::Value::Object(saved.values),
        serde_json::json!({ "greeting": "hi", "excited": false, "key": key.id })
    );
    assert!(none.inputs.is_empty());
}

#[tokio::test]
async fn a_plugin_reads_its_settings() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    let key_types = h.plugins.key_types(h.user).await.unwrap();
    let key = h
        .connection
        .create_secret(
            h.user,
            "elevenlabs".into(),
            "Mine".into(),
            "sk".into(),
            &key_types,
        )
        .await
        .unwrap();
    let read = || {
        h.plugins.call_frontend(
            h.user,
            "hello",
            "settings".into(),
            serde_json::json!({}),
            None,
            None,
            false,
        )
    };

    let unset = read().await;
    let logs = h.plugins.logs(h.user, "hello").await.unwrap();
    h.plugins
        .save_settings(
            h.user,
            "hello",
            serde_json::json!({ "greeting": "hi", "key": key.id })
                .as_object()
                .unwrap()
                .clone(),
        )
        .await
        .unwrap();
    let set = read().await.unwrap();

    assert!(matches!(unset, Err(PluginError::CallFailed(_, _))));
    assert!(
        logged(
            &logs,
            PluginLogSource::Host,
            PluginLogLevel::Warn,
            "Couldn't read your settings: missing required input: greeting"
        ),
        "{logs:#?}"
    );
    assert_eq!(
        set,
        serde_json::json!({ "greeting": "hi", "excited": false, "key": key.id })
    );
}

#[tokio::test]
async fn a_plugin_fetches_with_the_users_key() {
    // Answers with the header named in the path.
    let echo = axum::Router::new().route(
        "/{header}",
        axum::routing::get(
            |axum::extract::Path(header): axum::extract::Path<String>,
             headers: axum::http::HeaderMap| async move {
                headers
                    .get(header)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_owned()
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:38417")
        .await
        .unwrap();
    tokio::spawn(async move { axum::serve(listener, echo).await.unwrap() });

    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    let key_types = h.plugins.key_types(h.user).await.unwrap();
    let key = h
        .connection
        .create_secret(
            h.user,
            "elevenlabs".into(),
            "Mine".into(),
            "sk-test".into(),
            &key_types,
        )
        .await
        .unwrap();
    h.plugins
        .save_settings(
            h.user,
            "hello",
            serde_json::json!({ "greeting": "hi", "key": key.id })
                .as_object()
                .unwrap()
                .clone(),
        )
        .await
        .unwrap();
    let fetch = |authorization: &str| {
        let args = serde_json::json!({
            "url": "http://127.0.0.1:38417/authorization",
            "headers": { "authorization": authorization },
        });
        h.plugins
            .call_frontend(h.user, "hello", "fetch".into(), args, None, None, false)
    };

    let with_key = fetch("Bearer {secret:key}").await.unwrap();
    let not_a_key = fetch("Bearer {secret:greeting}").await;
    let plain = fetch("Bearer nothing").await.unwrap();
    let agent = h
        .plugins
        .call_frontend(
            h.user,
            "hello",
            "fetch".into(),
            serde_json::json!({ "url": "http://127.0.0.1:38417/user-agent" }),
            None,
            None,
            false,
        )
        .await
        .unwrap();

    assert_eq!(with_key, serde_json::json!("Bearer sk-test"));
    assert!(matches!(not_a_key, Err(PluginError::CallFailed(_, _))));
    assert_eq!(plain, serde_json::json!("Bearer nothing"));
    assert_eq!(
        agent,
        serde_json::json!(format!(
            "Lorealm/{} (plugin hello@0.1.0)",
            env!("CARGO_PKG_VERSION")
        ))
    );
}

/// Has `hello_addon` emit `hello_addon.ping` with `payload`.
async fn ping(h: &Harness, payload: serde_json::Value) {
    h.plugins
        .call_frontend(
            h.user,
            "hello_addon",
            "emit".into(),
            serde_json::json!({"topic": "hello_addon.ping", "payload": payload}),
            None,
            None,
            false,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn an_emitted_event_reaches_other_plugins() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();

    ping(&h, serde_json::json!("hi")).await;
    let received = h
        .plugins
        .call_frontend(
            h.user,
            "hello",
            "event".into(),
            serde_json::json!({}),
            None,
            None,
            false,
        )
        .await
        .unwrap();

    assert_eq!(received, serde_json::json!(r#"hello_addon.ping "hi""#));
}

#[tokio::test]
async fn a_chain_of_events_stops() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();

    ping(&h, serde_json::json!("echo")).await;
    let logs = h.plugins.logs(h.user, "hello_addon").await.unwrap();

    use PluginLogLevel::Warn;
    use PluginLogSource::Host;
    assert!(
        logged(&logs, Host, Warn, "a chain of events stops"),
        "{logs:#?}"
    );
}

/// Has `caller` call `function` with `args`, from its frontend.
async fn call_function(
    h: &Harness,
    caller: &str,
    function: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, PluginError> {
    h.plugins
        .call_frontend(
            h.user,
            caller,
            "call".into(),
            serde_json::json!({"function": function, "args": args}),
            None,
            None,
            false,
        )
        .await
}

/// The message of a failed call.
fn failure(result: Result<serde_json::Value, PluginError>) -> String {
    match result {
        Err(PluginError::CallFailed(_, message)) => message,
        other => panic!("expected a failed call, got {other:?}"),
    }
}

#[tokio::test]
async fn a_plugin_calls_another_plugins_function() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();

    let from_addon = call_function(
        &h,
        "hello_addon",
        "hello.greet",
        serde_json::json!({"name": "Ada"}),
    )
    .await
    .unwrap();
    let from_hello = call_function(
        &h,
        "hello",
        "hello_addon.greet",
        serde_json::json!({"name": "Bo"}),
    )
    .await
    .unwrap();

    assert_eq!(
        from_addon,
        serde_json::json!("Hello, Ada! (from hello_addon)")
    );
    assert_eq!(from_hello, serde_json::json!("Hello, Bo! (from hello)"));
}

#[tokio::test]
async fn a_function_error_reaches_the_caller() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();

    let failed = call_function(&h, "hello_addon", "hello.fail", serde_json::json!({})).await;

    assert!(failure(failed).contains("failed on purpose"));
}

#[tokio::test]
async fn a_function_of_a_plugin_that_is_not_loaded_fails() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();

    let failed = call_function(&h, "hello", "hello_addon.greet", serde_json::json!({})).await;

    assert!(failure(failed).contains("not loaded"));
}

#[tokio::test]
async fn a_call_back_into_a_running_plugin_is_refused() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();

    // `hello_addon` calls `hello`, which calls `hello_addon` back.
    let looped = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        call_function(
            &h,
            "hello_addon",
            "hello.call",
            serde_json::json!({"function": "hello_addon.greet", "args": {}}),
        ),
    )
    .await
    .expect("a loop of calls deadlocked");
    let after = call_function(&h, "hello_addon", "hello.greet", serde_json::json!({})).await;

    assert!(failure(looped).contains("already running"));
    assert!(after.is_ok(), "{after:?}");
}

#[tokio::test]
async fn events_a_called_function_emits_are_delivered() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();

    call_function(
        &h,
        "hello",
        "hello_addon.emit",
        serde_json::json!({"topic": "hello_addon.ping", "payload": "hi"}),
    )
    .await
    .unwrap();
    let received = h
        .plugins
        .call_frontend(
            h.user,
            "hello",
            "event".into(),
            serde_json::json!({}),
            None,
            None,
            false,
        )
        .await
        .unwrap();

    assert_eq!(received, serde_json::json!(r#"hello_addon.ping "hi""#));
}

#[tokio::test]
async fn a_crash_in_a_called_function_stops_only_that_plugin() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();

    let crashed = call_function(&h, "hello_addon", "hello.crash", serde_json::json!({})).await;
    let provider = h
        .plugins
        .call_frontend(
            h.user,
            "hello",
            "greet".into(),
            serde_json::json!({}),
            None,
            None,
            false,
        )
        .await;
    let caller = h
        .plugins
        .call_frontend(
            h.user,
            "hello_addon",
            "greet".into(),
            serde_json::json!({}),
            None,
            None,
            false,
        )
        .await;
    let logs = h.plugins.logs(h.user, "hello").await.unwrap();

    assert!(crashed.is_err());
    assert!(matches!(provider, Err(PluginError::NotFound(_))));
    assert!(caller.is_ok(), "{caller:?}");
    assert!(logs[0].message.starts_with("Plugin stopped"), "{logs:#?}");
}

#[tokio::test]
async fn after_generate_reaches_enabled_plugins() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();

    h.plugins
        .after_generate(h.user, Snowflake(1), Snowflake(2), "Hi there".into())
        .await;
    let observed = h
        .plugins
        .call_frontend(
            h.user,
            "hello",
            "event".into(),
            serde_json::json!({}),
            None,
            None,
            false,
        )
        .await
        .unwrap();

    assert_eq!(observed, serde_json::json!("after-generate Hi there"));
}

#[tokio::test]
async fn message_finalize_runs_in_load_order() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();

    let content = h
        .plugins
        .message_finalize(h.user, Snowflake(1), "Hi there".into())
        .await;

    assert_eq!(content, "Hi there!!");
}

#[tokio::test]
async fn user_message_runs_in_load_order_until_refused() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();

    let changed = h
        .plugins
        .user_message(h.user, Snowflake(1), "Hi".into())
        .await;
    let denied = h
        .plugins
        .user_message(h.user, Snowflake(1), "deny me".into())
        .await;

    assert_eq!(changed.unwrap(), "Hi??");
    let refusal = denied.unwrap_err();
    assert_eq!(refusal.handle, "hello");
    assert_eq!(refusal.reason, "denied on purpose");
}

#[tokio::test]
async fn lorebook_activate_runs_in_load_order() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();
    let entry = |content: &str| lorealm_plugins::LorebookEntry {
        id: content.into(),
        content: content.into(),
        priority: 0,
    };

    let vocabulary = h.plugins.vocabulary(h.user).await.unwrap();
    let entries = vocabulary
        .lorebook_activate(None, "setting", vec![entry("dragons"), entry("drop me")])
        .await;

    let contents: Vec<_> = entries.iter().map(|e| e.content.as_str()).collect();
    assert_eq!(contents, ["dragons!!"]);
}

#[tokio::test]
async fn tool_call_runs_in_load_order_until_refused() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();
    let arguments = serde_json::json!({ "city": "Oslo" });

    let changed = h
        .plugins
        .tool_call(h.user, "weather", arguments.clone())
        .await;
    let denied = h.plugins.tool_call(h.user, "forbidden", arguments).await;

    assert_eq!(
        changed.unwrap(),
        serde_json::json!({ "city": "Oslo", "seen": 2 })
    );
    let refusal = denied.unwrap_err();
    assert_eq!(refusal.handle, "hello");
    assert_eq!(refusal.reason, "denied on purpose");
}

#[tokio::test]
async fn tool_result_runs_in_load_order() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();
    let arguments = serde_json::json!({ "city": "Oslo" });

    let value = h
        .plugins
        .tool_result(
            h.user,
            "weather",
            &arguments,
            Ok(serde_json::json!({ "temp": 3 })),
        )
        .await;
    let error = h
        .plugins
        .tool_result(h.user, "weather", &arguments, Err("boom".into()))
        .await;

    assert_eq!(value, Ok(serde_json::json!({ "temp": 3, "checked": 2 })));
    assert_eq!(error, Err("boom!!".into()));
}

#[tokio::test]
async fn turn_hooks_reach_enabled_plugins() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    let last_event = async || {
        h.plugins
            .call_frontend(
                h.user,
                "hello",
                "event".into(),
                serde_json::json!({}),
                None,
                None,
                false,
            )
            .await
            .unwrap()
    };

    h.plugins
        .turn_start(h.user, Snowflake(1), "narrator".into())
        .await;
    let started = last_event().await;
    h.plugins
        .turn_end(
            h.user,
            Snowflake(1),
            "narrator".into(),
            Snowflake(2),
            "Night falls.".into(),
        )
        .await;
    let ended = last_event().await;

    assert_eq!(started, serde_json::json!("turn-start narrator"));
    assert_eq!(ended, serde_json::json!("turn-end narrator Night falls."));
}

#[tokio::test]
async fn loading_upgrades_data_from_the_version_that_last_ran() {
    let h = harness().await;
    let plugins = service(&h, fresh_dir(), PluginConfig::default());
    plugins
        .install_from_source(h.user, hello_source("0.1.0"))
        .await
        .unwrap();
    plugins.enable(h.user, "hello").await.unwrap();
    plugins.prompt_build(h.user, None, prompt()).await;
    plugins
        .install_from_source(h.user, hello_source("0.2.0"))
        .await
        .unwrap();

    plugins.update(h.user, "hello", None).await.unwrap();
    plugins.prompt_build(h.user, None, prompt()).await;
    plugins.disable(h.user, "hello").await.unwrap();
    plugins.enable(h.user, "hello").await.unwrap();
    plugins.prompt_build(h.user, None, prompt()).await;
    let logs = plugins.logs(h.user, "hello").await.unwrap();

    use PluginLogLevel::Info;
    use PluginLogSource::Guest;
    assert!(
        logged(&logs, Guest, Info, "upgraded from nothing"),
        "{logs:#?}"
    );
    assert!(
        logged(&logs, Guest, Info, "upgraded from 0.1.0"),
        "{logs:#?}"
    );
    let upgrades = logs
        .iter()
        .filter(|l| l.message.starts_with("upgraded"))
        .count();
    assert_eq!(upgrades, 2, "only when the version changes: {logs:#?}");
}

#[tokio::test]
async fn a_failed_upgrade_keeps_the_plugin_unloaded() {
    let h = harness().await;
    let plugins = service(&h, fresh_dir(), PluginConfig::default());
    plugins
        .install_from_source(h.user, hello_source("0.0.0"))
        .await
        .unwrap();
    plugins.enable(h.user, "hello").await.unwrap();
    plugins.prompt_build(h.user, None, prompt()).await;
    plugins
        .install_from_source(h.user, hello_source("0.1.0"))
        .await
        .unwrap();

    plugins.update(h.user, "hello", None).await.unwrap();
    let out = plugins.prompt_build(h.user, None, prompt()).await;
    let logs = plugins.logs(h.user, "hello").await.unwrap();

    assert_eq!(out.len(), 1, "not loaded");
    assert!(
        logged(
            &logs,
            PluginLogSource::Host,
            PluginLogLevel::Error,
            "upgrading your data failed"
        ),
        "{logs:#?}"
    );
}

#[tokio::test]
async fn unloading_shuts_plugins_down() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.prompt_build(h.user, None, prompt()).await;

    h.plugins.disable(h.user, "hello").await.unwrap();
    let logs = h.plugins.logs(h.user, "hello").await.unwrap();

    assert!(
        logged(
            &logs,
            PluginLogSource::Guest,
            PluginLogLevel::Info,
            "shutting down"
        ),
        "{logs:#?}"
    );
}

#[tokio::test]
async fn saving_settings_tells_a_loaded_plugin() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.prompt_build(h.user, None, prompt()).await;
    let values = serde_json::json!({ "greeting": "hi", "key": null });

    h.plugins
        .save_settings(h.user, "hello", values.as_object().unwrap().clone())
        .await
        .unwrap();
    // Delivered in the background.
    let mut told = false;
    for _ in 0..50 {
        let logs = h.plugins.logs(h.user, "hello").await.unwrap();
        told = logged(
            &logs,
            PluginLogSource::Guest,
            PluginLogLevel::Info,
            "settings changed",
        );
        if told {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    assert!(told);
}

#[tokio::test]
async fn plugins_shut_down_in_reverse_load_order() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();
    h.plugins.prompt_build(h.user, None, prompt()).await;

    h.plugins.disable(h.user, "hello_addon").await.unwrap();
    let addon = h.plugins.logs(h.user, "hello_addon").await.unwrap();
    let hello = h.plugins.logs(h.user, "hello").await.unwrap();

    let shut_down_at = |logs: &[PluginLog]| {
        logs.iter()
            .find(|l| l.message == "shutting down")
            .map(|l| l.id)
            .unwrap()
    };
    assert!(shut_down_at(&addon) < shut_down_at(&hello));
}

/// A conversation of `owner`'s, with `contents` said in turn.
async fn chat(h: &Harness, owner: Snowflake, contents: &[&str]) -> (Snowflake, Vec<Snowflake>) {
    let now = chrono::Utc::now();
    let convo = lorealm_storage::models::Conversation {
        id: h.snow.generate(),
        user_id: owner,
        character_id: Some(h.snow.generate()),
        char_version_id: Some(h.snow.generate()),
        realm_id: None,
        active_leaf_id: None,
        title: None,
        author_note: String::new(),
        created_at: now,
        updated_at: now,
    };
    h.store.create_conversation(&convo).await.unwrap();

    let mut ids = Vec::new();
    let mut parent = None;
    for (i, content) in contents.iter().enumerate() {
        let message = lorealm_storage::models::ConversationMessage {
            id: h.snow.generate(),
            conversation_id: convo.id,
            parent,
            role: match i % 2 {
                0 => lorealm_storage::models::ChatRole::User,
                _ => lorealm_storage::models::ChatRole::Assistant,
            },
            content: (*content).into(),
            order: i as i32,
            metadata: serde_json::json!({}),
            created_at: now,
            updated_at: now,
        };
        h.store.append_and_advance(&message).await.unwrap();
        parent = Some(message.id);
        ids.push(message.id);
    }
    (convo.id, ids)
}

#[tokio::test]
async fn a_plugin_reads_the_branch_of_a_conversation() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    let (convo, ids) = chat(&h, h.user, &["hi", "hello"]).await;

    let read = |args: serde_json::Value| {
        h.plugins.call_frontend(
            h.user,
            "hello",
            "messages".into(),
            args,
            Some(convo),
            None,
            false,
        )
    };
    let all = read(serde_json::json!({})).await.unwrap();
    let latest = read(serde_json::json!({ "latest": 1 })).await.unwrap();

    assert_eq!(
        all,
        serde_json::json!(format!(
            "{}:Role::User:hi\n{}:Role::Assistant:hello",
            ids[0], ids[1]
        ))
    );
    assert_eq!(
        latest,
        serde_json::json!(format!("{}:Role::Assistant:hello", ids[1]))
    );
}

#[tokio::test]
async fn a_plugin_cannot_read_another_users_conversation() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    let (theirs, _) = chat(&h, h.stranger, &["secret"]).await;

    let result = h
        .plugins
        .call_frontend(
            h.user,
            "hello",
            "messages".into(),
            serde_json::json!({}),
            Some(theirs),
            None,
            false,
        )
        .await;

    assert!(
        matches!(&result, Err(PluginError::CallFailed(_, reason)) if reason.contains("no such conversation")),
        "{result:?}"
    );
}

/// Answers `generate` with a fixed reply, recording the profiles it was
/// asked for.
struct StubGenerator {
    reply: String,
    profiles: std::sync::Mutex<Vec<Snowflake>>,
    /// Waits to be cancelled instead of answering.
    hang: bool,
    /// The slots conversations hold, as the chat service keeps them.
    slots: Arc<dashmap::DashMap<Snowflake, tokio_util::sync::CancellationToken>>,
}

impl StubGenerator {
    fn new(reply: &str) -> Arc<Self> {
        Self::build(reply, false)
    }

    /// One that never answers until it is cancelled.
    fn hanging() -> Arc<Self> {
        Self::build("", true)
    }

    fn build(reply: &str, hang: bool) -> Arc<Self> {
        Arc::new(Self {
            reply: reply.into(),
            profiles: std::sync::Mutex::new(Vec::new()),
            hang,
            slots: Arc::new(dashmap::DashMap::new()),
        })
    }

    /// Cancels whatever holds `conversation`'s slot, as the cancel endpoint
    /// does.
    fn cancel(&self, conversation: Snowflake) -> bool {
        match self.slots.get(&conversation) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }
}

#[async_trait::async_trait]
impl Generation for StubGenerator {
    fn begin_cancel(
        &self,
        _conversation_id: Snowflake,
    ) -> (tokio_util::sync::CancellationToken, CancelGuard) {
        unimplemented!("a plugin's `generate` never cancels")
    }

    fn try_begin_cancel(
        &self,
        conversation_id: Snowflake,
    ) -> Option<(tokio_util::sync::CancellationToken, CancelGuard)> {
        let token = tokio_util::sync::CancellationToken::new();
        match self.slots.entry(conversation_id) {
            dashmap::Entry::Occupied(_) => None,
            dashmap::Entry::Vacant(slot) => {
                slot.insert(token.clone());
                Some((
                    token,
                    CancelGuard {
                        map: Arc::clone(&self.slots),
                        key: conversation_id,
                    },
                ))
            }
        }
    }

    async fn complete(
        &self,
        _owner: Snowflake,
        profile_id: Snowflake,
        _prompt: Vec<PromptMessage>,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Result<String, crate::errors::ChatError> {
        self.profiles.lock().unwrap().push(profile_id);
        if self.hang {
            cancel.cancelled().await;
        }
        Ok(self.reply.clone())
    }

    async fn complete_with_context(
        &self,
        _owner: Snowflake,
        _conversation_id: Snowflake,
        _ask: String,
        _profile_id: Snowflake,
        _cancel: tokio_util::sync::CancellationToken,
    ) -> Result<String, crate::errors::ChatError> {
        unimplemented!("a plugin's `generate` sends its own messages")
    }
}

#[tokio::test]
async fn generate_answers_through_the_users_profiles() {
    let h = harness().await;
    let generator = StubGenerator::new("three coins");
    h.plugins
        .set_generation(Arc::downgrade(&generator) as std::sync::Weak<dyn Generation>);
    let active = h.profile(h.user, "active").await;
    let cheap = h.profile(h.user, "cheap").await;
    h.store
        .set_active_profile(h.user, Some(active))
        .await
        .unwrap();
    h.plugins.enable(h.user, "hello").await.unwrap();

    let ask = |args: serde_json::Value| {
        h.plugins
            .call_frontend(h.user, "hello", "generate".into(), args, None, None, false)
    };
    let default = ask(serde_json::json!({ "ask": "What is in the chest?" }))
        .await
        .unwrap();
    ask(serde_json::json!({ "ask": "again", "profile": cheap.to_string() }))
        .await
        .unwrap();

    assert_eq!(default, serde_json::json!("three coins (None/None/false)"));
    assert_eq!(*generator.profiles.lock().unwrap(), [active, cheap]);
}

/// Through the real chat service, which must not wait on the plugins of the
/// user whose plugin is asking.
#[tokio::test]
async fn generate_reaches_a_real_endpoint() {
    let sse = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"three \"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"coins\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n"
    );
    let endpoint = axum::Router::new().route(
        "/v1/chat/completions",
        axum::routing::post(move || async move {
            (
                [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                sse,
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, endpoint).await.unwrap() });

    let h = Harness::with_plugins(installed_dir().await).await;
    let profile = lorealm_storage::models::ConnectionProfile {
        id: h.snow.generate(),
        user_id: h.user,
        secret_id: None,
        name: "local".into(),
        provider: "openai".into(),
        model: Some("stub".into()),
        token_budget: 4096,
        common_params: serde_json::json!({}),
        provider_params: serde_json::json!({ "base_url": base_url }),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    h.store.save_profile(&profile).await.unwrap();
    h.store
        .set_active_profile(h.user, Some(profile.id))
        .await
        .unwrap();
    h.plugins.enable(h.user, "hello").await.unwrap();

    let answer = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        generate_in(&h, "hello", None, false),
    )
    .await
    .expect("generate waited on the plugin that called it")
    .unwrap();

    assert_eq!(answer, serde_json::json!("three coins (None/None/false)"));
}

/// The Anthropic arm of the dispatch, with the key from a stored secret.
#[tokio::test]
async fn generate_reaches_anthropic_with_the_stored_key() {
    let sse = concat!(
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"three coins\"}}\n\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n",
    );
    let keys: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let seen = Arc::clone(&keys);
    let endpoint = axum::Router::new().route(
        "/v1/messages",
        axum::routing::post(move |headers: axum::http::HeaderMap| async move {
            let key = headers["x-api-key"].to_str().unwrap().to_string();
            seen.lock().unwrap().push(key);
            (
                [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                sse,
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, endpoint).await.unwrap() });

    let h = Harness::with_plugins(installed_dir().await).await;
    let secret = h
        .connection
        .create_secret(
            h.user,
            "anthropic".into(),
            "main".into(),
            "sk-test".into(),
            &[],
        )
        .await
        .unwrap();
    let profile = h
        .connection
        .create_profile(
            h.user,
            crate::services::connection::ProfileInput {
                secret_id: Some(secret.id),
                name: "claude".into(),
                model: Some("claude-opus-5".into()),
                token_budget: 4096,
                provider: "anthropic".into(),
                common_params: serde_json::json!({}),
                provider_params: serde_json::json!({ "base_url": base_url }),
            },
        )
        .await
        .unwrap();
    h.store
        .set_active_profile(h.user, Some(profile.id))
        .await
        .unwrap();
    h.plugins.enable(h.user, "hello").await.unwrap();

    let answer = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        generate_in(&h, "hello", None, false),
    )
    .await
    .expect("generate waited on the plugin that called it")
    .unwrap();

    assert_eq!(answer, serde_json::json!("three coins (None/None/false)"));
    assert_eq!(*keys.lock().unwrap(), ["sk-test"]);
}

#[tokio::test]
async fn generating_needs_the_permission() {
    let h = harness().await;
    let generator = StubGenerator::new("nope");
    h.plugins
        .set_generation(Arc::downgrade(&generator) as std::sync::Weak<dyn Generation>);
    h.plugins.enable(h.user, "no_data").await.unwrap();

    let result = h
        .plugins
        .call_frontend(
            h.user,
            "no_data",
            "generate".into(),
            serde_json::json!({ "ask": "anything" }),
            None,
            None,
            false,
        )
        .await;

    assert!(
        matches!(&result, Err(PluginError::CallFailed(_, reason)) if reason.contains("model:generate")),
        "{result:?}"
    );
    assert!(generator.profiles.lock().unwrap().is_empty());
}

#[tokio::test]
async fn prompt_build_is_told_which_conversation_it_is_for() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    let (convo, _) = chat(&h, h.user, &["hi"]).await;

    let out = h.plugins.prompt_build(h.user, Some(convo), prompt()).await;

    assert_eq!(
        out.last().unwrap().content,
        format!("in conversation {convo}")
    );
}

/// Asks `hello` to generate, as a slot that the user is or isn't waiting for.
async fn generate_in(
    h: &Harness,
    handle: &str,
    conversation: Option<Snowflake>,
    blocking: bool,
) -> Result<serde_json::Value, PluginError> {
    h.plugins
        .call_frontend(
            h.user,
            handle,
            "generate".into(),
            serde_json::json!({ "ask": "What is in the chest?" }),
            conversation,
            None,
            blocking,
        )
        .await
}

#[tokio::test]
async fn a_blocking_generate_is_stopped_by_the_cancel_endpoint() {
    let h = harness().await;
    let generator = StubGenerator::hanging();
    h.plugins
        .set_generation(Arc::downgrade(&generator) as std::sync::Weak<dyn Generation>);
    let profile = h.profile(h.user, "active").await;
    h.store
        .set_active_profile(h.user, Some(profile))
        .await
        .unwrap();
    h.plugins.enable(h.user, "hello").await.unwrap();
    let (convo, _) = chat(&h, h.user, &["hi"]).await;

    let plugins = Arc::clone(&h.plugins);
    let (user, slots) = (h.user, Arc::clone(&generator.slots));
    let call = tokio::spawn(async move {
        plugins
            .call_frontend(
                user,
                "hello",
                "generate".into(),
                serde_json::json!({ "ask": "slowly" }),
                Some(convo),
                None,
                true,
            )
            .await
    });
    // It holds the conversation's slot while it waits.
    while !slots.contains_key(&convo) {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert!(generator.cancel(convo));

    assert!(call.await.unwrap().is_ok());
    // The slot is given back once the call is over.
    assert!(!generator.slots.contains_key(&convo));
}

#[tokio::test]
async fn a_blocking_generate_is_refused_while_the_conversation_generates() {
    let h = harness().await;
    let generator = StubGenerator::new("three coins");
    h.plugins
        .set_generation(Arc::downgrade(&generator) as std::sync::Weak<dyn Generation>);
    let profile = h.profile(h.user, "active").await;
    h.store
        .set_active_profile(h.user, Some(profile))
        .await
        .unwrap();
    h.plugins.enable(h.user, "hello").await.unwrap();
    let (convo, _) = chat(&h, h.user, &["hi"]).await;
    // Something else is already generating there, such as a streaming reply.
    let _reply = generator.try_begin_cancel(convo).unwrap();

    let blocked = generate_in(&h, "hello", Some(convo), true).await;
    let parallel = generate_in(&h, "hello", Some(convo), false).await;
    let elsewhere = generate_in(&h, "hello", None, true).await;

    assert!(
        matches!(&blocked, Err(PluginError::CallFailed(_, reason)) if reason.contains("already generating")),
        "{blocked:?}"
    );
    // Background work doesn't queue behind the reply, and neither does a call
    // that isn't about a conversation at all.
    assert!(parallel.is_ok(), "{parallel:?}");
    assert!(elsewhere.is_ok(), "{elsewhere:?}");
}

#[tokio::test]
async fn generate_gives_up_after_the_configured_wait() {
    let mut h = Harness::new().await;
    h.plugins = service(
        &h,
        installed_dir().await,
        PluginConfig {
            generate_timeout: 1,
            ..Default::default()
        },
    );
    let generator = StubGenerator::hanging();
    h.plugins
        .set_generation(Arc::downgrade(&generator) as std::sync::Weak<dyn Generation>);
    let profile = h.profile(h.user, "active").await;
    h.store
        .set_active_profile(h.user, Some(profile))
        .await
        .unwrap();
    h.plugins.enable(h.user, "hello").await.unwrap();

    let result = generate_in(&h, "hello", None, false).await;

    assert!(
        matches!(&result, Err(PluginError::CallFailed(_, reason)) if reason.contains("within 1s")),
        "{result:?}"
    );
}

async fn hello_release() -> Vec<u8> {
    let built = installed_dir().await.join("hello@0.1.0");
    let mut files = vec![
        ("manifest.toml".to_owned(), built.join("manifest.toml")),
        ("backend.wasm".to_owned(), built.join("backend.wasm")),
    ];
    for entry in std::fs::read_dir(built.join("frontend")).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        files.push((format!("frontend/{name}"), entry.path()));
    }
    let files: Vec<(&str, Vec<u8>)> = files
        .iter()
        .map(|(name, path)| (name.as_str(), std::fs::read(path).unwrap()))
        .collect();
    zipped(&files)
}

async fn serve_index(zip: Vec<u8>, sha256: String, api: &str) -> String {
    use axum::routing::get;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let index = serde_json::json!({
        "schema": 1,
        "plugins": [{
            "handle": "hello",
            "repository": "https://github.com/lorealm/hello",
            "readme": "readme/hello.md",
            "versions": [{
                "version": "0.1.0",
                "api": api,
                "url": format!("{base}/hello.zip"),
                "sha256": sha256,
                "name": "Hello",
                "description": "Says hello.",
                "author": "Lorealm",
                "permissions": ["prompt:write"],
                "hosts": [],
                "slots": [],
            }],
        }],
    });
    let app = axum::Router::new()
        .route("/index.json", get(move || async move { index.to_string() }))
        .route("/readme/hello.md", get(|| async { "# Hello" }))
        .route("/hello.zip", get(move || async move { zip }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("{base}/index.json")
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;

    hex::encode(sha2::Sha256::digest(bytes))
}

fn with_indexes(indexes: Vec<String>) -> PluginConfig {
    PluginConfig {
        indexes,
        ..PluginConfig::default()
    }
}

#[tokio::test]
async fn a_listed_plugin_installs_from_its_pinned_release() {
    let h = harness().await;
    let dir = fresh_dir();
    let zip = hello_release().await;
    let index = serve_index(zip.clone(), sha256(&zip), "0.4.0").await;
    // An index that can't be read doesn't hide the ones that can.
    let dead = "http://127.0.0.1:1/index.json".to_owned();
    let plugins = service(&h, dir.clone(), with_indexes(vec![dead.clone(), index]));

    let before = plugins.marketplace().await;
    let readme = plugins.marketplace_readme("hello").await.unwrap();
    let report = plugins.install_listed(h.user, "hello", None).await.unwrap();
    let after = plugins.marketplace().await;

    assert_eq!(before.unavailable, vec![dead]);
    let listed = &before.plugins[0];
    assert_eq!(listed.handle, "hello");
    assert!(listed.has_readme && listed.versions[0].compatible);
    assert_eq!(listed.offered, Some(Version::new(0, 1, 0)));
    assert_eq!(listed.installed, None);
    assert_eq!(readme, "# Hello");
    assert_eq!(
        (report.handle.as_str(), report.version.as_str()),
        ("hello", "0.1.0")
    );
    assert!(dir.join("hello@0.1.0/backend.wasm").is_file());
    assert_eq!(after.plugins[0].installed, Some(Version::new(0, 1, 0)));
}

#[tokio::test]
async fn a_release_swapped_after_review_is_refused() {
    let h = harness().await;
    let dir = fresh_dir();
    let zip = hello_release().await;
    let index = serve_index(zip, "0".repeat(64), "0.4.0").await;
    let plugins = service(&h, dir.clone(), with_indexes(vec![index]));

    let result = plugins.install_listed(h.user, "hello", None).await.err();

    assert!(
        matches!(&result, Some(PluginError::InvalidSource(r)) if r.contains("sha256")),
        "{result:?}"
    );
    assert!(!dir.join("hello@0.1.0").exists());
}

#[tokio::test]
async fn a_version_for_another_plugin_api_is_listed_but_not_offered() {
    let h = harness().await;
    let zip = hello_release().await;
    let index = serve_index(zip.clone(), sha256(&zip), "0.0.9").await;
    let plugins = service(&h, fresh_dir(), with_indexes(vec![index]));
    let version = Version::new(0, 1, 0);

    let listed = plugins.marketplace().await;
    let newest = plugins.install_listed(h.user, "hello", None).await.err();
    let named = plugins
        .install_listed(h.user, "hello", Some(&version))
        .await;
    let unknown = plugins.install_listed(h.user, "nope", None).await.err();

    assert!(!listed.plugins[0].versions[0].compatible);
    assert_eq!(listed.plugins[0].offered, None);
    assert!(
        matches!(newest, Some(PluginError::InvalidSource(_))),
        "{newest:?}"
    );
    assert!(matches!(&named, Err(PluginError::InvalidSource(r)) if r.contains("plugin API 0.0.9")),);
    assert!(
        matches!(unknown, Some(PluginError::NotListed(_))),
        "{unknown:?}"
    );
}

#[tokio::test]
async fn a_zip_that_isnt_the_listed_plugin_is_refused() {
    let h = harness().await;
    let dir = fresh_dir();
    let plugins = service(&h, dir.clone(), PluginConfig::default());
    let expected = Some(("other".to_owned(), Version::new(0, 1, 0)));

    let result = plugins
        .install_zip_as(h.user, hello_release().await, false, expected)
        .await
        .err();

    assert!(
        matches!(&result, Some(PluginError::InvalidSource(r)) if r.contains("hello@0.1.0, not other@0.1.0")),
        "{result:?}"
    );
    assert!(!dir.join("hello@0.1.0").exists());
}

#[tokio::test]
async fn imports_go_to_the_plugin_for_their_host() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();

    let file = h
        .plugins
        .import(h.user, "https://chub.ai/characters/a")
        .await;
    let elsewhere = h.plugins.import(h.user, "https://example.org/a.png").await;

    assert_eq!(
        file.unwrap().unwrap(),
        b"imported https://chub.ai/characters/a"
    );
    assert!(elsewhere.is_none());
}

#[tokio::test]
async fn a_later_plugin_importing_from_the_same_host_is_warned() {
    let h = harness().await;
    h.plugins.enable(h.user, "hello").await.unwrap();
    h.plugins.enable(h.user, "hello_addon").await.unwrap();

    h.plugins.prompt_build(h.user, None, prompt()).await;
    let first = h.plugins.logs(h.user, "hello").await.unwrap();
    let later = h.plugins.logs(h.user, "hello_addon").await.unwrap();

    use PluginLogSource::Host;
    assert!(
        logged(
            &later,
            Host,
            PluginLogLevel::Warn,
            "`hello` already defines `chub.ai`"
        ),
        "{later:#?}"
    );
    assert!(!logged(&first, Host, PluginLogLevel::Warn, "chub.ai"));
}
