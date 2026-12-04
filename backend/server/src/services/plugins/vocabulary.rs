//! What a user's plugins add to Weaver and to context templates.

use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
    future::Future,
    ops::ControlFlow,
    sync::Arc,
};

use async_trait::async_trait;
use lorealm_plugins::{
    CommandContext, CommandSignature, LorebookActivation, LorebookEntry, Param,
    ParamType as PluginParamType, ProcessorSignature, Role, SourceNode, ToolSignature,
    ToolSurface as PluginToolSurface, ValueType as PluginValueType,
};
use lorealm_storage::models::{Param as ToolParam, ParamType, Snowflake, ToolSurface, UserTool};
use tokio::runtime::Handle;
use weaver_lang::{
    EvalContext, EvalError, EvalErrorKind, Registry, Value, WeaverCommand, WeaverProcessor,
    registry::{
        CommandSignature as WeaverCommandSignature, ParamDef,
        ProcessorSignature as WeaverProcessorSignature, PropertyDef, ValueType,
    },
};

use super::Slot;
use crate::{
    errors::ContextError,
    services::{
        context_template::{
            ContentRef, ContextSource, PromptRole, ResolveContext, ResolvedBlock, SourceDefinition,
            SourceNodeDefinition, SourceType,
        },
        module::{self, LoadedModule, ModuleExports},
        weaver::NamespaceDef,
    },
    util::weaver::{json_to_weaver, weaver_to_json},
};

/// Source ids of plugin sources start with this, followed by the handle.
pub const PLUGIN_SOURCE_PREFIX: &str = "plugin:";

/// A snapshot of what one user's loaded plugins registered, and the means to
/// call them.
#[derive(Clone)]
pub struct UserVocabulary {
    slot: Slot,
    runtime: Handle,
    commands: Vec<(String, CommandSignature)>,
    processors: Vec<(String, ProcessorSignature)>,
    tools: Vec<(String, ToolSignature)>,
    sources: Vec<PluginSourceDef>,
    modules: Vec<LoadedModule>,
    conversation: Option<Snowflake>,
}

#[derive(Clone)]
struct PluginSourceDef {
    handle: String,
    name: String,
    description: String,
    nodes: Vec<SourceNode>,
}

impl UserVocabulary {
    pub(super) fn new(
        slot: Slot,
        plugins: &[(String, lorealm_plugins::Registrations)],
        infos: &HashMap<String, (String, String)>,
    ) -> Self {
        let mut vocabulary = Self {
            slot,
            runtime: Handle::current(),
            commands: Vec::new(),
            processors: Vec::new(),
            tools: Vec::new(),
            sources: Vec::new(),
            modules: Vec::new(),
            conversation: None,
        };
        for (handle, registered) in plugins {
            let command = |s: &CommandSignature| (handle.clone(), s.clone());
            let processor = |s: &ProcessorSignature| (handle.clone(), s.clone());
            vocabulary
                .commands
                .extend(registered.commands.iter().map(command));
            vocabulary
                .processors
                .extend(registered.processors.iter().map(processor));
            vocabulary
                .tools
                .extend((registered.tools.iter()).map(|t| (handle.clone(), t.clone())));
            if !registered.source_nodes.is_empty() {
                let (name, description) = infos.get(handle).cloned().unwrap_or_default();
                vocabulary.sources.push(PluginSourceDef {
                    handle: handle.clone(),
                    name,
                    description,
                    nodes: registered.source_nodes.clone(),
                });
            }
        }
        vocabulary
    }

    pub(super) fn with_modules(mut self, modules: Vec<LoadedModule>) -> Self {
        self.modules = modules;
        self
    }

    /// Tells plugin tools which conversation they run in.
    pub fn in_conversation(mut self, conversation: Option<Snowflake>) -> Self {
        self.conversation = conversation;
        self
    }

    pub fn tool_rows(&self, owner: Snowflake) -> Vec<UserTool> {
        self.tools
            .iter()
            .map(|(handle, sig)| tool_row(owner, handle, sig))
            .collect()
    }

