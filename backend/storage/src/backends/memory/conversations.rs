use std::collections::HashSet;

use async_trait::async_trait;
use chrono::Utc;

use crate::{
    ConversationStorage, StorageError,
    backends::MemoryStorage,
    models::{Conversation, ConversationMessage, ConversationMetadata, MessageEdit, Snowflake},
};

#[async_trait]
impl ConversationStorage for MemoryStorage {
    async fn list_conversations(
        &self,
        user_id: Snowflake,
    ) -> Result<Vec<ConversationMetadata>, StorageError> {
        let conversations = self.conversations.read().await;
        let messages = self.messages.read().await;

        let mut result: Vec<ConversationMetadata> = conversations
            .values()
            .filter(|c| c.user_id == user_id)
            .map(|c| ConversationMetadata {
                id: c.id,
                character_id: c.character_id,
                char_version_id: c.char_version_id,
                realm_id: c.realm_id,
                title: c.title.clone(),
                length: Self::active_path_len(&messages, c.active_leaf_id),
                created_at: c.created_at,
                updated_at: c.updated_at,
            })
            .collect();

        result.sort_by_key(|x| std::cmp::Reverse(x.updated_at));
        Ok(result)
    }

    async fn get_conversation(&self, id: Snowflake) -> Result<Option<Conversation>, StorageError> {
        Ok(self.conversations.read().await.get(&id).cloned())
    }

    async fn create_conversation(
        &self,
        conversation: &Conversation,
    ) -> Result<Snowflake, StorageError> {
        self.conversations
            .write()
            .await
            .insert(conversation.id, conversation.clone());
        Ok(conversation.id)
    }

    async fn update_conversation(
        &self,
        id: Snowflake,
        title: Option<&str>,
        active_leaf_id: Option<Snowflake>,
    ) -> Result<(), StorageError> {
        let mut conversations = self.conversations.write().await;
        let conv = conversations
            .get_mut(&id)
            .ok_or_else(|| StorageError::NotFound(format!("Conversation {id} not found")))?;

        conv.title = title.map(|s| s.to_string());
        conv.active_leaf_id = active_leaf_id;
        conv.updated_at = Utc::now();
        Ok(())
    }

    async fn set_title(&self, id: Snowflake, title: Option<&str>) -> Result<(), StorageError> {
        let mut conversations = self.conversations.write().await;
        let conv = conversations
            .get_mut(&id)
            .ok_or_else(|| StorageError::NotFound(format!("Conversation {id} not found")))?;

        conv.title = title.map(str::to_string);
        conv.updated_at = Utc::now();
        Ok(())
    }

    async fn set_author_note(&self, id: Snowflake, note: &str) -> Result<(), StorageError> {
        let mut conversations = self.conversations.write().await;
        let conv = conversations
            .get_mut(&id)
            .ok_or_else(|| StorageError::NotFound(format!("Conversation {id} not found")))?;

        conv.author_note = note.to_string();
        conv.updated_at = Utc::now();
        Ok(())
    }

    async fn delete_conversation(&self, id: Snowflake) -> Result<bool, StorageError> {
        let removed = self.conversations.write().await.remove(&id).is_some();
        if removed {
            let deleted: HashSet<Snowflake> = {
                let mut messages = self.messages.write().await;
                let deleted = messages
                    .values()
                    .filter(|m| m.conversation_id == id)
                    .map(|m| m.id)
                    .collect();
                messages.retain(|_, m| m.conversation_id != id);
                deleted
            };
            self.forget_messages(&deleted).await;
            self.conversation_revisions.write().await.remove(&id);
            self.conversation_casts.write().await.remove(&id);
        }
        Ok(removed)
    }

    async fn add_message(&self, message: &ConversationMessage) -> Result<Snowflake, StorageError> {
        {
            let conversations = self.conversations.read().await;
            if !conversations.contains_key(&message.conversation_id) {
                return Err(StorageError::NotFound(format!(
                    "Conversation {} not found",
                    message.conversation_id
                )));
            }
        }

        self.messages
            .write()
            .await
            .insert(message.id, message.clone());

        if let Some(conv) = self
            .conversations
            .write()
            .await
            .get_mut(&message.conversation_id)
        {
            conv.updated_at = Utc::now();
        }

        Ok(message.id)
    }

    async fn set_active_leaf(
        &self,
        conversation_id: Snowflake,
        leaf: Option<Snowflake>,
    ) -> Result<(), StorageError> {
        if let Some(conv) = self.conversations.write().await.get_mut(&conversation_id) {
            conv.active_leaf_id = leaf;
            conv.updated_at = Utc::now();
        };
        Ok(())
    }

    async fn append_and_advance(
        &self,
        message: &ConversationMessage,
    ) -> Result<Snowflake, StorageError> {
        {
            let conversations = self.conversations.read().await;
            if !conversations.contains_key(&message.conversation_id) {
                return Err(StorageError::NotFound(format!(
                    "Conversation {} not found",
                    message.conversation_id
                )));
            }
        }

        self.messages
            .write()
            .await
            .insert(message.id, message.clone());

        if let Some(conv) = self
            .conversations
            .write()
            .await
            .get_mut(&message.conversation_id)
        {
            conv.active_leaf_id = Some(message.id);
            conv.updated_at = Utc::now();
        }

        Ok(message.id)
    }

