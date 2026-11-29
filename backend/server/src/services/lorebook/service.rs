use std::{collections::HashMap, sync::Arc, time::Duration};

use async_trait::async_trait;
use chrono::Utc;
use lorealm_storage::{
    Storage,
    models::{
        Lorebook, LorebookEntry, LorebookMetadata, LorebookVersionInfo, Snowflake,
        VersionedSaveMode,
    },
};
use tokio::{sync::RwLock, time::Instant};

use crate::{
    config::LorebooksConfig,
    core::CleanableService,
    errors::{ContextError, ContextType, LorebookError},
    services::{
        lorebook::{CreateLorebook, UpdateLorebook},
        snowflake::SnowflakeService,
    },
};

const DEFAULT_ENTRY_ID: &str = "new_entry";

struct EditingSession {
    version_id: Snowflake,
    last_touched: Instant,
}

pub struct LorebookService {
    storage: Arc<dyn Storage>,
    snowflake_service: Arc<SnowflakeService>,
    config: LorebooksConfig,
    editing_sessions: RwLock<HashMap<Snowflake, EditingSession>>,
}

impl LorebookService {
    pub fn new(
        storage: Arc<dyn Storage>,
        snowflake_service: Arc<SnowflakeService>,
        config: LorebooksConfig,
    ) -> Self {
        Self {
            storage,
            snowflake_service,
            config,
            editing_sessions: RwLock::new(HashMap::new()),
        }
    }

    fn edit_window(&self) -> Duration {
        Duration::from_secs(self.config.edit_session_ttl)
    }

    async fn open_session(&self, lorebook_id: Snowflake, version_id: Snowflake) {
        self.editing_sessions.write().await.insert(
            lorebook_id,
            EditingSession {
                version_id,
                last_touched: Instant::now(),
            },
        );
    }

    async fn save_edit(&self, lorebook: &mut Lorebook) -> Result<(), ContextError> {
        let open = self
            .editing_sessions
            .read()
            .await
            .get(&lorebook.id)
            .filter(|s| s.last_touched.elapsed() < self.edit_window())
            .map(|s| s.version_id);
        let mode = match open {
            Some(version_id) => {
                lorebook.current_version_id = version_id;
                VersionedSaveMode::UpdateCurrent
            }
            None => {
                lorebook.current_version_id = self.snowflake_service.generate();
                VersionedSaveMode::NewVersion
            }
        };

        self.storage.save_lorebook(lorebook, mode).await?;
        self.open_session(lorebook.id, lorebook.current_version_id)
            .await;
        Ok(())
    }