    pub fn tool_row(&self, owner: Snowflake, id: Snowflake) -> Option<UserTool> {
        self.tools
            .iter()
            .find(|(handle, sig)| plugin_tool_id(handle, &sig.name) == id)
            .map(|(handle, sig)| tool_row(owner, handle, sig))
    }

    /// Exported module values, each read as the module's own scope.
    pub fn module_values(&self) -> ModuleExports {
        module::values(&self.modules)
    }

    /// What the editor completes under each module's scope.
    pub fn module_namespaces(&self) -> Vec<NamespaceDef> {
        module::namespaces(&self.modules)
    }

    pub fn register(&self, registry: &mut Registry) {
        let taken: HashSet<String> = registry
            .processor_signatures()
            .into_iter()
            .map(|s| s.namespace)
            .collect();

        for (handle, sig) in &self.commands {
            registry.register_command(PluginCommand {
                call: self.call_handle(handle),
                signature: command_signature(handle, sig),
            });
        }
        
        for (handle, sig) in &self.tools {
            registry.register_command(PluginTool {
                call: self.call_handle(handle),
                signature: WeaverCommandSignature {
                    name: format!("{handle}.{}", sig.name),
                    description: sig.description.clone(),
                    returns: ValueType::Any,
                    params: Vec::new(),
                    mutates_context: false,
                },
                params: sig.params.iter().map(|p| p.name.clone()).collect(),
                conversation: self.conversation,
            });
        }
        
        for (handle, sig) in &self.processors {
            if taken.contains(handle) {
                tracing::warn!(%handle, "plugin processors shadow a built-in namespace; skipped");
                continue;
            }
            registry.register_processor(PluginProcessor {
                call: self.call_handle(handle),
                signature: processor_signature(handle, sig),
            });
        }

        // Last, so a module can't shadow a plugin either.
        let handles: Vec<&str> = (self.commands.iter().map(|(h, _)| h.as_str()))
            .chain(self.processors.iter().map(|(h, _)| h.as_str()))
            .chain(self.tools.iter().map(|(h, _)| h.as_str()))
            .collect();
        module::register(&self.modules, &handles, registry);
    }

    /// What the plugin `handle` puts in its node `node_id`.
    #[cfg(test)]
    pub async fn source_blocks(
        &self,
        handle: &str,
        node_id: &str,
        settings: &str,
    ) -> Vec<lorealm_plugins::Block> {
        let def = self.sources.iter().find(|d| d.handle == handle);
        let source = PluginSource {
            call: self.call_handle(handle),
            def: def.expect("the plugin has a source").clone(),
        };
        source.blocks(node_id, settings.into(), None).await
    }

    /// One context source per plugin that registered nodes.
    pub fn sources(&self) -> impl Iterator<Item = Arc<dyn ContextSource>> + '_ {
        self.sources.iter().map(|def| {
            Arc::new(PluginSource {
                call: self.call_handle(&def.handle),
                def: def.clone(),
            }) as Arc<dyn ContextSource>
        })
    }

    /// Runs the user's `lorebook-activate` hooks. A plugin that fails is
    /// logged and skipped.
    pub async fn lorebook_activate(
        &self,
        conversation: Option<Snowflake>,
        slot: &str,
        entries: Vec<LorebookEntry>,
    ) -> Vec<LorebookEntry> {
        let mut guard = self.slot.lock().await;
        let Some(mounted) = guard.as_mut() else {
            return entries;
        };
        let slot = slot.to_owned();
        let Ok(entries): Result<_, Infallible> = mounted
            .pipe(entries, async move |_, p, entries| {
                let activation = LorebookActivation {
                    conversation: conversation.map(|id| id.0),
                    slot: slot.clone(),
                    entries,
                };
                Ok(ControlFlow::Continue(
                    p.lorebook_activate(activation).await?,
                ))
            })
            .await;
        entries
    }

    fn call_handle(&self, handle: &str) -> Caller {
        Caller {
            slot: Arc::clone(&self.slot),
            runtime: self.runtime.clone(),
            handle: handle.to_owned(),
        }
    }
}

