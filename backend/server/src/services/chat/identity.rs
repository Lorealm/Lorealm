use std::collections::HashMap;

use lorealm_storage::models::{AgentKind, RealmAgent, RealmCast, Snowflake, UserPersona};

use crate::{
    errors::ChatError,
    services::{
        chat::{ChatService, weaver},
        variables::{Homes, VariableContext, Variables},
    },
};

#[derive(Clone, Default)]
pub(crate) struct CastVariables {
    agents: HashMap<String, Variables>,
    unbound: Variables,
}

impl CastVariables {
    pub fn of(&self, agent: Option<&RealmAgent>) -> Variables {
        match agent {
            Some(agent) => self.agents.get(&agent.handle).cloned().unwrap_or_default(),
            None => self.unbound.clone(),
        }
    }
}

impl ChatService {
    pub(super) async fn persona_for(
        &self,
        owner: Snowflake,
        cast: &RealmCast,
        agent: Option<&RealmAgent>,
    ) -> Result<UserPersona, ChatError> {
        let pinned = agent.and_then(|a| a.persona_id).or_else(|| {
            cast.agents
                .iter()
                .find(|a| a.kind == AgentKind::Player)
                .and_then(|player| player.persona_id)
        });

        Ok(match (pinned, agent.and_then(|a| a.character_id)) {
            (Some(id), _) => self.personas.get_persona(id, owner).await?,
            (None, Some(character)) => {
                let active = self.state.get_active_persona(owner).await?;
                self.personas
                    .get_persona_for_character(owner, character, active.id)
                    .await?
            }
            (None, None) => self.state.get_active_persona(owner).await?,
        })
    }

    pub(super) async fn variables_for(
        &self,
        owner: Snowflake,
        cast: &RealmCast,
        agent: Option<&RealmAgent>,
    ) -> Variables {
        let speaking = agent.or_else(|| cast.agents.iter().find(|a| a.character_id.is_some()));

        let character = match speaking.and_then(|a| a.character_id.zip(a.char_version_id)) {
            Some((id, version)) => self
                .characters
                .load_version(id, version, owner)
                .await
                .inspect_err(|e| tracing::warn!("no char: defaults, character {id}: {e}"))
                .ok(),
            None => None,
        };

        let persona = self
            .persona_for(owner, cast, agent)
            .await
            .inspect_err(|e| tracing::warn!("no user: defaults: {e}"))
            .ok();

        let homes = Homes::new(
            speaking.map(|a| (a.handle.as_str(), a.kind == AgentKind::Player)),
            weaver::first_player(cast),
        );

        self.variables
            .snapshot(&VariableContext {
                character: character.as_ref(),
                persona: persona.as_ref(),
                cast: Some(cast),
                agent: speaking,
            })
            .with_homes(homes)
    }

    #[tracing::instrument(level = "debug", name = "chat.cast_variables", skip_all)]
    pub(crate) async fn cast_variables(&self, owner: Snowflake, cast: &RealmCast) -> CastVariables {
        let mut agents = HashMap::with_capacity(cast.agents.len());

        for agent in &cast.agents {
            agents.insert(
                agent.handle.clone(),
                self.variables_for(owner, cast, Some(agent)).await,
            );
        }

        CastVariables {
            agents,
            unbound: self.variables_for(owner, cast, None).await,
        }
    }

    pub async fn conversation_variables(
        &self,
        owner: Snowflake,
        conversation: Snowflake,
    ) -> Result<Variables, ChatError> {
        let cast = self.cast_of(conversation).await?;
        Ok(self.variables_for(owner, &cast, None).await)
    }
}
