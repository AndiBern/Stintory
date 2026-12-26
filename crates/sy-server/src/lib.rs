// SPDX-FileCopyrightText: 2026 The Stintory Contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The Stintory server (docs/ARCHITECTURE.md §9): accounts, the web UI, sync, teams
//! and sharing.
//!
//! Routes: the JSON API under `/api/v1`, everything else is the web UI
//! (`web/build`, a single-page app).

pub mod account;
pub mod admin;
pub mod auth;
pub mod cleanup;
pub mod config;
pub mod crypto;
pub mod data;
pub mod db;
pub mod devices;
pub mod error;
pub mod mcp;
pub mod oauth;
pub mod passkeys;
pub mod ratelimit;
pub mod sharing;
pub mod state;
pub mod sync;
pub mod teams;

use std::sync::Arc;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderName, HeaderValue};
use axum::routing::{delete, get, patch, post};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::TraceLayer;

use crate::config::Config;
use crate::crypto::SecretBox;
use crate::error::{ApiError, ApiResult};
use crate::state::{AppState, SharedState, audit};

/// Opens the database (migrating it), the blob store, and creates the first
/// admin if configured. `search_path` selects a schema (tests).
pub async fn init(config: Config, search_path: Option<&str>) -> ApiResult<SharedState> {
    config
        .validate()
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let db = db::pool(&config.database_url, search_path)?;
    db::wait_until_reachable(
        &db,
        &db::describe(&config.database_url),
        std::time::Duration::from_secs(config.db_wait_seconds),
    )
    .await?;
    db::migrate(&db).await?;
    let blobs = sy_store::BlobStore::open(config.data_dir.join("blobs"))?;
    let secrets = SecretBox::new(
        config
            .secret_key_bytes()
            .map_err(|e| ApiError::internal(e.to_string()))?,
    );
    let webauthn = passkeys::relying_party(&config)
        .map_err(|e| tracing::warn!("{e}; passkeys are disabled"))
        .ok();
    let state = Arc::new(AppState {
        config,
        db,
        blobs,
        secrets,
        limiter: Default::default(),
        webauthn,
        decode_slots: tokio::sync::Semaphore::new(state::DECODE_SLOTS),
        blob_writes: Default::default(),
    });
    bootstrap_admin(&state).await?;
    Ok(state)
}

/// Creates the admin from `STINTORY_ADMIN_USERNAME`/`STINTORY_ADMIN_PASSWORD` if the
/// server has no users yet.
async fn bootstrap_admin(state: &SharedState) -> ApiResult<()> {
    let (Some(name), Some(password)) = (
        state.config.admin_username.as_deref(),
        state.config.admin_password.as_deref(),
    ) else {
        return Ok(());
    };
    let db = state.conn().await?;
    let users: i64 = db
        .query_one("SELECT count(*) FROM users", &[])
        .await?
        .get(0);
    if users > 0 {
        return Ok(());
    }
    let username = auth::normalize_username(name)?;
    crypto::check_password_policy(password)
        .map_err(|e| ApiError::internal(format!("STINTORY_ADMIN_PASSWORD: {}", e.message())))?;
    let hash = crypto::hash_password(password.to_owned()).await?;
    let id = auth::create_user(&db, &username, "", &hash, true, false).await?;
    audit(
        &db,
        Some(id),
        "admin_bootstrapped",
        None,
        serde_json::json!({ "username": username }),
    )
    .await;
    tracing::info!(username, "created the first admin account");
    Ok(())
}