/// Lorebooks run Weaver through `context_weaver`, which takes its vocabulary
/// as plugins.
impl context_weaver::Plugin for UserVocabulary {
    fn name(&self) -> &str {
        "lorealm_plugins"
    }

    fn register(&self, registry: &mut Registry) {
        UserVocabulary::register(self, registry);
    }
}

/// Calls into one plugin of one user.
#[derive(Clone)]
struct Caller {
    slot: Slot,
    runtime: Handle,
    handle: String,
}

impl Caller {
    async fn call<T>(
        &self,
        op: impl AsyncFnOnce(
            &mut lorealm_plugins::LoadedPlugin,
        ) -> Result<T, lorealm_plugins::PluginError>,
    ) -> Result<T, String> {
        let mut guard = self.slot.lock().await;
        match guard.as_mut() {
            Some(mounted) => mounted.call(&self.handle, op).await,
            None => Err(format!("plugin `{}` is not loaded", self.handle)),
        }
    }

    /// Writes a warning to the plugin's log, as the host.
    async fn warn(&self, message: String) {
        if let Some(mounted) = self.slot.lock().await.as_ref() {
            mounted
                .loaded
                .logs
                .host(
                    mounted.loaded.user_id,
                    &self.handle,
                    lorealm_plugins::Level::Warn,
                    message,
                )
                .await;
        }
    }

    /// Weaver callables are synchronous. They run on a blocking thread, or
    /// inline on a runtime worker, so this steps out of the runtime to wait.
    fn block_on<F: Future>(&self, future: F) -> F::Output {
        tokio::task::block_in_place(|| self.runtime.block_on(future))
    }
}

struct PluginCommand {
    call: Caller,
    signature: WeaverCommandSignature,
}

impl WeaverCommand for PluginCommand {
    fn call(
        &self,
        args: Vec<Value>,
        ctx: &mut dyn EvalContext,
        _registry: &Registry,
    ) -> Result<Option<Value>, EvalError> {
        let name = &self.signature.name;
        let args = args.iter().map(to_json).collect::<Result<Vec<_>, _>>()?;
        let local = local_name(name).to_owned();
        let mut variables = Variables(ctx);
        let result = self
            .call
            .block_on(
                self.call
                    .call(async |p| p.call_command(local, args, &mut variables).await),
            )
            .map_err(|e| host_error(name, e))?;
        result.map(|json| from_json(name, &json)).transpose()
    }

    fn signature(&self) -> WeaverCommandSignature {
        self.signature.clone()
    }
}

struct PluginTool {
    call: Caller,
    signature: WeaverCommandSignature,
    params: Vec<String>,
    conversation: Option<Snowflake>,
}

impl WeaverCommand for PluginTool {
    fn call(
        &self,
        _args: Vec<Value>,
        ctx: &mut dyn EvalContext,
        registry: &Registry,
    ) -> Result<Option<Value>, EvalError> {
        let name = &self.signature.name;
        let mut args = serde_json::Map::new();
        for param in &self.params {
            let value = ctx.resolve_variable("cmd", param)?.unwrap_or(Value::None);
            let value = weaver_to_json(&value).map_err(|e| host_error(name, e.to_string()))?;
            args.insert(param.clone(), value);
        }
        
        let rest = match ctx.resolve_variable("cmd", "rest")? {
            Some(Value::String(rest)) => rest,
            _ => String::new(),
        };
        
        let args = serde_json::Value::Object(args).to_string();
        let local = local_name(name).to_owned();
        let conversation = self.conversation.map(|id| id.0);
        let reply = self
            .call
            .block_on(
                self.call
                    .call(async move |p| p.call_tool(local, args, rest, conversation).await),
            )
            .map_err(|e| host_error(name, e))?;
        for uri in reply.images {
            registry
                .call_command("image", vec![Value::String(uri)], ctx)
                .map_err(|e| host_error(name, e.message))?;
        }
        reply.output.map(|json| from_json(name, &json)).transpose()
    }

    fn signature(&self) -> WeaverCommandSignature {
        self.signature.clone()
    }
}

