use std::{collections::HashMap, sync::Arc};

use lorealm_storage::models::{
    AGENTS_SCOPE, Character, RealmAgent, RealmCast, StateDelta, UserPersona,
};
use weaver_lang::Value;

use crate::{services::state::StatePool, util::weaver::json_to_weaver};

pub mod builtin;

/// What a provider may read.
pub struct VariableContext<'a> {
    pub character: Option<&'a Character>,
    pub persona: Option<&'a UserPersona>,
    pub cast: Option<&'a RealmCast>,
    pub agent: Option<&'a RealmAgent>,
}

pub trait VariableProvider: Send + Sync {
    fn scope(&self) -> &str;

    fn provide(&self, ctx: &VariableContext) -> HashMap<String, Value>;
}

/// Where a scope's overrides are kept in the state pool.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Home {
    /// A namespace named after the scope itself.
    #[default]
    Own,
    /// An agent's subtree.
    ///
    /// `char:x` is equivalent to `agents:<handle>.x`.
    Agent(String),
}

/// Where `char:` and `user:` keep their overrides.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Homes {
    pub char: Home,
    pub user: Home,
}

impl Homes {
    /// `actor` is the acting agent's handle and whether it is a player.
    pub fn new(actor: Option<(&str, bool)>, first_player: Option<&str>) -> Self {
        let agent = |h: &str| (!h.is_empty()).then(|| Home::Agent(h.to_string()));
        let char = actor.and_then(|(h, _)| agent(h)).unwrap_or_default();
        let user = match actor {
            Some((h, true)) => agent(h),
            _ => first_player.and_then(agent),
        }
        .unwrap_or_default();
        Self { char, user }
    }

    pub fn of(&self, scope: &str) -> Option<&Home> {
        match scope {
            "char" => Some(&self.char),
            "user" => Some(&self.user),
            _ => None,
        }
    }

    pub fn locate(&self, scope: &str, name: &str) -> Option<(String, String)> {
        Some(match self.of(scope)? {
            Home::Own => (scope.to_string(), name.to_string()),
            Home::Agent(handle) => (AGENTS_SCOPE.to_string(), format!("{handle}.{name}")),
        })
    }

    pub fn overrides(&self, scope: &str, pool: &StatePool) -> HashMap<String, serde_json::Value> {
        let fields: Option<Vec<(&String, &serde_json::Value)>> = match self.of(scope) {
            None => None,
            Some(Home::Own) => pool.get(scope).map(|ns| ns.iter().collect()),
            Some(Home::Agent(handle)) => pool
                .get(AGENTS_SCOPE)
                .and_then(|ns| ns.get(handle))
                .and_then(|own| own.as_object())
                .map(|own| own.iter().collect()),
        };
        fields
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, v)| !v.is_null())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    pub fn rehome(&self, delta: &mut StateDelta) {
        for scope in ["char", "user"] {
            if let Some(writes) = delta.writes.remove(scope) {
                for (name, value) in writes.into_iter().filter(|(_, v)| !v.is_null()) {
                    let (ns, name) = self.locate(scope, &name).expect("a homed scope");
                    delta.writes.entry(ns).or_default().insert(name, value);
                }
            }

            if let Some(deletes) = delta.deletes.remove(scope) {
                for name in deletes {
                    let (ns, name) = self.locate(scope, &name).expect("a homed scope");
                    delta.deletes.entry(ns).or_default().push(name);
                }
            }
        }
    }
}

/// One turn's variables, keyed scope -> name -> value.
#[derive(Debug, Default, Clone)]
pub struct Variables {
    baseline: HashMap<String, HashMap<String, Value>>,
    overrides: HashMap<String, HashMap<String, Value>>,
    /// Where `char:`/`user:` overrides live. `None` lets a host work it out
    /// from its own actor.
    homes: Option<Homes>,
}

/// Follow a dotted `name` into an object value.
fn dig<'a>(map: &'a HashMap<String, Value>, name: &str) -> Option<&'a Value> {
    let mut segments = name.split('.');
    let mut cur = map.get(segments.next()?)?;

    for segment in segments {
        cur = match cur {
            Value::Object(fields) => fields.get(segment)?,
            _ => return None,
        };
    }

    Some(cur)
}

