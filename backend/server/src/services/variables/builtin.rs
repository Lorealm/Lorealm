use std::{collections::HashMap, sync::Arc};

use weaver_lang::Value;

use super::{VariableContext, VariableProvider, VariableRegistry};

fn text(s: &str) -> Value {
    Value::String(s.to_string())
}

pub struct CharProvider;

impl VariableProvider for CharProvider {
    fn scope(&self) -> &str {
        "char"
    }

    fn provide(&self, ctx: &VariableContext) -> HashMap<String, Value> {
        let Some(ch) = ctx.character else {
            return HashMap::new();
        };
        
        let def = &ch.definition;

        let name = ctx
            .agent
            .map(|a| a.name.clone())
            .filter(|n| !n.trim().is_empty())
            .or_else(|| ch.metadata.display_name.clone())
            .unwrap_or_else(|| def.name.clone());

        let mut examples: Vec<_> = def.example_messages.iter().collect();
        examples.sort_by_key(|e| e.order);
        
        let first_message = def
            .greetings
            .iter()
            .min_by_key(|g| g.order)
            .map(|g| g.text.as_str())
            .unwrap_or_default();

        HashMap::from([
            ("name".to_string(), Value::String(name)),
            ("description".to_string(), text(&def.description)),
            ("personality".to_string(), text(&def.personality)),
            ("scenario".to_string(), text(&def.scenario)),
            ("system_prompt".to_string(), text(&def.system_prompt)),
            (
                "post_history_instructions".to_string(),
                text(&def.post_history_instructions),
            ),
            ("first_message".to_string(), text(first_message)),
            (
                "example_messages".to_string(),
                Value::Array(examples.iter().map(|e| text(&e.content)).collect()),
            ),
            ("injection".to_string(), text(&def.template_injection)),
        ])
    }
}

pub struct UserProvider;

impl VariableProvider for UserProvider {
    fn scope(&self) -> &str {
        "user"
    }

    fn provide(&self, ctx: &VariableContext) -> HashMap<String, Value> {
        let Some(p) = ctx.persona else {
            return HashMap::new();
        };

        let name = p.display_name.clone().unwrap_or_else(|| p.name.clone());

        HashMap::from([
            ("name".to_string(), Value::String(name)),
            (
                "pseudonym".to_string(),
                text(p.pseudonym.as_deref().unwrap_or_default()),
            ),
            (
                "description".to_string(),
                text(p.description.as_deref().unwrap_or_default()),
            ),
        ])
    }
}

pub struct RealmProvider;

impl VariableProvider for RealmProvider {
    fn scope(&self) -> &str {
        "realm"
    }

    fn provide(&self, ctx: &VariableContext) -> HashMap<String, Value> {
        let Some(cast) = ctx.cast else {
            return HashMap::new();
        };

        let agents = cast
            .agents
            .iter()
            .map(|a| Value::String(a.name.clone()))
            .collect::<Vec<_>>();

        HashMap::from([("agents".to_string(), Value::Array(agents))])
    }
}

pub fn register_builtin_providers(registry: &mut VariableRegistry) {
    registry.register(Arc::new(CharProvider));
    registry.register(Arc::new(UserProvider));
    registry.register(Arc::new(RealmProvider));
}
