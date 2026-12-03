//! Users, invites, sessions and roles.

use chrono::{Duration, Utc};
use lorealm_storage::models::*;
use lorealm_storage::{Storage, StorageError};

use crate::support::*;

conformance!(
    revoked_sessions_cannot_be_changed,
    revoking_twice_is_not_found,
    expired_sessions_are_not_returned,
    extended_and_rotated_values_are_visible,
    revoked_sessions_are_marked,
    deleted_user_sessions_are_gone,
    users_round_trip_and_update,
    usernames_and_emails_are_unique,
    users_are_listed_oldest_first,
    deleting_a_user_cascades,
    invites_are_used_up_and_released,
    expired_invites_cannot_be_redeemed,
    sessions_round_trip_expire_and_revoke,
    session_rotation_and_counters,
    previous_token_works_until_grace_ends,
    rotation_requires_current_token,
    user_sessions_are_deleted_in_bulk,
    built_in_roles_are_seeded,
    roles_are_created_updated_and_deleted,
    role_assignment,
);

async fn users_round_trip_and_update(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let found = s.get_user_by_id(owner).await.unwrap().unwrap();
    assert_eq!(found.username, "user100");
    assert_eq!(found.display_name, None);

    let by_name = s.get_user_by_username("user100").await.unwrap().unwrap();
    assert_eq!(by_name.id, owner);
    let by_email = s.get_user_by_email("user100@example.com").await.unwrap();
    assert_eq!(by_email.unwrap().id, owner);
    assert!(s.get_user_by_id(id(999)).await.unwrap().is_none());

    let update = UpdateUser {
        display_name: Some(Some("Shown".into())),
        avatar_uri: Some("sha256:a".into()),
        password_hash: Some("new".into()),
        ..Default::default()
    };

    let updated = s.update_user(owner, &update).await.unwrap();
    assert_eq!(updated.display_name.as_deref(), Some("Shown"));

    let found = s.get_user_by_id(owner).await.unwrap().unwrap();
    assert_eq!(found.display_name.as_deref(), Some("Shown"));
    assert_eq!(found.password_hash, "new");
    assert_eq!(found.email.as_deref(), Some("user100@example.com"));

    let clear = UpdateUser {
        display_name: Some(None),
        ..Default::default()
    };

    s.update_user(owner, &clear).await.unwrap();
    let found = s.get_user_by_id(owner).await.unwrap().unwrap();

    assert_eq!(found.display_name, None);
    assert_eq!(found.avatar_uri.as_deref(), Some("sha256:a"));

    let missing = s.update_user(id(999), &UpdateUser::default()).await;
    assert!(
        matches!(missing, Err(StorageError::NotFound(_))),
        "{missing:?}"
    );
}

async fn usernames_and_emails_are_unique(s: &dyn Storage) {
    user(s, 100).await;

    let create = |n: i64, username: &str, email: Option<&str>| CreateUser {
        id: id(n),
        username: username.into(),
        email: email.map(Into::into),
        password_hash: "hash".into(),
    };

    assert!(s.create_user(&create(101, "user100", None)).await.is_err());

    let same_email = create(102, "other", Some("user100@example.com"));

    assert!(s.create_user(&same_email).await.is_err());

    s.create_user(&create(103, "third", None)).await.unwrap();
    s.create_user(&create(104, "fourth", None)).await.unwrap();
}

async fn users_are_listed_oldest_first(s: &dyn Storage) {
    assert!(s.list_users().await.unwrap().is_empty());

    for n in [300, 100, 200] {
        user(s, n).await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }

    let ids: Vec<_> = s.list_users().await.unwrap().iter().map(|u| u.id).collect();

    assert_eq!(ids, [id(300), id(100), id(200)]);
}

async fn deleting_a_user_cascades(s: &dyn Storage) {
    let owner = user(s, 100).await;

    s.save_tool(tool(300, owner, "roll")).await.unwrap();
    s.assign_role(owner, id(2)).await.unwrap();

    assert!(s.get_user_by_id(owner).await.unwrap().is_some());
    assert!(s.get_tool(id(300)).await.unwrap().is_some());

    assert!(s.delete_user(owner).await.unwrap());
    assert!(!s.delete_user(owner).await.unwrap());
    assert!(s.get_user_by_id(owner).await.unwrap().is_none());
    assert!(s.get_tool(id(300)).await.unwrap().is_none());

    assert_eq!(s.count_role_members(id(2)).await.unwrap(), 0);
}

