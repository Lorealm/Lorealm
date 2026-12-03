use std::{
    sync::{Arc, Weak},
    time::Duration,
};

use async_trait::async_trait;
use lorealm_encryption::LocalKeyManager;
use lorealm_storage::{BlobStore, Storage, StorageManager};
use tokio::task::JoinHandle;

use crate::{
    config::{
        CharacterConfig, ConfigProvider, HostingConfig, LorebooksConfig, PluginConfig,
        SessionConfig, TokenizerConfig, UserConfig,
    },
    services::{
        blueprint::BlueprintService,
        character::CharacterService,
        chat::ChatService,
        commands::{CommandService, Generation},
        connection::ConnectionService,
        context_template::{SourceRegistry, TemplateService, builtin::register_builtin_sources},
        conversation::ConversationService,
        lorebook::LorebookService,
        module::ModuleService,
        permission::service::PermissionService,
        persona::PersonaService,
        plugins::PluginService,
        rate_limit::AuthRateLimits,
        realm::RealmService,
        session::SessionService,
        snowflake::SnowflakeService,
        state::StateService,
        tokenizer::TokenizerService,
        tools::UserToolService,
        user_widgets::UserWidgetService,
        users::UserService,
        variables::{VariableRegistry, builtin::register_builtin_providers},
    },
};

pub struct ServiceManager {
    /// A list of services which can be cleaned via a lazy routine sweep
    cleanable: Arc<Vec<Arc<dyn CleanableService>>>,
    storage: Arc<dyn Storage>,
    blob: Arc<dyn BlobStore>,
    sessions: Arc<SessionService>,
    users: Arc<UserService>,
    permissions: Arc<PermissionService>,
    characters: Arc<CharacterService>,
    context: Arc<TemplateService>,
    lorebook: Arc<LorebookService>,
    state: Arc<StateService>,
    chat: Arc<ChatService>,
    commands: Arc<CommandService>,
    persona: Arc<PersonaService>,
    connection: Arc<ConnectionService>,
    tools: Arc<UserToolService>,
    widgets: Arc<UserWidgetService>,
    tokenizers: Arc<TokenizerService>,
    realms: Arc<RealmService>,
    blueprints: Arc<BlueprintService>,
    modules: Arc<ModuleService>,
    plugins: Arc<PluginService>,
    rate_limits: Arc<AuthRateLimits>,
    snowflake: Arc<SnowflakeService>,
}

