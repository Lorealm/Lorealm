//! Owner-scoped items: personas, tools, widgets, modules, blueprints,
//! templates and tokenizers.

use lorealm_storage::models::*;
use lorealm_storage::{Storage, StorageError};
use serde_json::json;

use crate::support::*;

conformance!(
    deleted_characters_lose_their_persona_override,
    deleting_the_active_tokenizer_unsets_it,
    tool_names_are_unique_per_owner,
    module_names_are_unique_per_owner,
    unset_persona_reads_as_none,
    unset_template_reads_as_none,
    unset_tokenizer_reads_as_none,
    deleting_the_active_template_unsets_it,
    personas_round_trip_and_delete,
    persona_overrides,
    tools_round_trip_and_toggle,
    tool_names_are_validated,
    widgets_round_trip_and_toggle,
    modules_are_listed_by_name,
    blueprints_round_trip,
    templates_round_trip_and_count_nodes,
    tokenizers_are_shared_and_published,
);

fn persona(n: i64, owner: Snowflake, name: &str) -> UserPersona {
    UserPersona {
        id: id(n),
        user_id: owner,
        name: name.into(),
        display_name: Some("Display".into()),
        pseudonym: None,
        avatar_uri: None,
        description: Some("description".into()),
        updated_at: at(n),
    }
}

async fn personas_round_trip_and_delete(s: &dyn Storage) {
    let owner = user(s, 100).await;
    assert!(s.list_personas(owner).await.unwrap().is_empty());
    s.save_persona(persona(1, owner, "before")).await.unwrap();
    assert_same(
        &s.get_persona(id(1)).await.unwrap().unwrap(),
        &persona(1, owner, "before"),
    );
    s.save_persona(persona(1, owner, "after")).await.unwrap();
    assert_eq!(s.get_persona(id(1)).await.unwrap().unwrap().name, "after");
    assert_eq!(s.list_personas(owner).await.unwrap()[0].name, "after");

    s.set_active_persona(owner, id(1)).await.unwrap();
    assert_eq!(s.get_active_persona(owner).await.unwrap(), Some(id(1)));

    assert!(s.delete_persona(id(1)).await.unwrap());
    assert!(!s.delete_persona(id(1)).await.unwrap());
    assert!(s.get_persona(id(1)).await.unwrap().is_none());
    assert!(s.list_personas(owner).await.unwrap().is_empty());
    assert_eq!(s.get_active_persona(owner).await.unwrap(), None);
}

