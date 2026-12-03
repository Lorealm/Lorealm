//! Gets the file a user imports by URL.

use std::{sync::Arc, time::Duration};

use axum::{
    Router,
    extract::{Query, State},
    http::{StatusCode, header::CONTENT_TYPE},
    response::IntoResponse,
    routing::get,
};
use lorealm_plugins::host_allowed;
use lorealm_storage::models::Snowflake;
use serde::Deserialize;
use tower_cookies::CookieManagerLayer;

use crate::{
    config::{CharacterConfig, ImportConfig},
    core::AppState,
    errors::AppError,
    extract::{AuthenticatedSession, ResolvedPermissions},
    middleware::{SessionMiddlewareState, session_auth_middleware},
    services::permission::Permissions,
};

pub(super) fn router(app_state: Arc<AppState>, middleware_state: SessionMiddlewareState) -> Router {
    Router::new()
        .route("/fetch", get(fetch_url))
        .layer(axum::middleware::from_fn_with_state(
            middleware_state,
            session_auth_middleware,
        ))
        .layer(CookieManagerLayer::new())
        .with_state(app_state)
}

#[derive(Deserialize)]
struct FetchQuery {
    url: String,
}

/// The file at a URL, for the client to import as if picked from disk.
async fn fetch_url(
    State(state): State<Arc<AppState>>,
    session: AuthenticatedSession,
    perms: ResolvedPermissions,
    Query(query): Query<FetchQuery>,
) -> Result<impl IntoResponse, AppError> {
    perms.require(Permissions::IMPORT_CONTENT)?;
    let file = fetch(&state, session.user_id, &query.url).await?;
    let mime = infer::get(&file).map_or("application/octet-stream", |kind| kind.mime_type());
    Ok(([(CONTENT_TYPE, mime)], file))
}

/// Fetches data from the url. First checks if any Plugins provide an importer for this domain,
/// if not, it tries falling back to the built-in domain whitelist.
async fn fetch(state: &AppState, user_id: Snowflake, url: &str) -> Result<Vec<u8>, AppError> {
    let Some(host) = reqwest::Url::parse(url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .and_then(|u| u.host_str().map(str::to_owned))
    else {
        return Err(AppError::request(
            StatusCode::BAD_REQUEST,
            "import.invalid_url",
            "That isn't a web link.",
        ));
    };

    if let Some(file) = state.services().plugins().import(user_id, url).await {
        // The plugin's log says why it failed.
        return file.map_err(|_| {
            AppError::request(
                StatusCode::BAD_GATEWAY,
                "import.plugin_failed",
                format!("The plugin that imports from {host} couldn't get the file."),
            )
        });
    }

    let hosts = state.config().get::<ImportConfig>().hosts;
    if !host_allowed(&hosts, url) {
        return Err(AppError::request(
            StatusCode::FORBIDDEN,
            "import.host_not_allowed",
            format!("This server doesn't allow imports from {host}."),
        ));
    }
    let limit = state.config().get::<CharacterConfig>().upload_limit_mb;
    download(hosts, url, limit).await
}

/// Downloads `url`, up to `limit_mb`. Redirects are only followed to `hosts`.
async fn download(hosts: Vec<String>, url: &str, limit_mb: usize) -> Result<Vec<u8>, AppError> {
    let failed = || {
        AppError::request(
            StatusCode::BAD_GATEWAY,
            "import.download_failed",
            "The file couldn't be downloaded.",
        )
    };
    let client = reqwest::Client::builder()
        .user_agent(concat!("Lorealm/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 5 {
                attempt.error("too many redirects")
            } else if host_allowed(&hosts, attempt.url().as_str()) {
                attempt.follow()
            } else {
                attempt.error("redirected to a host imports aren't allowed from")
            }
        }))
        .build()
        .expect("import client should build");

    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| {
            tracing::info!(
                url = %crate::telemetry::redact::url(url),
                error = %e.without_url(),
                "import download failed"
            );
            failed()
        })?;
    let limit = limit_mb << 20;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| failed())? {
        if body.len() + chunk.len() > limit {
            return Err(AppError::request(
                StatusCode::PAYLOAD_TOO_LARGE,
                "import.too_large",
                format!("The file is over {limit_mb} MB."),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use axum::{Router, response::Redirect, routing::get};

    use super::*;

    async fn serve() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let port = listener.local_addr().unwrap().port();
        let app = Router::new()
            .route("/card", get(|| async { "{}" }))
            .route("/big", get(|| async { vec![0u8; 2 << 20] }))
            .route("/to-card", get(|| async { Redirect::temporary("/card") }))
            .route(
                "/elsewhere",
                get(move || async move {
                    Redirect::temporary(&format!("http://localhost:{port}/card"))
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        host
    }

    fn code(result: Result<Vec<u8>, AppError>) -> &'static str {
        match result {
            Err(AppError::Domain { code, .. }) => code,
            other => panic!("expected an error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn downloads_and_follows_redirects_within_the_hosts() {
        let host = serve().await;
        let hosts = vec![host.clone()];

        let file = download(hosts.clone(), &format!("http://{host}/card"), 1).await;
        let redirected = download(hosts, &format!("http://{host}/to-card"), 1).await;

        assert_eq!(file.unwrap(), b"{}");
        assert_eq!(redirected.unwrap(), b"{}");
    }

    #[tokio::test]
    async fn refuses_redirects_to_other_hosts() {
        let host = serve().await;
        let url = format!("http://{host}/elsewhere");
        let localhost = host.replace("127.0.0.1", "localhost");

        let refused = download(vec![host.clone()], &url, 1).await;
        let allowed = download(vec![host, localhost], &url, 1).await;

        assert_eq!(code(refused), "import.download_failed");
        assert_eq!(allowed.unwrap(), b"{}");
    }

    #[tokio::test]
    async fn refuses_files_over_the_limit() {
        let host = serve().await;

        let result = download(vec![host.clone()], &format!("http://{host}/big"), 1).await;

        assert_eq!(code(result), "import.too_large");
    }
}
