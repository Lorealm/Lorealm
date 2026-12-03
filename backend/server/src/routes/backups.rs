//! Manual whole-server backups.

use std::sync::Arc;

use axum::{Json, Router, extract::State, routing::post};
use lorealm_storage::StorageConfig;
use serde_json::{Value, json};
use tower_cookies::CookieManagerLayer;

use crate::{
    core::AppState,
    errors::AppError,
    extract::{AuthenticatedSession, ResolvedPermissions},
    middleware::{SessionMiddlewareState, session_csrf_middleware},
    services::{backup, permission::Permissions},
};

pub(super) fn router(app_state: Arc<AppState>, middleware_state: SessionMiddlewareState) -> Router {
    Router::new()
        .route("/", post(create))
        .layer(axum::middleware::from_fn_with_state(
            middleware_state,
            session_csrf_middleware,
        ))
        .layer(CookieManagerLayer::new())
        .with_state(app_state)
}

/// Back up the server now. Responds with the backup's folder name.
async fn create(
    State(state): State<Arc<AppState>>,
    _session: AuthenticatedSession,
    perms: ResolvedPermissions,
) -> Result<Json<Value>, AppError> {
    perms.require(Permissions::MANAGE_SERVER)?;
    let storage = state.config().get::<StorageConfig>();
    let path = backup::create(&storage, state.config().path(), "manual")
        .await
        .map_err(|e| AppError::Internal {
            internal: format!("backup failed: {e:#}").into(),
        })?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    Ok(Json(json!({ "name": name })))
}