/// The JSON API (`/api/v1`).
fn api() -> Router<SharedState> {
    // Uploads (`/sync/blobs/{hash}`, `/import`) check their size limits
    // themselves (`sync::spool_body`): `DefaultBodyLimit` doesn't apply to
    // handlers that take the raw body.
    Router::new()
        .route("/info", get(data::info))
        // auth
        .route("/auth/status", get(auth::status))
        .route("/auth/login", post(auth::login))
        .route("/auth/login/second-factor", post(auth::second_factor))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/register", post(auth::register))
        .route("/auth/passkey/start", post(passkeys::login_start))
        .route("/auth/passkey/finish", post(passkeys::login_finish))
        .route(
            "/auth/login/second-factor/passkey/start",
            post(passkeys::second_factor_start),
        )
        .route(
            "/auth/login/second-factor/passkey/finish",
            post(passkeys::second_factor_finish),
        )
        // account
        .route("/me", get(account::me).patch(account::update_me))
        .route("/me/password", post(account::change_password))
        .route("/me/totp/setup", post(account::totp_setup))
        .route("/me/totp/confirm", post(account::totp_confirm))
        .route("/me/totp", delete(account::totp_disable))
        .route(
            "/me/recovery-codes",
            post(account::regenerate_recovery_codes),
        )
        .route("/me/sessions", get(account::sessions))
        .route("/me/passkeys", get(passkeys::list))
        .route(
            "/me/passkeys/register/start",
            post(passkeys::register_start),
        )
        .route(
            "/me/passkeys/register/finish",
            post(passkeys::register_finish),
        )
        .route("/me/passkeys/{id}", delete(passkeys::remove))
        .route("/me/sessions/{id}", delete(account::end_session))
        // admin
        .route("/admin/users", get(admin::list_users).post(admin::create))
        .route("/admin/users/{id}", patch(admin::update))
        .route(
            "/admin/settings",
            get(admin::get_settings).put(admin::put_settings),
        )
        .route("/admin/audit", get(admin::audit_log))
        // desktop clients
        .route("/device-login/approve", post(devices::approve))
        .route("/device-login/token", post(devices::token))
        .route(
            "/devices/current",
            get(devices::current).delete(devices::disconnect),
        )
        .route(
            "/me/devices",
            get(devices::my_devices).post(devices::create),
        )
        .route("/me/devices/{id}", delete(devices::revoke))
        .route("/oauth/authorize", get(oauth::authorize_info))
        .route("/oauth/approve", post(oauth::approve))
        // sync
        .route("/sync/blobs/missing", post(sync::missing_blobs))
        .route(
            "/sync/blobs/{hash}",
            get(sync::get_blob).put(sync::put_blob),
        )
        .route(
            "/sync/push",
            post(sync::push).layer(DefaultBodyLimit::max(64 << 20)),
        )
        .route("/sync/changes", get(sync::changes))
        // data
        .route("/sessions", get(data::list_sessions))
        .route(
            "/sessions/{id}",
            get(data::get_session).delete(data::delete_session),
        )
        .route("/analysis/compare", post(data::compare))
        .route("/driven-area", get(data::driven_area))
        // teams
        .route("/teams", get(teams::list).post(teams::create))
        .route(
            "/teams/{id}",
            get(teams::get).patch(teams::rename).delete(teams::delete),
        )
        .route(
            "/teams/{id}/members/{user}",
            patch(teams::update_member).delete(teams::remove_member),
        )
        .route("/teams/{id}/leave", post(teams::leave))
        .route("/teams/{id}/invites", post(teams::invite))
        .route("/teams/{id}/invites/{invite}", delete(teams::revoke_invite))
        .route("/me/invites", get(teams::my_invites))
        .route("/invites/{id}/accept", post(teams::accept_invite))
        .route("/invites/{id}/decline", post(teams::decline_invite))
        .route("/invites/link/{token}", get(teams::link_preview))
        .route("/invites/link/{token}/accept", post(teams::accept_link))
        // sharing
        .route(
            "/me/default-sharing",
            get(sharing::get_default).put(sharing::put_default),
        )
        .route(
            "/sessions/{id}/sharing",
            get(sharing::get_session_sharing).put(sharing::put_session_sharing),
        )
        .route(
            "/laps/{id}/sharing",
            get(sharing::get_lap_sharing).put(sharing::put_lap_sharing),
        )
        .route("/users/lookup", get(sharing::lookup_user))
        .route("/users/suggest", get(sharing::suggest_users))
        .route("/shared/sessions", get(sharing::list_shared))
        .route("/shared/sessions/{owner}/{id}", get(sharing::get_shared))
        .route(
            "/shared/sessions/{owner}/{id}/download",
            get(sharing::download_shared),
        )
        .route("/shared/check", post(sharing::check_foreign))
        .route("/shared/tracks", get(sharing::shared_tracks))
        .route("/reference-laps", get(sharing::reference_laps))
        .route("/import", post(data::import))
        .fallback(|| async { ApiError::not_found("API endpoint") })
}

/// The complete application.
pub fn app(state: SharedState) -> Router {
    let mut router = Router::new()
        .nest("/api/v1", api())
        // AI assistants (Model Context Protocol)
        .route(
            "/mcp",
            post(mcp::post)
                .get(mcp::not_allowed)
                .delete(mcp::not_allowed),
        )
        // OAuth for MCP clients (the consent page /oauth/authorize is the web UI's)
        .route(
            "/.well-known/oauth-protected-resource",
            get(oauth::protected_resource),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(oauth::protected_resource),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(oauth::authorization_server),
        )
        .route("/oauth/register", post(oauth::register))
        .route("/oauth/token", post(oauth::token));
    let web = &state.config.web_dir;
    if web.join("index.html").is_file() {
        // single-page app: unknown paths get index.html
        router = router
            .fallback_service(ServeDir::new(web).fallback(ServeFile::new(web.join("index.html"))));
    } else {
        tracing::warn!(dir = %web.display(), "web UI not found, serving the API only");
    }
    let header = |name: &'static str, value: &'static str| {
        SetResponseHeaderLayer::if_not_present(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        )
    };
    router
        .layer(header("x-content-type-options", "nosniff"))
        .layer(header("referrer-policy", "same-origin"))
        .layer(header("x-frame-options", "DENY"))
        .layer(header(
            "content-security-policy",
            "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'self'; form-action 'self'",
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