fn plugin_tool_id(handle: &str, name: &str) -> Snowflake {
    // FNV-1a, which doesn't change between Rust releases the way `Hash` may.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in handle.bytes().chain(*b".").chain(name.bytes()) {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    Snowflake((hash | 1 << 63) as i64)
}

fn tool_row(owner: Snowflake, handle: &str, sig: &ToolSignature) -> UserTool {
    let epoch = chrono::DateTime::UNIX_EPOCH;
    UserTool {
        user_id: owner,
        name: sig.name.clone(),
        id: plugin_tool_id(handle, &sig.name),
        display_name: sig.display_name.clone(),
        description: sig.description.clone(),
        params: sig
            .params
            .iter()
            .map(|p| ToolParam {
                name: p.name.clone(),
                ty: param_type(p.value_type),
                description: Some(p.description.clone()).filter(|d| !d.is_empty()),
                required: p.required,
                resource: None,
            })
            .collect(),
        body: format!("$[{handle}.{}()]", sig.name),
        surface: match sig.surface {
            PluginToolSurface::Tool => ToolSurface::Tool,
            PluginToolSurface::Command => ToolSurface::Command,
            PluginToolSurface::Both => ToolSurface::Both,
        },
        enabled: true,
        created_at: epoch,
        updated_at: epoch,
    }
}

fn param_type(t: PluginParamType) -> ParamType {
    match t {
        PluginParamType::String => ParamType::String,
        PluginParamType::Number => ParamType::Number,
        PluginParamType::Bool => ParamType::Bool,
        PluginParamType::Object => ParamType::Object,
        PluginParamType::StringList => ParamType::Array(Box::new(ParamType::String)),
        PluginParamType::NumberList => ParamType::Array(Box::new(ParamType::Number)),
    }
}

/// The evaluation's variables as the plugin sees them. The host context
/// decides which exist and which may be written.
struct Variables<'a>(&'a mut dyn EvalContext);

impl CommandContext for Variables<'_> {
    fn get(&self, scope: &str, name: &str) -> Result<Option<String>, String> {
        match self.0.resolve_variable(scope, name) {
            Ok(Some(value)) => to_json(&value).map(Some).map_err(|e| e.to_string()),
            Ok(None) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&mut self, scope: &str, name: &str, value: String) -> Result<(), String> {
        let value = serde_json::from_str::<serde_json::Value>(&value)
            .map_err(|e| format!("not valid JSON: {e}"))?;
        let value = json_to_weaver(&value).map_err(|e| e.to_string())?;
        self.0
            .set_variable(scope, name, value)
            .map_err(|e| e.to_string())
    }
}

struct PluginProcessor {
    call: Caller,
    signature: WeaverProcessorSignature,
}

impl WeaverProcessor for PluginProcessor {
    fn call(&self, properties: HashMap<String, Value>) -> Result<Value, EvalError> {
        let name = format!("{}.{}", self.signature.namespace, self.signature.name);
        let properties = properties
            .iter()
            .map(|(k, v)| Ok((k.clone(), to_json(v)?)))
            .collect::<Result<Vec<_>, EvalError>>()?;
        let local = self.signature.name.clone();
        let json = self
            .call
            .block_on(
                self.call
                    .call(async move |p| p.call_processor(local, properties).await),
            )
            .map_err(|e| host_error(&name, e))?;
        from_json(&name, &json)
    }

    fn signature(&self) -> WeaverProcessorSignature {
        self.signature.clone()
    }
}

struct PluginSource {
    call: Caller,
    def: PluginSourceDef,
}

impl PluginSource {
    /// What the plugin puts in the node `node_id`. Only a node it registered
    /// reaches it: a template can still name one that a newer version of the
    /// plugin dropped, which is left out and logged.
    async fn blocks(
        &self,
        node_id: &str,
        settings: String,
        conversation: Option<i64>,
    ) -> Vec<lorealm_plugins::Block> {
        if !self.def.nodes.iter().any(|n| n.id == node_id) {
            let message = format!(
                "A template uses the node `{node_id}`, which this plugin doesn't have. It was left out."
            );
            self.call.warn(message).await;
            return Vec::new();
        }
        let node = node_id.to_owned();
        self.call
            .call(async move |p| p.resolve_source(node, settings, conversation).await)
            .await
            .unwrap_or_default()
    }
}