fn invite(n: i64, code: &str, max_uses: Option<i32>) -> CreateInvite {
    CreateInvite {
        id: id(n),
        code_hash: code.into(),
        role_id: None,
        created_by: None,
        max_uses,
        expires_at: None,
    }
}

async fn invites_are_used_up_and_released(s: &dyn Storage) {
    s.create_invite(&invite(1, "once", Some(1))).await.unwrap();
    assert!(s.create_invite(&invite(2, "once", None)).await.is_err());

    let used = s.redeem_invite("once").await.unwrap().unwrap();
    assert_eq!(used.uses, 1);
    assert!(s.redeem_invite("once").await.unwrap().is_none());

    s.release_invite(id(1)).await.unwrap();

    assert!(s.redeem_invite("once").await.unwrap().is_some());
    assert!(s.redeem_invite("unknown").await.unwrap().is_none());

    s.create_invite(&invite(3, "unlimited", None))
        .await
        .unwrap();
    s.redeem_invite("unlimited").await.unwrap().unwrap();

    let again = s.redeem_invite("unlimited").await.unwrap().unwrap();
    assert_eq!(again.uses, 2);

    let listed = s.list_invites().await.unwrap();
    assert_eq!(sorted(listed.iter().map(|i| i.id)), [id(1), id(3)]);
    assert!(s.delete_invite(id(1)).await.unwrap());
    assert!(!s.delete_invite(id(1)).await.unwrap());
    assert_eq!(s.list_invites().await.unwrap().len(), 1);
}

async fn expired_invites_cannot_be_redeemed(s: &dyn Storage) {
    let expired = CreateInvite {
        expires_at: Some(Utc::now() - Duration::hours(1)),
        ..invite(1, "old", None)
    };
    s.create_invite(&expired).await.unwrap();
    assert!(s.redeem_invite("old").await.unwrap().is_none());
}

fn session(n: i64, owner: Snowflake, token: &str, hours: i64) -> CreateSession {
    CreateSession {
        id: id(n),
        user_id: owner,
        token: token.into(),
        csrf: "csrf".into(),
        ip_address: Some("127.0.0.1".into()),
        user_agent: Some("agent".into()),
        expires_at: Utc::now() + Duration::hours(hours),
    }
}

async fn sessions_round_trip_expire_and_revoke(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.create_session(&session(1, owner, "live", 2))
        .await
        .unwrap();
    s.create_session(&session(2, owner, "dead", -2))
        .await
        .unwrap();

    let live = s.get_session_by_token("live").await.unwrap().unwrap();
    assert_eq!((live.id, live.user_id), (id(1), owner));
    assert_eq!(live.csrf_token, "csrf");
    assert_eq!(live.ip_address.as_deref(), Some("127.0.0.1"));
    assert_eq!(s.list_user_sessions(owner).await.unwrap().len(), 1);
    assert_eq!(s.cleanup_expired().await.unwrap(), 1);

    s.revoke_session(id(1)).await.unwrap();
    assert!(s.list_user_sessions(owner).await.unwrap().is_empty());
}

async fn expired_sessions_are_not_returned(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.create_session(&session(1, owner, "dead", -2))
        .await
        .unwrap();
    assert!(s.get_session_by_token("dead").await.unwrap().is_none());
}

/// A revoked session is still returned; `revoked_at` is how callers tell.
async fn revoked_sessions_are_marked(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.create_session(&session(1, owner, "live", 2))
        .await
        .unwrap();
    let found = s.get_session_by_token("live").await.unwrap().unwrap();
    assert!(found.revoked_at.is_none());

    s.revoke_session(id(1)).await.unwrap();
    let found = s.get_session_by_token("live").await.unwrap();
    assert!(found.is_none_or(|session| session.revoked_at.is_some()));
}

