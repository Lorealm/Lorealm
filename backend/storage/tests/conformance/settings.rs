//! Secrets and connection profiles.

use lorealm_storage::Storage;
use lorealm_storage::models::*;
use serde_json::json;

use crate::support::*;

conformance!(
    deleting_the_active_profile_unsets_it,
    unset_profile_reads_as_none,
    secrets_round_trip_and_list_without_payload,
    connection_profiles_round_trip,
    deleting_a_secret_detaches_profiles,
);

fn secret(n: i64, owner: Snowflake, label: &str) -> Secret {
    Secret {
        id: id(n),
        user_id: owner,
        provider: "openai".into(),
        label: label.into(),
        key_hint: "abcd".into(),
        enc_version: 1,
        context: "api_key".into(),
        salt: vec![0, 255, 1],
        nonce: vec![2, 0, 254],
        ciphertext: vec![0x80, 0, 0xff],
        tag: vec![3, 4],
        created_at: at(n),
        updated_at: at(n),
    }
}

fn profile(n: i64, owner: Snowflake, secret_id: Option<Snowflake>) -> ConnectionProfile {
    ConnectionProfile {
        id: id(n),
        user_id: owner,
        secret_id,
        name: format!("profile {n}"),
        provider: "openai".into(),
        model: Some("model".into()),
        token_budget: 4096,
        common_params: json!({ "temperature": 0.5 }),
        provider_params: json!({ "nested": { "list": [1, 2] } }),
        created_at: at(n),
        updated_at: at(n),
    }
}

async fn secrets_round_trip_and_list_without_payload(s: &dyn Storage) {
    let owner = user(s, 100).await;
    assert!(s.list_secrets_by_owner(owner).await.unwrap().is_empty());
    s.save_secret(&secret(1, owner, "before")).await.unwrap();
    let found = s.get_secret(id(1)).await.unwrap().unwrap();
    assert_eq!(found.salt, [0, 255, 1]);
    assert_eq!(found.nonce, [2, 0, 254]);
    assert_eq!(found.ciphertext, [0x80, 0, 0xff]);
    assert_eq!(found.tag, [3, 4]);
    assert_eq!((found.enc_version, found.context.as_str()), (1, "api_key"));
    assert_eq!(
        s.list_secrets_by_owner(owner).await.unwrap()[0].label,
        "before"
    );

    let mut rotated = secret(1, owner, "after");
    rotated.enc_version = 2;
    rotated.ciphertext = vec![9];
    s.save_secret(&rotated).await.unwrap();
    let found = s.get_secret(id(1)).await.unwrap().unwrap();
    assert_eq!((found.label.as_str(), found.enc_version), ("after", 2));
    assert_eq!(found.ciphertext, [9]);
    let listed = s.list_secrets_by_owner(owner).await.unwrap();
    assert_eq!((listed.len(), listed[0].label.as_str()), (1, "after"));

    assert!(s.delete_secret(id(1)).await.unwrap());
    assert!(!s.delete_secret(id(1)).await.unwrap());
    assert!(s.get_secret(id(1)).await.unwrap().is_none());
    assert!(s.list_secrets_by_owner(owner).await.unwrap().is_empty());
}

async fn connection_profiles_round_trip(s: &dyn Storage) {
    let owner = user(s, 100).await;
    assert!(s.list_profiles_by_owner(owner).await.unwrap().is_empty());
    s.save_profile(&profile(1, owner, None)).await.unwrap();
    assert_same(
        &s.get_profile(id(1)).await.unwrap().unwrap(),
        &profile(1, owner, None),
    );
    assert_eq!(s.list_profiles_by_owner(owner).await.unwrap().len(), 1);

    let mut changed = profile(1, owner, None);
    changed.name = "renamed".into();
    changed.model = None;
    s.save_profile(&changed).await.unwrap();
    assert_same(&s.get_profile(id(1)).await.unwrap().unwrap(), &changed);
    assert_same(&s.list_profiles_by_owner(owner).await.unwrap()[0], &changed);

    s.set_active_profile(owner, Some(id(1))).await.unwrap();
    assert_eq!(s.get_active_profile(owner).await.unwrap(), Some(id(1)));
    s.set_active_profile(owner, None).await.unwrap();
    assert_eq!(s.get_active_profile(owner).await.unwrap(), None);
    s.set_active_profile(owner, Some(id(1))).await.unwrap();

    assert!(s.delete_profile(id(1)).await.unwrap());
    assert!(!s.delete_profile(id(1)).await.unwrap());
    assert!(s.get_profile(id(1)).await.unwrap().is_none());
    assert!(s.list_profiles_by_owner(owner).await.unwrap().is_empty());
}

async fn deleting_a_secret_detaches_profiles(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.save_secret(&secret(1, owner, "key")).await.unwrap();
    for n in [10, 11] {
        s.save_profile(&profile(n, owner, Some(id(1))))
            .await
            .unwrap();
    }
    s.save_profile(&profile(12, owner, None)).await.unwrap();
    let using = s.profiles_using_secret(id(1)).await.unwrap();
    assert_eq!(sorted(using), [id(10), id(11)]);
    let found = s.get_profile(id(10)).await.unwrap().unwrap();
    assert_eq!(found.secret_id, Some(id(1)));
    assert_eq!(s.list_profiles_by_owner(owner).await.unwrap().len(), 3);

    assert!(s.delete_secret(id(1)).await.unwrap());
    assert!(s.profiles_using_secret(id(1)).await.unwrap().is_empty());
    let found = s.get_profile(id(10)).await.unwrap().unwrap();
    assert_eq!(found.secret_id, None);
    let listed = s.list_profiles_by_owner(owner).await.unwrap();
    assert!(listed.iter().all(|p| p.secret_id.is_none()));
}

async fn unset_profile_reads_as_none(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let active = s.get_active_profile(owner).await;
    assert!(matches!(active, Ok(None)), "{active:?}");
}

async fn deleting_the_active_profile_unsets_it(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.save_profile(&profile(1, owner, None)).await.unwrap();
    s.set_active_profile(owner, Some(id(1))).await.unwrap();
    assert!(s.delete_profile(id(1)).await.unwrap());
    assert_eq!(s.get_active_profile(owner).await.unwrap(), None);
}