impl ServiceManager {
    pub fn new(
        storage_manager: &StorageManager,
        config: Arc<ConfigProvider>,
        key_manager: LocalKeyManager,
    ) -> Self {
        // General services
        let storage = storage_manager.storage();
        let blob = storage_manager.blob();

        let worker_id = config.get::<HostingConfig>().worker_id;
        let snowflake = Arc::new(SnowflakeService::new(worker_id));

        let http_client = reqwest::Client::new();

        // Session Service
        let sessions = Arc::new(SessionService::new(
            Arc::clone(&storage),
            Arc::clone(&snowflake),
            config.get::<SessionConfig>(),
        ));

        let users = Arc::new(UserService::new(
            Arc::clone(&storage),
            Arc::clone(&blob),
            Arc::clone(&snowflake),
            config.get::<UserConfig>(),
            Arc::clone(&sessions),
        ));

        let permissions = Arc::new(PermissionService::new(
            Arc::clone(&storage),
            Arc::clone(&snowflake),
        ));

        let characters = Arc::new(CharacterService::new(
            Arc::clone(&storage),
            Arc::clone(&blob),
            Arc::clone(&snowflake),
            config.get::<CharacterConfig>(),
        ));

        let state = Arc::new(StateService::new(Arc::clone(&storage)));

        let sources = {
            let mut registry = SourceRegistry::new();
            register_builtin_sources(&mut registry, Arc::clone(&state));
            Arc::new(registry)
        };

        // The one definition of `{{scope:name}}`, shared by every weaver host.
        let variables = {
            let mut registry = VariableRegistry::new();
            register_builtin_providers(&mut registry);
            Arc::new(registry)
        };

        let context = Arc::new(TemplateService::new(
            Arc::clone(&storage),
            Arc::clone(&snowflake),
            Arc::clone(&sources),
        ));

        let lorebook = Arc::new(LorebookService::new(
            Arc::clone(&storage),
            Arc::clone(&snowflake),
            config.get::<LorebooksConfig>(),
        ));

        let persona = Arc::new(PersonaService::new(
            Arc::clone(&storage),
            Arc::clone(&blob),
            Arc::clone(&snowflake),
        ));

        let conversation = Arc::new(ConversationService::new(
            Arc::clone(&storage),
            Arc::clone(&snowflake),
            config.get::<HostingConfig>().message_cache_mb,
        ));

        let tools = Arc::new(UserToolService::new(
            Arc::clone(&storage),
            Arc::clone(&snowflake),
        ));

        let widgets = Arc::new(UserWidgetService::new(
            Arc::clone(&storage),
            Arc::clone(&snowflake),
        ));

        let connection = Arc::new(ConnectionService::new(
            Arc::clone(&storage),
            Arc::clone(&snowflake),
            Arc::new(key_manager),
            http_client.clone(),
        ));

        let tokenizers = Arc::new(TokenizerService::new(
            Arc::clone(&storage),
            Arc::clone(&snowflake),
            Arc::clone(&blob),
            http_client.clone(),
            config.get::<TokenizerConfig>(),
        ));

        let plugins = Arc::new(PluginService::new(
            Arc::clone(&storage),
            Arc::clone(&blob),
            Arc::clone(&snowflake),
            Arc::clone(&state),
            Arc::clone(&connection),
            config.get::<PluginConfig>(),
            config
                .get::<lorealm_storage::StorageConfig>()
                .data_directory
                .join("plugins"),
        ));

        let chat = Arc::new(ChatService::new(
            Arc::clone(&storage),
            Arc::clone(&blob),
            Arc::clone(&snowflake),
            Arc::clone(&conversation),
            Arc::clone(&characters),
            Arc::clone(&state),
            Arc::clone(&persona),
            Arc::clone(&connection),
            Arc::clone(&tools),
            Arc::clone(&tokenizers),
            Arc::clone(&sources),
            Arc::clone(&variables),
            Arc::clone(&plugins),
        ));

        // Generations requires a tool body may call need an owned handle to
        // the service that runs them. A plugin's `generate` goes the same way.
        chat.set_self(Arc::downgrade(&chat));
        plugins.set_generation(Arc::downgrade(&chat) as Weak<dyn Generation>);

        let commands = Arc::new(CommandService::new(
            Arc::clone(&storage),
            Arc::clone(&conversation),
            Arc::clone(&state),
            Arc::clone(&tools),
            Arc::clone(&chat) as Arc<dyn Generation>,
            Arc::clone(&plugins),
        ));

        let realms = Arc::new(RealmService::new(
            Arc::clone(&storage),
            Arc::clone(&snowflake),
            Arc::clone(&characters),
            Arc::clone(&context),
            Arc::clone(&connection),
            Arc::clone(&persona),
            Arc::clone(&plugins),
        ));

        let modules = Arc::new(ModuleService::new(
            Arc::clone(&storage),
            Arc::clone(&snowflake),
        ));

        let blueprints = Arc::new(BlueprintService::new(
            Arc::clone(&storage),
            Arc::clone(&snowflake),
            Arc::clone(&realms),
            Arc::clone(&characters),
            Arc::clone(&context),
            Arc::clone(&persona),
            Arc::clone(&modules),
        ));

        let rate_limits = Arc::new(AuthRateLimits::new(Arc::clone(&config)));

        let cleanable: Vec<Arc<dyn CleanableService>> = vec![
            Arc::clone(&rate_limits) as Arc<dyn CleanableService>,
            Arc::clone(&characters) as Arc<dyn CleanableService>,
            Arc::clone(&lorebook) as Arc<dyn CleanableService>,
            Arc::clone(&tokenizers) as Arc<dyn CleanableService>,
            Arc::clone(&plugins) as Arc<dyn CleanableService>,
        ];

        Self {
            cleanable: Arc::new(cleanable),
            storage,
            blob,
            sessions,
            users,
            permissions,
            characters,
            context,
            lorebook,
            state,
            chat,
            commands,
            persona,
            connection,
            tools,
            widgets,
            tokenizers,
            realms,
            blueprints,
            modules,
            plugins,
            rate_limits,
            snowflake,
        }
    }