async fn session_rotation_and_counters(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.create_session(&session(1, owner, "old", 2))
        .await
        .unwrap();
    assert!(s.get_session_by_token("old").await.unwrap().is_some());

    assert_eq!(s.increment_request_count(id(1)).await.unwrap(), 1);
    assert_eq!(s.increment_request_count(id(1)).await.unwrap(), 2);
    s.rotate_csrf_token(id(1), "csrf2").await.unwrap();
    assert_eq!(s.increment_request_count(id(1)).await.unwrap(), 1);

    let grace = Utc::now() + Duration::minutes(1);
    s.rotate_session_token(id(1), "new", "old", grace, None)
        .await
        .unwrap();
    let rotated = s.get_session_by_token("new").await.unwrap().unwrap();
    assert_eq!(rotated.previous_token.as_deref(), Some("old"));
    assert_eq!(rotated.csrf_token, "csrf2");
}

async fn extended_and_rotated_values_are_visible(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.create_session(&session(1, owner, "live", 2))
        .await
        .unwrap();
    assert!(s.get_session_by_token("live").await.unwrap().is_some());

    s.rotate_csrf_token(id(1), "csrf2").await.unwrap();

    let later = Utc::now() + Duration::hours(48);
    s.extend_session(id(1), later).await.unwrap();

    let found = s.get_session_by_token("live").await.unwrap().unwrap();

    assert_eq!(found.csrf_token, "csrf2");
    assert_eq!(found.expires_at.timestamp(), later.timestamp());
}

async fn user_sessions_are_deleted_in_bulk(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let other = user(s, 101).await;

    for (n, who, token) in [(1, owner, "a"), (2, owner, "b"), (3, other, "c")] {
        s.create_session(&session(n, who, token, 2)).await.unwrap();
        assert!(s.get_session_by_token(token).await.unwrap().is_some());
    }

    assert!(s.delete_session("a").await.unwrap());
    assert!(!s.delete_session("a").await.unwrap());
    assert!(s.get_session_by_token("a").await.unwrap().is_none());

    assert_eq!(s.revoke_all_user_sessions(owner).await.unwrap(), 1);
    let b = s.get_session_by_token("b").await.unwrap();

    assert!(b.is_none_or(|session| session.revoked_at.is_some()));
    let c = s.get_session_by_token("c").await.unwrap().unwrap();

    assert!(c.revoked_at.is_none());
}

async fn deleted_user_sessions_are_gone(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.create_session(&session(1, owner, "live", 2))
        .await
        .unwrap();

    assert!(s.get_session_by_token("live").await.unwrap().is_some());
    assert_eq!(s.delete_user_sessions(owner).await.unwrap(), 1);
    assert!(s.get_session_by_token("live").await.unwrap().is_none());
}

async fn built_in_roles_are_seeded(s: &dyn Storage) {
    let everyone = s.get_role(id(1)).await.unwrap().expect("@everyone");
    assert_eq!(everyone.name, "@everyone");
    assert_eq!(everyone.permissions, 65547);

    let admin = s.get_role(id(2)).await.unwrap().expect("Administrator");
    assert_eq!(admin.name, "Administrator");
    assert_eq!(admin.permissions, 4611686018427650048);
}

fn role(n: i64, name: &str) -> CreateRole {
    CreateRole {
        id: id(n),
        name: name.into(),
        permissions: 5,
        position: 3,
    }
}

async fn roles_are_created_updated_and_deleted(s: &dyn Storage) {
    let built_in = s.get_all_roles().await.unwrap().len();

    s.create_role(&role(10, "moderator")).await.unwrap();
    assert!(s.create_role(&role(11, "moderator")).await.is_err());
    assert_eq!(s.get_all_roles().await.unwrap().len(), built_in + 1);

    let named = s.get_role_by_name("moderator").await.unwrap().unwrap();
    assert_eq!(
        (named.id, named.permissions, named.position),
        (id(10), 5, 3)
    );

    let update = UpdateRole {
        position: Some(7),
        ..Default::default()
    };

    let updated = s.update_role(id(10), &update).await.unwrap();
    assert_eq!((updated.name.as_str(), updated.position), ("moderator", 7));

    let found = s.get_role(id(10)).await.unwrap().unwrap();
    assert_eq!((found.permissions, found.position), (5, 7));

    let missing = s.update_role(id(999), &update).await;
    assert!(
        matches!(missing, Err(StorageError::NotFound(_))),
        "{missing:?}"
    );

    assert!(s.delete_role(id(10)).await.unwrap());
    assert!(!s.delete_role(id(10)).await.unwrap());
    assert!(s.get_role(id(10)).await.unwrap().is_none());
    assert!(s.get_role_by_name("moderator").await.unwrap().is_none());
    assert_eq!(s.get_all_roles().await.unwrap().len(), built_in);
}