    pub async fn list_versions(
        &self,
        lorebook_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Vec<LorebookVersionInfo>, ContextError> {
        self.get_lorebook(lorebook_id, user_id).await?;
        Ok(self.storage.list_lorebook_versions(lorebook_id).await?)
    }

    pub async fn load_version(
        &self,
        lorebook_id: Snowflake,
        version_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Lorebook, ContextError> {
        self.get_lorebook(lorebook_id, user_id).await?;
        self.storage
            .get_lorebook_at_version(lorebook_id, version_id)
            .await?
            .ok_or(ContextError::NotFound(ContextType::Lorebook, lorebook_id))
    }

    pub async fn get_lorebook(
        &self,
        lorebook_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Lorebook, ContextError> {
        let lorebook = self
            .storage
            .get_lorebook(lorebook_id)
            .await?
            .ok_or(ContextError::NotFound(ContextType::Lorebook, lorebook_id))?;

        if lorebook.owner_id != user_id {
            return Err(ContextError::Lorebook(LorebookError::NotOwned(
                user_id,
                lorebook_id,
            )));
        }

        Ok(lorebook)
    }

    pub async fn create_lorebook(
        &self,
        owner_id: Snowflake,
        create: CreateLorebook,
    ) -> Result<Lorebook, ContextError> {
        let mut lorebook = context_weaver::Lorebook::new();
        lorebook.config = context_weaver::LorebookConfig {
            name: create.name.clone(),
            description: create.description.unwrap_or_default(),
            ..Default::default()
        };

        let id = self.snowflake_service.generate();
        let db_lorebook = weaver_to_db(lorebook, id, owner_id, &self.snowflake_service)?;
        self.storage
            .save_lorebook(&db_lorebook, VersionedSaveMode::NewVersion)
            .await?;
        // A new lorebook will likely be edited directly after creation.
        self.open_session(db_lorebook.id, db_lorebook.current_version_id)
            .await;
        Ok(db_lorebook)
    }

    /// Copy a lorebook with all its entries under a new id. The copy is not
    /// added to the active set.
    pub async fn duplicate_lorebook(
        &self,
        lorebook_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Lorebook, ContextError> {
        let original = self.get_lorebook(lorebook_id, user_id).await?;
        let id = self.snowflake_service.generate();
        let name = format!("{} (copy)", original.name);

        let mut config: context_weaver::LorebookConfig =
            serde_yaml::from_str(&original.config_yaml)
                .map_err(|e| ContextError::Lorebook(LorebookError::Yaml(e)))?;
        config.name = name.clone();

        let copy = Lorebook {
            id,
            owner_id: user_id,
            current_version_id: self.snowflake_service.generate(),
            name,
            description: original.description,
            config_yaml: serde_yaml::to_string(&config)
                .map_err(|e| ContextError::Lorebook(LorebookError::Yaml(e)))?,
            schema_version: original.schema_version,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            entries: original
                .entries
                .into_iter()
                .map(|entry| LorebookEntry {
                    id: self.snowflake_service.generate(),
                    lorebook_id: id,
                    ..entry
                })
                .collect(),
        };

        self.storage
            .save_lorebook(&copy, VersionedSaveMode::NewVersion)
            .await?;
        Ok(copy)
    }

    pub async fn list_lorebooks(
        &self,
        user_id: Snowflake,
    ) -> Result<Vec<LorebookMetadata>, ContextError> {
        Ok(self.storage.list_lorebooks_by_owner(user_id).await?)
    }

    pub async fn update_lorebook(
        &self,
        lorebook_id: Snowflake,
        user_id: Snowflake,
        update: UpdateLorebook,
    ) -> Result<Lorebook, ContextError> {
        let mut lorebook = self.get_lorebook(lorebook_id, user_id).await?;

        if let Some(name) = update.name {
            lorebook.name = name;
        }
        if let Some(desc) = update.description {
            lorebook.description = desc;
        }

        let mut config: context_weaver::LorebookConfig = match update.config {
            Some(c) => c,
            None => serde_yaml::from_str(&lorebook.config_yaml)
                .map_err(|e| ContextError::Lorebook(LorebookError::Yaml(e)))?,
        };
        config.name = lorebook.name.clone();
        config.description = lorebook.description.clone();
        lorebook.config_yaml = serde_yaml::to_string(&config)
            .map_err(|e| ContextError::Lorebook(LorebookError::Yaml(e)))?;

        self.save_edit(&mut lorebook).await?;
        Ok(lorebook)
    }

    pub async fn delete_lorebook(
        &self,
        lorebook_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<bool, ContextError> {
        // Make sure user owns the lorebook before deleting
        let _ = self.get_lorebook(lorebook_id, user_id).await?;

        self.editing_sessions.write().await.remove(&lorebook_id);
        Ok(self.storage.delete_lorebook(lorebook_id).await?)
    }

    pub async fn get_entry(
        &self,
        lorebook_id: Snowflake,
        user_id: Snowflake,
        entry_id: Snowflake,
    ) -> Result<LorebookEntry, ContextError> {
        let lorebook = self.get_lorebook(lorebook_id, user_id).await?;

        let entry =
            lorebook
                .entries
                .iter()
                .find(|e| e.id == entry_id)
                .ok_or(ContextError::NotFound(
                    ContextType::LorebookEntry,
                    lorebook_id,
                ))?;

        Ok(entry.clone())
    }

    pub async fn create_entry(
        &self,
        lorebook_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<LorebookEntry, ContextError> {
        let mut lorebook = self.get_lorebook(lorebook_id, user_id).await?;

        let existing_ids: std::collections::HashSet<&str> = lorebook
            .entries
            .iter()
            .map(|e| e.entry_id.as_str())
            .collect();

        let id = std::iter::once(DEFAULT_ENTRY_ID.to_string())
            .chain((1..).map(|n| format!("{DEFAULT_ENTRY_ID}_{n}")))
            .find(|candidate| !existing_ids.contains(candidate.as_str()))
            .unwrap(); // infinite iterator, always finds a free slot

        let entry = LorebookEntry {
            id: self.snowflake_service.generate(),
            lorebook_id,
            entry_id: id.clone(),
            source: default_entry_source(id),
        };

        context_weaver::Entry::parse(&entry.source, None)
            .map_err(|e| ContextError::Lorebook(LorebookError::ContextWeaver(e)))?;

        lorebook.entries.push(entry.clone());
        self.save_edit(&mut lorebook).await?;

        Ok(entry)
    }

    pub async fn update_entry(
        &self,
        lorebook_id: Snowflake,
        entry_id: Snowflake,
        user_id: Snowflake,
        source: String,
    ) -> Result<LorebookEntry, ContextError> {
        let mut lorebook = self.get_lorebook(lorebook_id, user_id).await?;

        let idx = lorebook
            .entries
            .iter()
            .position(|e| e.id == entry_id)
            .ok_or(ContextError::NotFound(ContextType::Lorebook, entry_id))?;

        // Parse the entry to ensure the content is properly formatted.
        context_weaver::Entry::parse(&source, None)
            .map_err(|e| ContextError::Lorebook(LorebookError::ContextWeaver(e)))?;

        lorebook.entries[idx].source = source;
        self.save_edit(&mut lorebook).await?;

        Ok(lorebook.entries[idx].clone())
    }

    pub async fn delete_entry(
        &self,
        lorebook_id: Snowflake,
        entry_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<(), ContextError> {
        let mut lorebook = self.get_lorebook(lorebook_id, user_id).await?;

        let idx = lorebook
            .entries
            .iter()
            .position(|e| e.id == entry_id)
            .ok_or(ContextError::NotFound(ContextType::Lorebook, entry_id))?;

        lorebook.entries.remove(idx);
        self.save_edit(&mut lorebook).await?;

        Ok(())
    }
}

fn default_entry_source(id: String) -> String {
    format!("---\nid: {id}\nname: 'New Entry'\nkeywords: []\npriority: 100\nslot: backdrop\n---\n")
}

fn entry_to_source(entry: &context_weaver::Entry) -> Result<String, ContextError> {
    // Reconstruct the .weaver file: serialized frontmatter + preserved body.
    let frontmatter = serde_yaml::to_string(&entry.meta)
        .map_err(|e| ContextError::Lorebook(LorebookError::Yaml(e)))?;
    Ok(format!("---\n{frontmatter}---\n{}", entry.source_body))
}

fn weaver_to_db(
    lb: context_weaver::Lorebook,
    id: Snowflake,
    owner_id: Snowflake,
    snowflake_gen: &SnowflakeService,
) -> Result<Lorebook, ContextError> {
    let entries = lb
        .entries_in_order()
        .map(|e| weaver_entry_to_storage(e, id, snowflake_gen))
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Lorebook {
        id,
        owner_id,
        current_version_id: snowflake_gen.generate(),
        name: lb.config.name.clone(),
        description: lb.config.description.clone(),
        config_yaml: serde_yaml::to_string(&lb.config)
            .map_err(|e| ContextError::Lorebook(LorebookError::Yaml(e)))?,
        schema_version: 1,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        entries,
    })
}

fn weaver_entry_to_storage(
    entry: &context_weaver::Entry,
    lb_id: Snowflake,
    snowflake_gen: &SnowflakeService,
) -> Result<LorebookEntry, ContextError> {
    Ok(LorebookEntry {
        id: snowflake_gen.generate(),
        lorebook_id: lb_id,
        entry_id: entry.meta.id.clone(),
        source: entry_to_source(entry)?,
    })
}

#[async_trait]
impl CleanableService for LorebookService {
    fn name(&self) -> &'static str {
        "LorebookService"
    }
    async fn clean(&self) -> usize {
        let window = self.edit_window();
        let mut sessions = self.editing_sessions.write().await;
        let before = sessions.len();
        sessions.retain(|_, s| s.last_touched.elapsed() < window);
        before - sessions.len()
    }
}