    /// Spawns a background task that sweeps every cleanable service on `interval`.
    ///
    /// The first sweep runs after one `interval` has elapsed. Returns the
    /// [`JoinHandle`] so the caller can keep it alive or abort it on shutdown.
    pub fn start_cleanup_task(&self, interval: Duration) -> JoinHandle<()> {
        let cleanable = Arc::clone(&self.cleanable);

        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.tick().await;

            tracing::info!(
                "Cleanup task started: {} systems, every {} min",
                cleanable.len(),
                interval.as_secs() / 60
            );

            loop {
                ticker.tick().await;

                let started = std::time::Instant::now();
                let mut total = 0;

                for service in cleanable.iter() {
                    let cleaned = service.clean().await;
                    total += cleaned;

                    if cleaned > 0 {
                        tracing::debug!(
                            service = service.name(),
                            cleaned,
                            "swept cleanable service"
                        );
                    }
                }

                if total > 0 {
                    tracing::info!(
                        "Cleaned {} services in {}ms",
                        total,
                        started.elapsed().as_millis()
                    );
                }
            }
        })
    }

    pub fn sessions(&self) -> &Arc<SessionService> {
        &self.sessions
    }

    pub fn storage(&self) -> &Arc<dyn Storage> {
        &self.storage
    }

    pub fn blobs(&self) -> &Arc<dyn BlobStore> {
        &self.blob
    }

    pub fn rate_limits(&self) -> &Arc<AuthRateLimits> {
        &self.rate_limits
    }

    pub fn snowflake(&self) -> &Arc<SnowflakeService> {
        &self.snowflake
    }

    pub fn users(&self) -> &Arc<UserService> {
        &self.users
    }

    pub fn permissions(&self) -> &Arc<PermissionService> {
        &self.permissions
    }

    pub fn characters(&self) -> &Arc<CharacterService> {
        &self.characters
    }

    pub fn context(&self) -> &Arc<TemplateService> {
        &self.context
    }

    pub fn lorebooks(&self) -> &Arc<LorebookService> {
        &self.lorebook
    }

    pub fn chat(&self) -> &Arc<ChatService> {
        &self.chat
    }

    pub fn commands(&self) -> &Arc<CommandService> {
        &self.commands
    }

    pub fn state(&self) -> &Arc<StateService> {
        &self.state
    }

    pub fn persona(&self) -> &Arc<PersonaService> {
        &self.persona
    }

    pub fn connections(&self) -> &Arc<ConnectionService> {
        &self.connection
    }

    pub fn tools(&self) -> &Arc<UserToolService> {
        &self.tools
    }

    pub fn widgets(&self) -> &Arc<UserWidgetService> {
        &self.widgets
    }

    pub fn tokenizers(&self) -> &Arc<TokenizerService> {
        &self.tokenizers
    }

    pub fn realm(&self) -> &Arc<RealmService> {
        &self.realms
    }

    pub fn blueprints(&self) -> &Arc<BlueprintService> {
        &self.blueprints
    }

    pub fn modules(&self) -> &Arc<ModuleService> {
        &self.modules
    }

    pub fn plugins(&self) -> &Arc<PluginService> {
        &self.plugins
    }
}

#[async_trait]
pub trait CleanableService: Send + Sync {
    /// The name of the service, used for logging
    fn name(&self) -> &'static str;
    /// Cleans the service.
    ///
    /// Returns amount of items cleaned.
    async fn clean(&self) -> usize;
}
