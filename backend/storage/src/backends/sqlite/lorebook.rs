use crate::models::extract_book_version;
use async_trait::async_trait;
use sqlx::Row;

use crate::error::StorageError;
use crate::models::{
    Lorebook, LorebookEntry, LorebookMetadata, LorebookVersionInfo, Snowflake, VersionedSaveMode,
};
use crate::storage::LorebookStorage;

use super::{NOW, SqliteStorage};

#[async_trait]
impl LorebookStorage for SqliteStorage {
    async fn get_lorebook(&self, id: Snowflake) -> Result<Option<Lorebook>, StorageError> {
        let mut book = match sqlx::query_as::<_, Lorebook>(
            "SELECT id, owner_id, current_version_id, name, description, config_yaml,
                    schema_version, created_at, updated_at
             FROM lorebooks WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        {
            Some(b) => b,
            None => return Ok(None),
        };

        book.entries = sqlx::query_as::<_, LorebookEntry>(
            "SELECT id, lorebook_id, entry_id, source
             FROM lorebook_entries WHERE lorebook_id = $1 ORDER BY entry_id",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;

        Ok(Some(book))
    }

    async fn get_lorebook_at_version(
        &self,
        id: Snowflake,
        version_id: Snowflake,
    ) -> Result<Option<Lorebook>, StorageError> {
        let snapshot: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT snapshot FROM lorebook_versions WHERE lorebook_id = $1 AND id = $2",
        )
        .bind(id)
        .bind(version_id)
        .fetch_optional(&self.pool)
        .await?;

        match snapshot {
            None => Ok(None),
            Some(v) => {
                let mut book: Lorebook = serde_json::from_value(v)?;
                book.current_version_id = version_id;
                Ok(Some(book))
            }
        }
    }

    async fn list_lorebooks_by_owner(
        &self,
        user_id: Snowflake,
    ) -> Result<Vec<LorebookMetadata>, StorageError> {
        let rows = sqlx::query(
            "SELECT id, owner_id, name, description,
                    (SELECT COUNT(*) FROM lorebook_entries e
                     WHERE e.lorebook_id = lorebooks.id) AS entry_count
             FROM lorebooks WHERE owner_id = $1 ORDER BY updated_at DESC",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;

        rows.iter()
            .map(|row| {
                Ok(LorebookMetadata {
                    id: row.try_get("id")?,
                    owner_id: row.try_get("owner_id")?,
                    name: row.try_get("name")?,
                    description: row.try_get("description")?,
                    entry_count: row.try_get::<i64, _>("entry_count")? as usize,
                })
            })
            .collect()
    }

    async fn save_lorebook(
        &self,
        lorebook: &Lorebook,
        mode: VersionedSaveMode,
    ) -> Result<Snowflake, StorageError> {
        let mut tx = self.pool.begin().await?;

        sqlx::query(&format!(
            "INSERT INTO lorebooks
                (id, owner_id, current_version_id, name, description, config_yaml,
                 schema_version, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, {NOW}, {NOW})
             ON CONFLICT (id) DO UPDATE SET
                owner_id           = EXCLUDED.owner_id,
                current_version_id = EXCLUDED.current_version_id,
                name               = EXCLUDED.name,
                description        = EXCLUDED.description,
                config_yaml        = EXCLUDED.config_yaml,
                schema_version     = EXCLUDED.schema_version,
                updated_at         = {NOW}"
        ))
        .bind(lorebook.id)
        .bind(lorebook.owner_id)
        .bind(lorebook.current_version_id)
        .bind(&lorebook.name)
        .bind(&lorebook.description)
        .bind(&lorebook.config_yaml)
        .bind(lorebook.schema_version)
        .execute(&mut *tx)
        .await?;

        sqlx::query("DELETE FROM lorebook_entries WHERE lorebook_id = $1")
            .bind(lorebook.id)
            .execute(&mut *tx)
            .await?;

        for entry in &lorebook.entries {
            sqlx::query(
                "INSERT INTO lorebook_entries (id, lorebook_id, entry_id, source)
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(entry.id)
            .bind(lorebook.id)
            .bind(&entry.entry_id)
            .bind(&entry.source)
            .execute(&mut *tx)
            .await?;
        }

        let snapshot = serde_json::to_value(lorebook)?;
        let book_version = extract_book_version(&lorebook.config_yaml);

        match mode {
            VersionedSaveMode::NewVersion => {
                let next_version_num: i32 = sqlx::query_scalar(
                    "SELECT COALESCE(MAX(version_num), 0) + 1
                     FROM lorebook_versions WHERE lorebook_id = $1",
                )
                .bind(lorebook.id)
                .fetch_one(&mut *tx)
                .await?;

                sqlx::query(
                    "INSERT INTO lorebook_versions
                        (id, lorebook_id, version_num, book_version, snapshot)
                     VALUES ($1, $2, $3, $4, $5)",
                )
                .bind(lorebook.current_version_id)
                .bind(lorebook.id)
                .bind(next_version_num)
                .bind(&book_version)
                .bind(&snapshot)
                .execute(&mut *tx)
                .await?;
            }
            VersionedSaveMode::UpdateCurrent => {
                let affected = sqlx::query(
                    "UPDATE lorebook_versions SET book_version = $3, snapshot = $4
                     WHERE id = $1 AND lorebook_id = $2",
                )
                .bind(lorebook.current_version_id)
                .bind(lorebook.id)
                .bind(&book_version)
                .bind(&snapshot)
                .execute(&mut *tx)
                .await?
                .rows_affected();

                if affected == 0 {
                    return Err(StorageError::NotFound(format!(
                        "save_lorebook: version '{}' not found for in-place update",
                        lorebook.current_version_id
                    )));
                }
            }
        }

        tx.commit().await?;
        Ok(lorebook.current_version_id)
    }

    async fn delete_lorebook(&self, id: Snowflake) -> Result<bool, StorageError> {
        // Relies on ON DELETE CASCADE for entries, versions, and sessions.
        let res = sqlx::query("DELETE FROM lorebooks WHERE id = $1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    async fn list_lorebook_versions(
        &self,
        id: Snowflake,
    ) -> Result<Vec<LorebookVersionInfo>, StorageError> {
        let versions = sqlx::query_as::<_, LorebookVersionInfo>(
            "SELECT id, version_num, book_version, created_at
             FROM lorebook_versions WHERE lorebook_id = $1 ORDER BY version_num DESC",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        Ok(versions)
    }

    async fn restore_lorebook_version(
        &self,
        id: Snowflake,
        version_id: Snowflake,
        new_version_id: Snowflake,
    ) -> Result<Snowflake, StorageError> {
        let mut restored = self
            .get_lorebook_at_version(id, version_id)
            .await?
            .ok_or_else(|| {
                StorageError::NotFound(format!(
                    "lorebook {id} has no version {version_id} to restore"
                ))
            })?;

        restored.current_version_id = new_version_id;
        self.save_lorebook(&restored, VersionedSaveMode::NewVersion)
            .await
    }

    async fn list_enabled_lorebooks(
        &self,
        user_id: Snowflake,
    ) -> Result<Vec<Snowflake>, StorageError> {
        let ids: Vec<Snowflake> = sqlx::query_scalar(
            "SELECT lorebook_id FROM enabled_lorebooks WHERE user_id = $1 ORDER BY position",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;

        Ok(ids)
    }

    async fn set_enabled_lorebooks(
        &self,
        user_id: Snowflake,
        ordered: &[Snowflake],
    ) -> Result<(), StorageError> {
        let mut tx = self.pool.begin().await?;

        sqlx::query("DELETE FROM enabled_lorebooks WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;

        for (position, lorebook_id) in ordered.iter().enumerate() {
            sqlx::query(
                "INSERT INTO enabled_lorebooks (user_id, lorebook_id, position) \
                 VALUES ($1, $2, $3)",
            )
            .bind(user_id)
            .bind(*lorebook_id)
            .bind(position as i32)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(())
    }
}
