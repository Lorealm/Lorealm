use crate::error::StorageError;
use crate::models::{CreateSession, Session, Snowflake};
use crate::storage::SessionStorage;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::CachedStorage;

/// Sessions are deliberately NOT cached
#[async_trait]
impl SessionStorage for CachedStorage {
    async fn create_session(&self, input: &CreateSession) -> Result<Session, StorageError> {
        self.backend.create_session(input).await
    }

    async fn get_session_by_token(&self, token: &str) -> Result<Option<Session>, StorageError> {
        self.backend.get_session_by_token(token).await
    }

    async fn delete_session(&self, token: &str) -> Result<bool, StorageError> {
        self.backend.delete_session(token).await
    }

    async fn delete_user_sessions(&self, user_id: Snowflake) -> Result<u64, StorageError> {
        self.backend.delete_user_sessions(user_id).await
    }

    async fn list_user_sessions(&self, user_id: Snowflake) -> Result<Vec<Session>, StorageError> {
        self.backend.list_user_sessions(user_id).await
    }

    async fn cleanup_expired(&self) -> Result<u64, StorageError> {
        self.backend.cleanup_expired().await
    }

    async fn rotate_session_token(
        &self,
        session_id: Snowflake,
        new_token_hash: &str,
        old_token_hash: &str,
        grace_expires_at: DateTime<Utc>,
        new_expires_at: Option<DateTime<Utc>>,
    ) -> Result<(), StorageError> {
        self.backend
            .rotate_session_token(
                session_id,
                new_token_hash,
                old_token_hash,
                grace_expires_at,
                new_expires_at,
            )
            .await
    }

    async fn extend_session(
        &self,
        session_id: Snowflake,
        new_expires_at: DateTime<Utc>,
    ) -> Result<(), StorageError> {
        self.backend
            .extend_session(session_id, new_expires_at)
            .await
    }

    async fn revoke_session(&self, id: Snowflake) -> Result<(), StorageError> {
        self.backend.revoke_session(id).await
    }

    async fn revoke_all_user_sessions(&self, user_id: Snowflake) -> Result<u64, StorageError> {
        self.backend.revoke_all_user_sessions(user_id).await
    }

    async fn rotate_csrf_token(
        &self,
        session_id: Snowflake,
        new_csrf_hash: &str,
    ) -> Result<(), StorageError> {
        self.backend
            .rotate_csrf_token(session_id, new_csrf_hash)
            .await
    }

    async fn increment_request_count(&self, session_id: Snowflake) -> Result<i32, StorageError> {
        self.backend.increment_request_count(session_id).await
    }
}