impl Variables {
    #[cfg(test)]
    pub fn from_map(map: HashMap<String, HashMap<String, Value>>) -> Self {
        Self {
            baseline: map,
            ..Default::default()
        }
    }

    pub fn with_homes(mut self, homes: Homes) -> Self {
        self.homes = Some(homes);
        self
    }

    pub fn housed(self, homes: Homes, pool: &StatePool) -> Self {
        self.with_homes(homes).overridden_by(pool)
    }

    /// Read the overrides `pool` holds for every homed scope.
    pub fn overridden_by(mut self, pool: &StatePool) -> Self {
        let homes = self.homes.clone().unwrap_or_default();
        self.overrides = ["char", "user"]
            .into_iter()
            .map(|scope| {
                let values = homes
                    .overrides(scope, pool)
                    .into_iter()
                    .filter_map(|(k, v)| Some((k, json_to_weaver(&v).ok()?)))
                    .collect::<HashMap<_, _>>();
                (scope.to_string(), values)
            })
            .filter(|(_, values)| !values.is_empty())
            .collect();
        self
    }

    pub fn homes(&self) -> Option<&Homes> {
        self.homes.as_ref()
    }

    // Get the effective variable
    pub fn get(&self, scope: &str, name: &str) -> Option<&Value> {
        self.overrides
            .get(scope)
            .and_then(|vars| dig(vars, name))
            .or_else(|| self.baseline(scope, name))
    }

    /// Get a baseline variable. Ignores any overrides.
    pub fn baseline(&self, scope: &str, name: &str) -> Option<&Value> {
        dig(self.baseline.get(scope)?, name)
    }

    /// Whether this variable has an active override.
    pub fn is_overridden(&self, scope: &str, name: &str) -> bool {
        self.overrides
            .get(scope)
            .is_some_and(|vars| dig(vars, name).is_some())
    }

    /// Whether a scope is provided at all.
    pub fn has_scope(&self, scope: &str) -> bool {
        self.baseline.contains_key(scope)
    }

    pub fn effective(&self) -> HashMap<String, HashMap<String, Value>> {
        let mut out = self.baseline.clone();
        for (scope, vars) in &self.overrides {
            out.entry(scope.clone())
                .or_default()
                .extend(vars.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        out
    }
}

/// Replace every `{{scope:name}}` that `vars` knows
pub fn substitute(content: &str, vars: &Variables) -> String {
    let mut out = String::with_capacity(content.len());
    let mut rest = content;

    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];

        let Some(end) = after.find("}}") else {
            // Unterminated: nothing left to substitute.
            out.push_str(&rest[start..]);
            return out;
        };

        let token = &after[..end];
        match token
            .split_once(':')
            .and_then(|(scope, name)| vars.get(scope.trim(), name.trim()))
        {
            Some(value) => out.push_str(&value.to_output_string()),
            None => out.push_str(&rest[start..start + 2 + end + 2]),
        }

        rest = &after[end + 2..];
    }

    out.push_str(rest);
    out
}

/// All known variable providers, keyed by [`VariableProvider::scope`].
#[derive(Clone, Default)]
pub struct VariableRegistry {
    providers: HashMap<String, Arc<dyn VariableProvider>>,
}

