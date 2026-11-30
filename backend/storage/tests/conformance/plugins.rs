//! Per-user plugin state.

use lorealm_storage::Storage;
use lorealm_storage::models::*;
use serde_json::json;

use crate::support::*;

conformance!(
    plugins_keep_their_load_order,
    plugin_order_includes_disabled_plugins,
    plugin_data_settings_and_versions,
    plugin_logs_keep_the_newest_entries,
);

async fn handles(s: &dyn Storage, owner: Snowflake) -> Vec<String> {
    let plugins = s.list_user_plugins(owner).await.unwrap();
    plugins.into_iter().map(|p| p.handle).collect()
}

async fn plugins_keep_their_load_order(s: &dyn Storage) {
    let owner = user(s, 100).await;
    assert!(handles(s, owner).await.is_empty());
    for handle in ["zeta", "alpha", "mid"] {
        s.enable_user_plugin(owner, handle, "1.0.0").await.unwrap();
    }
    assert_eq!(handles(s, owner).await, ["zeta", "alpha", "mid"]);

    // Enabling again changes neither position nor version.
    s.enable_user_plugin(owner, "zeta", "2.0.0").await.unwrap();
    assert_eq!(handles(s, owner).await, ["zeta", "alpha", "mid"]);
    assert_eq!(
        s.list_user_plugins(owner).await.unwrap()[0].version,
        "1.0.0"
    );
    assert!(!s.is_plugin_version_used("zeta", "2.0.0").await.unwrap());

    s.set_user_plugin_version(owner, "zeta", "2.0.0")
        .await
        .unwrap();
    assert_eq!(
        s.list_user_plugins(owner).await.unwrap()[0].version,
        "2.0.0"
    );
    assert!(s.is_plugin_version_used("zeta", "2.0.0").await.unwrap());
    assert!(!s.is_plugin_version_used("zeta", "1.0.0").await.unwrap());

    let order: Vec<String> = ["mid", "zeta", "alpha"].map(String::from).into();
    s.set_user_plugin_order(owner, &order).await.unwrap();
    assert_eq!(handles(s, owner).await, order);
    s.disable_user_plugin(owner, "zeta").await.unwrap();
    assert_eq!(handles(s, owner).await, ["mid", "alpha"]);
    s.enable_user_plugin(owner, "zeta", "1.0.0").await.unwrap();
    assert_eq!(handles(s, owner).await, ["mid", "alpha", "zeta"]);
}

async fn plugin_order_includes_disabled_plugins(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let other = user(s, 101).await;
    assert!(s.list_plugin_order(owner).await.unwrap().is_empty());

    let order: Vec<String> = ["b", "a", "c"].map(String::from).into();
    s.set_plugin_order(owner, &order).await.unwrap();
    assert_eq!(s.list_plugin_order(owner).await.unwrap(), order);
    assert!(s.list_plugin_order(other).await.unwrap().is_empty());

    // Saving replaces the previous order rather than merging into it.
    let order: Vec<String> = ["c", "b"].map(String::from).into();
    s.set_plugin_order(owner, &order).await.unwrap();
    assert_eq!(s.list_plugin_order(owner).await.unwrap(), order);

    // Independent of which plugins are enabled.
    s.enable_user_plugin(owner, "b", "1.0.0").await.unwrap();
    s.disable_user_plugin(owner, "b").await.unwrap();
    assert_eq!(s.list_plugin_order(owner).await.unwrap(), order);

    // The load order accepts handles that aren't enabled.
    s.enable_user_plugin(owner, "b", "1.0.0").await.unwrap();
    s.enable_user_plugin(owner, "c", "1.0.0").await.unwrap();
    s.set_user_plugin_order(owner, &order).await.unwrap();
    assert_eq!(handles(s, owner).await, ["c", "b"]);
    let wider: Vec<String> = ["a", "b", "x", "c"].map(String::from).into();
    s.set_user_plugin_order(owner, &wider).await.unwrap();
    assert_eq!(handles(s, owner).await, ["b", "c"]);
}

async fn plugin_data_settings_and_versions(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let other = user(s, 101).await;

    assert_eq!(s.get_plugin_data(owner, "tts", "k").await.unwrap(), None);
    for value in [vec![0x00, 0xff, 0x80], vec![0xde, 0xad]] {
        s.set_plugin_data(owner, "tts", "k", &value).await.unwrap();
        let got = s.get_plugin_data(owner, "tts", "k").await.unwrap();
        assert_eq!(got, Some(value));
    }
    assert_eq!(s.get_plugin_data(other, "tts", "k").await.unwrap(), None);
    assert_eq!(s.get_plugin_data(owner, "other", "k").await.unwrap(), None);
    s.delete_plugin_data(owner, "tts", "k").await.unwrap();
    assert_eq!(s.get_plugin_data(owner, "tts", "k").await.unwrap(), None);

    assert_eq!(s.get_plugin_settings(owner, "tts").await.unwrap(), None);
    for settings in [json!({ "rate": 1.5 }), json!({ "rate": 2 })] {
        s.set_plugin_settings(owner, "tts", &settings)
            .await
            .unwrap();
        let got = s.get_plugin_settings(owner, "tts").await.unwrap();
        assert_eq!(got, Some(settings));
    }

    assert_eq!(s.get_plugin_data_version(owner, "tts").await.unwrap(), None);
    for version in ["1.0.0", "1.1.0"] {
        s.set_plugin_data_version(owner, "tts", version)
            .await
            .unwrap();
        let got = s.get_plugin_data_version(owner, "tts").await.unwrap();
        assert_eq!(got.as_deref(), Some(version));
    }
}

async fn plugin_logs_keep_the_newest_entries(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let log = |n: i64| PluginLog {
        id: id(n),
        user_id: owner,
        handle: "tts".into(),
        level: PluginLogLevel::Warn,
        source: PluginLogSource::Guest,
        message: format!("line {n}"),
        created_at: at(n),
    };
    assert!(
        s.list_plugin_logs(owner, "tts", 10)
            .await
            .unwrap()
            .is_empty()
    );
    s.append_plugin_logs(owner, "tts", &[log(1), log(2), log(3)], 3)
        .await
        .unwrap();
    assert_eq!(s.list_plugin_logs(owner, "tts", 10).await.unwrap().len(), 3);
    s.append_plugin_logs(owner, "tts", &[log(4)], 3)
        .await
        .unwrap();

    let kept = s.list_plugin_logs(owner, "tts", 10).await.unwrap();
    let ids: Vec<_> = kept.iter().map(|l| l.id.0).collect();
    assert_eq!(ids, [4, 3, 2]);
    assert_same(&kept[0], &log(4));
    let limited = s.list_plugin_logs(owner, "tts", 1).await.unwrap();
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].id, id(4));
    assert!(
        s.list_plugin_logs(owner, "other", 10)
            .await
            .unwrap()
            .is_empty()
    );
}