async fn persona_overrides(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.save_character(
        &character(1000, owner, "Aria"),
        VersionedSaveMode::NewVersion,
    )
    .await
    .unwrap();
    s.save_persona(persona(1, owner, "one")).await.unwrap();
    s.save_persona(persona(2, owner, "two")).await.unwrap();
    assert!(s.get_override(id(1000)).await.unwrap().is_none());

    for persona_id in [id(1), id(2)] {
        let r#override = PersonaOverride {
            character_id: id(1000),
            persona_id,
            user_id: owner,
        };
        s.save_override(r#override.clone()).await.unwrap();
        let found = s.get_override(id(1000)).await.unwrap().unwrap();
        assert_same(&found, &r#override);
        let listed = s.list_overrides(owner).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_same(&listed[0], &r#override);
    }

    assert!(s.delete_persona(id(2)).await.unwrap());
    assert!(s.get_override(id(1000)).await.unwrap().is_none());
    assert!(s.list_overrides(owner).await.unwrap().is_empty());

    s.save_override(PersonaOverride {
        character_id: id(1000),
        persona_id: id(1),
        user_id: owner,
    })
    .await
    .unwrap();
    assert!(s.get_override(id(1000)).await.unwrap().is_some());
    s.delete_override(id(1000)).await.unwrap();
    assert!(s.get_override(id(1000)).await.unwrap().is_none());
}

async fn tools_round_trip_and_toggle(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let other = user(s, 101).await;
    assert!(s.list_tools(owner).await.unwrap().is_empty());
    s.save_tool(tool(1, owner, "roll")).await.unwrap();
    assert_same(
        &s.get_tool(id(1)).await.unwrap().unwrap(),
        &tool(1, owner, "roll"),
    );
    assert_eq!(s.list_tools(owner).await.unwrap().len(), 1);
    assert_eq!(s.list_enabled_tools(owner).await.unwrap().len(), 1);
    assert!(s.list_tools(other).await.unwrap().is_empty());

    s.set_tool_enabled(id(1), false).await.unwrap();
    assert!(!s.get_tool(id(1)).await.unwrap().unwrap().enabled);
    assert!(!s.list_tools(owner).await.unwrap()[0].enabled);
    assert!(s.list_enabled_tools(owner).await.unwrap().is_empty());

    s.save_tool(tool(1, owner, "renamed")).await.unwrap();
    assert_eq!(s.get_tool(id(1)).await.unwrap().unwrap().name, "renamed");

    s.delete_tool(id(1)).await.unwrap();
    assert!(s.get_tool(id(1)).await.unwrap().is_none());
    assert!(s.list_tools(owner).await.unwrap().is_empty());
}

async fn tool_names_are_validated(s: &dyn Storage) {
    let owner = user(s, 100).await;
    for (n, name) in ["roll_dice", "a", "A-Z_0-9", &"x".repeat(64)]
        .iter()
        .enumerate()
    {
        let saved = s.save_tool(tool(10 + n as i64, owner, name)).await;
        assert!(saved.is_ok(), "{name:?} should be accepted: {saved:?}");
    }
    for (n, name) in ["", "has space", "dots.bad", "sym!", &"y".repeat(65)]
        .iter()
        .enumerate()
    {
        let saved = s.save_tool(tool(20 + n as i64, owner, name)).await;
        assert!(saved.is_err(), "{name:?} should be rejected");
    }
}

fn widget(n: i64, owner: Snowflake, name: &str) -> UserWidget {
    UserWidget {
        id: id(n),
        user_id: owner,
        name: name.into(),
        description: "description".into(),
        source: "source".into(),
        prompt: "prompt".into(),
        render: "render".into(),
        tools: vec![id(7_318_349_284_733_321_217), id(2)],
        enabled: true,
        placement: WidgetPlacement::Attachment,
        mode: WidgetMode::Every,
        props: vec!["b".into(), "a".into()],
        created_at: at(n),
        updated_at: at(n),
    }
}

async fn widgets_round_trip_and_toggle(s: &dyn Storage) {
    let owner = user(s, 100).await;
    assert!(s.list_widgets(owner).await.unwrap().is_empty());
    s.save_widget(widget(1, owner, "hud")).await.unwrap();
    assert_same(
        &s.get_widget(id(1)).await.unwrap().unwrap(),
        &widget(1, owner, "hud"),
    );
    assert_eq!(s.list_widgets(owner).await.unwrap().len(), 1);
    assert_eq!(s.list_enabled_widgets(owner).await.unwrap().len(), 1);

    s.set_widget_enabled(id(1), false).await.unwrap();
    assert!(!s.get_widget(id(1)).await.unwrap().unwrap().enabled);
    assert!(!s.list_widgets(owner).await.unwrap()[0].enabled);
    assert!(s.list_enabled_widgets(owner).await.unwrap().is_empty());

    s.save_widget(widget(1, owner, "renamed")).await.unwrap();
    assert_eq!(s.get_widget(id(1)).await.unwrap().unwrap().name, "renamed");

    s.delete_widget(id(1)).await.unwrap();
    assert!(s.get_widget(id(1)).await.unwrap().is_none());
    assert!(s.list_widgets(owner).await.unwrap().is_empty());
}

fn module(n: i64, owner: Snowflake, name: &str) -> CodeModule {
    CodeModule {
        id: id(n),
        owner_id: owner,
        name: name.into(),
        description: "description".into(),
        source: "source".into(),
        enabled: true,
        created_at: at(n),
        updated_at: at(n),
    }
}

async fn modules_are_listed_by_name(s: &dyn Storage) {
    let owner = user(s, 100).await;
    assert!(s.list_modules(owner).await.unwrap().is_empty());
    s.save_module(&module(1, owner, "zeta")).await.unwrap();
    s.save_module(&module(2, owner, "alpha")).await.unwrap();
    assert_same(
        &s.get_module(id(1)).await.unwrap().unwrap(),
        &module(1, owner, "zeta"),
    );
    let names =
        |modules: Vec<CodeModule>| -> Vec<String> { modules.into_iter().map(|m| m.name).collect() };
    assert_eq!(
        names(s.list_modules(owner).await.unwrap()),
        ["alpha", "zeta"]
    );

    s.save_module(&module(1, owner, "beta")).await.unwrap();
    assert_eq!(s.get_module(id(1)).await.unwrap().unwrap().name, "beta");
    assert_eq!(
        names(s.list_modules(owner).await.unwrap()),
        ["alpha", "beta"]
    );

    assert!(s.delete_module(id(1)).await.unwrap());
    assert!(!s.delete_module(id(1)).await.unwrap());
    assert!(s.get_module(id(1)).await.unwrap().is_none());
    assert_eq!(names(s.list_modules(owner).await.unwrap()), ["alpha"]);
}

async fn blueprints_round_trip(s: &dyn Storage) {
    let owner = user(s, 100).await;
    assert!(s.list_blueprints(owner).await.unwrap().is_empty());
    let mut blueprint = Blueprint {
        id: id(1),
        owner_id: owner,
        name: "before".into(),
        description: "description".into(),
        source: "source".into(),
        created_at: at(1),
        updated_at: at(1),
    };
    assert_eq!(s.save_blueprint(&blueprint).await.unwrap(), id(1));
    assert_same(&s.get_blueprint(id(1)).await.unwrap().unwrap(), &blueprint);
    assert_eq!(s.list_blueprints(owner).await.unwrap()[0].name, "before");

    blueprint.name = "after".into();
    s.save_blueprint(&blueprint).await.unwrap();
    assert_same(&s.get_blueprint(id(1)).await.unwrap().unwrap(), &blueprint);
    assert_eq!(s.list_blueprints(owner).await.unwrap()[0].name, "after");

    assert!(s.delete_blueprint(id(1)).await.unwrap());
    assert!(!s.delete_blueprint(id(1)).await.unwrap());
    assert!(s.get_blueprint(id(1)).await.unwrap().is_none());
    assert!(s.list_blueprints(owner).await.unwrap().is_empty());
}

fn template(n: i64, owner: Snowflake, name: &str) -> Template {
    Template {
        id: id(n),
        owner_id: owner,
        name: name.into(),
        description: "description".into(),
        nodes_json: json!([
            { "content": { "type": "group", "children": [{ "content": { "type": "text" } }] } },
            { "content": { "type": "text" } }
        ]),
        version: 1,
        created_at: at(n),
        updated_at: at(n),
    }
}

async fn templates_round_trip_and_count_nodes(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let other = user(s, 101).await;
    assert!(!s.template_exists(id(1)).await.unwrap());
    assert!(s.list_templates(owner).await.unwrap().is_empty());
    s.save_template(&template(1, owner, "main")).await.unwrap();
    assert_same(
        &s.get_template(id(1)).await.unwrap().unwrap(),
        &template(1, owner, "main"),
    );
    assert!(s.template_exists(id(1)).await.unwrap());
    assert!(s.get_template_owned(id(1), owner).await.unwrap().is_some());
    assert!(s.get_template_owned(id(1), other).await.unwrap().is_none());
    assert_eq!(s.list_templates(owner).await.unwrap()[0].node_count, 3);

    assert!(s.template_name_exists(owner, "main", None).await.unwrap());
    assert!(
        !s.template_name_exists(owner, "main", Some(id(1)))
            .await
            .unwrap()
    );
    assert!(!s.template_name_exists(other, "main", None).await.unwrap());

    s.set_active_template(owner, Some(id(1))).await.unwrap();
    assert_eq!(s.get_active_template(owner).await.unwrap(), Some(id(1)));
    s.set_active_template(owner, None).await.unwrap();
    assert_eq!(s.get_active_template(owner).await.unwrap(), None);
    s.set_active_template(owner, Some(id(1))).await.unwrap();

    let renamed = template(1, owner, "renamed");
    s.save_template(&renamed).await.unwrap();
    assert_eq!(
        s.get_template(id(1)).await.unwrap().unwrap().name,
        "renamed"
    );
    assert_eq!(s.list_templates(owner).await.unwrap()[0].name, "renamed");

    // Someone else's id must not delete it.
    let _ = s.delete_template(id(1), other).await;
    assert!(s.get_template(id(1)).await.unwrap().is_some());

    s.delete_template(id(1), owner).await.unwrap();
    assert!(s.get_template(id(1)).await.unwrap().is_none());
    assert!(!s.template_exists(id(1)).await.unwrap());
    assert!(s.list_templates(owner).await.unwrap().is_empty());
}

async fn tokenizers_are_shared_and_published(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let other = user(s, 101).await;
    let mut tok = Tokenizer {
        id: id(1),
        name: "tok".into(),
        blob_uri: "sha256:tok".into(),
        owner_id: owner,
        is_public: false,
    };
    s.save_tokenizer(&tok).await.unwrap();
    assert_same(&s.get_tokenizer(id(1)).await.unwrap().unwrap(), &tok);
    assert_eq!(s.list_tokenizers_by_owner(owner).await.unwrap().len(), 1);
    assert!(s.can_access_tokenizer(id(1), owner).await.unwrap());
    assert!(!s.can_access_tokenizer(id(1), other).await.unwrap());
    assert!(
        s.list_accessible_tokenizers(other)
            .await
            .unwrap()
            .is_empty()
    );

    s.share_tokenizer(id(1), other).await.unwrap();
    s.share_tokenizer(id(1), other).await.unwrap();
    assert_eq!(s.list_tokenizer_shares(id(1)).await.unwrap(), [other]);
    assert!(s.can_access_tokenizer(id(1), other).await.unwrap());
    assert_eq!(s.list_accessible_tokenizers(other).await.unwrap().len(), 1);
    assert!(s.list_tokenizers_by_owner(other).await.unwrap().is_empty());

    assert!(s.unshare_tokenizer(id(1), other).await.unwrap());
    assert!(!s.unshare_tokenizer(id(1), other).await.unwrap());
    assert!(!s.can_access_tokenizer(id(1), other).await.unwrap());
    assert!(
        s.list_accessible_tokenizers(other)
            .await
            .unwrap()
            .is_empty()
    );

    tok.is_public = true;
    s.save_tokenizer(&tok).await.unwrap();
    assert!(s.get_tokenizer(id(1)).await.unwrap().unwrap().is_public);
    assert!(s.can_access_tokenizer(id(1), other).await.unwrap());
    assert_eq!(s.list_accessible_tokenizers(other).await.unwrap().len(), 1);

    s.set_active_tokenizer(other, Some(id(1))).await.unwrap();
    assert_eq!(s.get_active_tokenizer(other).await.unwrap(), Some(id(1)));

    assert!(s.delete_tokenizer(id(1)).await.unwrap());
    assert!(!s.delete_tokenizer(id(1)).await.unwrap());
    assert!(s.get_tokenizer(id(1)).await.unwrap().is_none());
    assert!(
        s.list_accessible_tokenizers(other)
            .await
            .unwrap()
            .is_empty()
    );
}

async fn tool_names_are_unique_per_owner(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let other = user(s, 101).await;
    s.save_tool(tool(1, owner, "roll")).await.unwrap();
    assert!(s.save_tool(tool(2, owner, "roll")).await.is_err());
    s.save_tool(tool(3, other, "roll")).await.unwrap();
}

async fn module_names_are_unique_per_owner(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let other = user(s, 101).await;
    s.save_module(&module(1, owner, "zeta")).await.unwrap();
    assert!(s.save_module(&module(2, owner, "zeta")).await.is_err());
    s.save_module(&module(3, other, "zeta")).await.unwrap();
}

async fn unset_persona_reads_as_none(s: &dyn Storage) {
    let owner = user(s, 100).await;
    // `NotFound` is accepted: the persona service reads it as "none".
    let active = s.get_active_persona(owner).await;
    assert!(
        matches!(active, Ok(None) | Err(StorageError::NotFound(_))),
        "{active:?}"
    );
}

async fn unset_template_reads_as_none(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let active = s.get_active_template(owner).await;
    assert!(matches!(active, Ok(None)), "{active:?}");
}

async fn unset_tokenizer_reads_as_none(s: &dyn Storage) {
    let owner = user(s, 100).await;
    let active = s.get_active_tokenizer(owner).await;
    assert!(matches!(active, Ok(None)), "{active:?}");
}

async fn deleting_the_active_template_unsets_it(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.save_template(&template(1, owner, "main")).await.unwrap();
    s.set_active_template(owner, Some(id(1))).await.unwrap();
    assert_eq!(s.get_active_template(owner).await.unwrap(), Some(id(1)));
    s.delete_template(id(1), owner).await.unwrap();
    assert_eq!(s.get_active_template(owner).await.unwrap(), None);
}

async fn deleting_the_active_tokenizer_unsets_it(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.save_tokenizer(&Tokenizer {
        id: id(1),
        name: "tok".into(),
        blob_uri: "sha256:tok".into(),
        owner_id: owner,
        is_public: false,
    })
    .await
    .unwrap();
    s.set_active_tokenizer(owner, Some(id(1))).await.unwrap();
    assert!(s.delete_tokenizer(id(1)).await.unwrap());
    assert_eq!(s.get_active_tokenizer(owner).await.unwrap(), None);
}

async fn deleted_characters_lose_their_persona_override(s: &dyn Storage) {
    let owner = user(s, 100).await;
    s.save_character(
        &character(1000, owner, "Aria"),
        VersionedSaveMode::NewVersion,
    )
    .await
    .unwrap();
    s.save_persona(persona(1, owner, "one")).await.unwrap();
    s.save_override(PersonaOverride {
        character_id: id(1000),
        persona_id: id(1),
        user_id: owner,
    })
    .await
    .unwrap();
    assert!(s.get_override(id(1000)).await.unwrap().is_some());
    assert!(s.delete_character(id(1000)).await.unwrap());
    assert!(s.get_override(id(1000)).await.unwrap().is_none());
}