    async fn get_message(
        &self,
        id: Snowflake,
    ) -> Result<Option<ConversationMessage>, StorageError> {
        Ok(self.messages.read().await.get(&id).cloned())
    }

    async fn list_messages(
        &self,
        conversation_id: Snowflake,
    ) -> Result<Vec<ConversationMessage>, StorageError> {
        let messages = self.messages.read().await;
        Ok(messages
            .values()
            .filter(|m| m.conversation_id == conversation_id)
            .cloned()
            .collect())
    }

    async fn get_children(
        &self,
        conversation_id: Snowflake,
        parent: Option<Snowflake>,
    ) -> Result<Vec<ConversationMessage>, StorageError> {
        let messages = self.messages.read().await;
        let mut children: Vec<ConversationMessage> = messages
            .values()
            .filter(|m| m.conversation_id == conversation_id && m.parent == parent)
            .cloned()
            .collect();

        children.sort_by_key(|m| m.order);
        Ok(children)
    }

    async fn get_active_path(
        &self,
        conversation_id: Snowflake,
    ) -> Result<Vec<ConversationMessage>, StorageError> {
        let leaf = {
            let conversations = self.conversations.read().await;
            match conversations.get(&conversation_id) {
                Some(c) => c.active_leaf_id,
                None => return Ok(Vec::new()),
            }
        };

        let messages = self.messages.read().await;
        let mut path = Vec::new();
        let mut current = leaf;
        while let Some(id) = current {
            match messages.get(&id) {
                Some(m) => {
                    current = m.parent;
                    path.push(m.clone());
                }
                None => break,
            }
        }

        path.reverse();
        Ok(path)
    }

    async fn get_path_to(
        &self,
        conversation_id: Snowflake,
        message_id: Snowflake,
    ) -> Result<Vec<ConversationMessage>, StorageError> {
        let messages = self.messages.read().await;

        let seed = match messages.get(&message_id) {
            Some(m) if m.conversation_id == conversation_id => m,
            _ => return Ok(Vec::new()),
        };

        let mut path = vec![seed.clone()];
        let mut current = seed.parent;
        while let Some(id) = current {
            match messages.get(&id) {
                Some(m) => {
                    current = m.parent;
                    path.push(m.clone());
                }
                None => break,
            }
        }

        path.reverse();
        Ok(path)
    }

    async fn update_message(&self, id: Snowflake, edit: &MessageEdit) -> Result<(), StorageError> {
        let mut messages = self.messages.write().await;
        let message = messages
            .get_mut(&id)
            .ok_or_else(|| StorageError::NotFound(format!("Message {id} not found")))?;

        if let Some(content) = &edit.content {
            message.content = content.clone();
        }
        if let Some(metadata) = &edit.metadata {
            message.metadata = metadata.clone();
        }
        message.updated_at = Utc::now();
        Ok(())
    }

    async fn conversation_revision(&self, id: Snowflake) -> Result<Option<i64>, StorageError> {
        if !self.conversations.read().await.contains_key(&id) {
            return Ok(None);
        }
        Ok(Some(
            self.conversation_revisions
                .read()
                .await
                .get(&id)
                .copied()
                .unwrap_or(0),
        ))
    }

    async fn bump_conversation_revision(&self, id: Snowflake) -> Result<Option<i64>, StorageError> {
        if !self.conversations.read().await.contains_key(&id) {
            return Ok(None);
        }
        let mut revisions = self.conversation_revisions.write().await;
        let revision = revisions.entry(id).or_default();
        *revision += 1;
        Ok(Some(*revision))
    }

    async fn get_message_context(
        &self,
        message_id: Snowflake,
    ) -> Result<Option<serde_json::Value>, StorageError> {
        Ok(self.message_contexts.read().await.get(&message_id).cloned())
    }

    async fn put_message_context(
        &self,
        message_id: Snowflake,
        context: &serde_json::Value,
    ) -> Result<(), StorageError> {
        if !self.messages.read().await.contains_key(&message_id) {
            return Err(StorageError::NotFound(format!(
                "Message {message_id} not found"
            )));
        }
        self.message_contexts
            .write()
            .await
            .insert(message_id, context.clone());
        Ok(())
    }

    async fn delete_message(&self, id: Snowflake) -> Result<bool, StorageError> {
        let conversation_id;
        let deleted: HashSet<Snowflake>;
        {
            let mut messages = self.messages.write().await;
            let Some(target) = messages.get(&id) else {
                return Ok(false);
            };
            conversation_id = target.conversation_id;

            let subtree = Self::collect_subtree(&messages, id);
            for m in &subtree {
                messages.remove(m);
            }
            deleted = subtree.into_iter().collect();
        }
        self.forget_messages(&deleted).await;

        let mut conversations = self.conversations.write().await;
        if let Some(conv) = conversations.get_mut(&conversation_id)
            && conv
                .active_leaf_id
                .is_some_and(|leaf| deleted.contains(&leaf))
        {
            conv.active_leaf_id = None;
        }

        Ok(true)
    }
}