#[async_trait]
impl ContextSource for PluginSource {
    fn definition(&self) -> SourceDefinition {
        SourceDefinition {
            source_id: format!("{PLUGIN_SOURCE_PREFIX}{}", self.def.handle),
            name: self.def.name.clone(),
            description: self.def.description.clone(),
            source_type: SourceType::Extension {
                extension_id: self.def.handle.clone(),
            },
            nodes: self
                .def
                .nodes
                .iter()
                .map(|n| SourceNodeDefinition {
                    node_id: n.id.clone(),
                    title: n.title.clone(),
                    description: n.description.clone(),
                    icon: n.icon.clone(),
                    settings: Vec::new(),
                })
                .collect(),
        }
    }

    /// A plugin that fails contributes nothing; its log says why.
    async fn resolve(
        &self,
        node_id: &str,
        settings: &HashMap<String, serde_json::Value>,
        ctx: &ResolveContext<'_>,
    ) -> Result<Vec<ResolvedBlock>, ContextError> {
        let settings = serde_json::to_string(settings).unwrap_or_else(|_| "{}".into());
        let conversation = ctx.conversation.map(|id| id.0);
        let blocks = self.blocks(node_id, settings, conversation).await;
        Ok(blocks
            .into_iter()
            .map(|b| ResolvedBlock::atomic(role(b.role), b.content, ContentRef::Verbatim))
            .collect())
    }
}

/// `handle.name`, the key a namespaced command is registered under.
fn command_signature(handle: &str, sig: &CommandSignature) -> WeaverCommandSignature {
    WeaverCommandSignature {
        name: format!("{handle}.{}", sig.name),
        description: sig.description.clone(),
        returns: value_type(sig.returns),
        params: sig
            .params
            .iter()
            .map(|p| ParamDef {
                name: p.name.clone(),
                description: p.description.clone(),
                expected_type: p.value_type.map(value_type),
                required: p.required,
            })
            .collect(),
        mutates_context: sig.mutates_context,
    }
}

fn processor_signature(handle: &str, sig: &ProcessorSignature) -> WeaverProcessorSignature {
    WeaverProcessorSignature {
        namespace: handle.to_owned(),
        name: sig.name.clone(),
        description: sig.description.clone(),
        returns: value_type(sig.returns),
        properties: sig.properties.iter().map(property).collect(),
    }
}

fn property(p: &Param) -> PropertyDef {
    PropertyDef {
        key: p.name.clone(),
        description: p.description.clone(),
        expected_type: p.value_type.map(value_type),
        required: p.required,
    }
}

fn value_type(t: PluginValueType) -> ValueType {
    match t {
        PluginValueType::String => ValueType::String,
        PluginValueType::Number => ValueType::Number,
        PluginValueType::Bool => ValueType::Bool,
        PluginValueType::Array => ValueType::Array,
        PluginValueType::Object => ValueType::Object,
        PluginValueType::None => ValueType::None,
        PluginValueType::Any => ValueType::Any,
    }
}

fn role(role: Role) -> PromptRole {
    match role {
        Role::System => PromptRole::System,
        Role::User => PromptRole::User,
        Role::Assistant => PromptRole::Assistant,
    }
}

/// The name a plugin registered, without the handle.
fn local_name(key: &str) -> &str {
    key.split_once('.').map_or(key, |(_, name)| name)
}

fn to_json(value: &Value) -> Result<String, EvalError> {
    weaver_to_json(value)
        .map(|json| json.to_string())
        .map_err(|e| EvalError::new(EvalErrorKind::TypeError, e.to_string()))
}

fn from_json(name: &str, json: &str) -> Result<Value, EvalError> {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|v| json_to_weaver(&v).ok())
        .ok_or_else(|| host_error(name, "returned a value that isn't valid JSON".into()))
}

fn host_error(name: &str, message: String) -> EvalError {
    EvalError::new(EvalErrorKind::HostError, format!("`{name}`: {message}"))
}