async fn role_assignment(s: &dyn Storage) {
    let first = user(s, 100).await;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;

    let second = user(s, 101).await;
    s.create_role(&role(10, "moderator")).await.unwrap();
    assert!(s.get_user_roles(first).await.unwrap().is_empty());

    s.assign_role(second, id(10)).await.unwrap();
    s.assign_role(first, id(10)).await.unwrap();

    let twice = s.assign_role(first, id(10)).await;
    assert!(matches!(twice, Err(StorageError::Conflict(_))), "{twice:?}");
    assert_eq!(s.get_user_roles(first).await.unwrap()[0].id, id(10));
    assert_eq!(s.count_role_members(id(10)).await.unwrap(), 2);

    let members = s.get_role_members(id(10)).await.unwrap();
    let members: Vec<_> = members.iter().map(|u| u.id).collect();
    assert_eq!(members, [first, second]);

    assert!(s.revoke_role(first, id(10)).await.unwrap());
    assert!(!s.revoke_role(first, id(10)).await.unwrap());
    assert!(s.get_user_roles(first).await.unwrap().is_empty());

    assert!(s.delete_role(id(10)).await.unwrap());
    assert!(s.get_user_roles(second).await.unwrap().is_empty());
}

async fn revoking_twice_is_not_found(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.create_session(&session(1, owner, "live", 2))
        .await
        .unwrap();
    s.revoke_session(id(1)).await.unwrap();
    let again = s.revoke_session(id(1)).await;
    assert!(matches!(again, Err(StorageError::NotFound(_))), "{again:?}");
}

async fn revoked_sessions_cannot_be_changed(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.create_session(&session(1, owner, "live", 2))
        .await
        .unwrap();
    s.revoke_session(id(1)).await.unwrap();

    let later = Utc::now() + Duration::hours(48);
    let results = [
        s.extend_session(id(1), later).await.map(drop),
        s.rotate_csrf_token(id(1), "csrf2").await,
        s.increment_request_count(id(1)).await.map(drop),
        s.rotate_session_token(id(1), "new", "live", later, None)
            .await,
    ];
    for result in results {
        assert!(
            matches!(result, Err(StorageError::NotFound(_))),
            "{result:?}"
        );
    }
}

async fn previous_token_works_until_grace_ends(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.create_session(&session(1, owner, "a", 2)).await.unwrap();
    s.create_session(&session(2, owner, "x", 2)).await.unwrap();

    let grace = Utc::now() + Duration::minutes(1);
    s.rotate_session_token(id(1), "b", "a", grace, None)
        .await
        .unwrap();
    let found = s.get_session_by_token("a").await.unwrap().unwrap();
    assert_eq!(found.id, id(1));
    assert_eq!(found.token, "b");

    let lapsed = Utc::now() - Duration::seconds(1);
    s.rotate_session_token(id(2), "y", "x", lapsed, None)
        .await
        .unwrap();
    assert!(s.get_session_by_token("x").await.unwrap().is_none());
    assert!(s.get_session_by_token("y").await.unwrap().is_some());
}

async fn rotation_requires_current_token(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.create_session(&session(1, owner, "a", 2)).await.unwrap();

    let grace = Utc::now() + Duration::minutes(1);
    s.rotate_session_token(id(1), "b", "a", grace, None)
        .await
        .unwrap();
    // A second rotation from the same stale token loses the race.
    let result = s.rotate_session_token(id(1), "c", "a", grace, None).await;
    assert!(
        matches!(result, Err(StorageError::NotFound(_))),
        "{result:?}"
    );
    assert!(s.get_session_by_token("b").await.unwrap().is_some());
    assert!(s.get_session_by_token("c").await.unwrap().is_none());
}