impl VariableRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, provider: Arc<dyn VariableProvider>) {
        self.providers
            .insert(provider.scope().to_string(), provider);
    }

    /// A snapshot over the current variables. This function resolves eagerly.
    ///
    /// `ctx` serves a filter, meaning only variables belonging to an entity
    /// within `ctx` is served.
    pub fn snapshot(&self, ctx: &VariableContext) -> Variables {
        Variables {
            baseline: self
                .providers
                .iter()
                .map(|(scope, p)| (scope.clone(), p.provide(ctx)))
                .filter(|(_, vars)| !vars.is_empty())
                .collect(),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars() -> Variables {
        Variables::from_map(HashMap::from([(
            "char".to_string(),
            HashMap::from([
                ("name".to_string(), Value::String("Aria".into())),
                ("level".to_string(), Value::Number(7.0)),
            ]),
        )]))
    }

    #[test]
    fn substitutes_known_tokens() {
        assert_eq!(substitute("Hi {{char:name}}!", &vars()), "Hi Aria!");
    }

    #[test]
    fn renders_through_weavers_own_output_string() {
        assert_eq!(substitute("lvl {{char:level}}", &vars()), "lvl 7");
    }

    #[test]
    fn leaves_unknown_tokens_verbatim() {
        assert_eq!(
            substitute("{{nation:gold}} {{char:missing}} {{bare}}", &vars()),
            "{{nation:gold}} {{char:missing}} {{bare}}"
        );
    }

    #[test]
    fn substituted_values_are_not_rescanned() {
        let v = Variables::from_map(HashMap::from([(
            "char".to_string(),
            HashMap::from([
                ("name".to_string(), Value::String("{{char:level}}".into())),
                ("level".to_string(), Value::String("99".into())),
            ]),
        )]));

        assert_eq!(substitute("{{char:name}}", &v), "{{char:level}}");
    }

    #[test]
    fn handles_unterminated_and_empty() {
        assert_eq!(substitute("a {{char:name", &vars()), "a {{char:name");
        assert_eq!(substitute("", &vars()), "");
        assert_eq!(substitute("no tokens", &vars()), "no tokens");
    }

    #[test]
    fn empty_provider_output_is_dropped_from_the_snapshot() {
        struct Empty;
        impl VariableProvider for Empty {
            fn scope(&self) -> &str {
                "ghost"
            }
            fn provide(&self, _: &VariableContext) -> HashMap<String, Value> {
                HashMap::new()
            }
        }

        let mut reg = VariableRegistry::new();
        reg.register(Arc::new(Empty));
        let snapshot = reg.snapshot(&VariableContext {
            character: None,
            persona: None,
            cast: None,
            agent: None,
        });

        assert!(snapshot.effective().is_empty());
    }

    fn pool(json: serde_json::Value) -> StatePool {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn an_override_wins_over_the_baseline_until_it_is_gone() {
        let homes = Homes::new(Some(("aria", false)), None);
        let world = pool(serde_json::json!({ "agents": { "aria": { "name": "Bob" } } }));

        let v = vars().housed(homes.clone(), &world);
        assert_eq!(v.get("char", "name"), Some(&Value::String("Bob".into())));
        assert!(v.is_overridden("char", "name"));
        assert_eq!(
            v.baseline("char", "name"),
            Some(&Value::String("Aria".into()))
        );
        assert_eq!(v.get("char", "level"), Some(&Value::Number(7.0)));

        let v = vars().housed(homes, &pool(serde_json::json!({})));
        assert_eq!(v.get("char", "name"), Some(&Value::String("Aria".into())));
        assert!(!v.is_overridden("char", "name"));
    }

    #[test]
    fn new_keys_are_readable_alongside_the_baseline() {
        let world =
            pool(serde_json::json!({ "agents": { "aria": { "mood": "grim", "gone": null } } }));
        let v = vars().housed(Homes::new(Some(("aria", false)), None), &world);
        assert_eq!(
            substitute("{{char:name}} is {{char:mood}}", &v),
            "Aria is grim"
        );
        assert_eq!(v.get("char", "gone"), None);
    }

    #[test]
    fn user_lives_with_the_player() {
        assert_eq!(
            Homes::new(Some(("aria", false)), Some("me")).user,
            Home::Agent("me".into())
        );
        assert_eq!(
            Homes::new(Some(("me", true)), Some("other")).user,
            Home::Agent("me".into())
        );
        assert_eq!(Homes::new(None, None), Homes::default());
    }

    #[test]
    fn rehome_moves_scope_writes_to_their_homes() {
        let homes = Homes::new(Some(("aria", false)), None);
        let mut delta = StateDelta::default();
        delta.writes.insert(
            "char".into(),
            HashMap::from([
                ("name".into(), serde_json::json!("Bob")),
                ("void".into(), serde_json::Value::Null),
            ]),
        );
        delta.deletes.insert("user".into(), vec!["name".into()]);
        homes.rehome(&mut delta);

        assert_eq!(
            delta.writes["agents"]["aria.name"],
            serde_json::json!("Bob")
        );
        assert!(!delta.writes["agents"].contains_key("aria.void"));
        assert!(!delta.writes.contains_key("char"));
        assert_eq!(delta.deletes["user"], vec!["name".to_string()]);
    }
}
