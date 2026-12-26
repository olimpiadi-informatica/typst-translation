use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use color_eyre::eyre::Result;
use common::typst_packages::TypstPackagePayload;
use dashmap::{DashMap, DashSet};
use logging::trace_requests;
use reqwest::Client;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use tower_http::services::{ServeDir, ServeFile};

pub mod api_handlers;
pub mod auth;
pub mod config;
pub mod db_ops;
pub mod file_storage;
mod gemini;
pub mod logging;

pub use logging::init_logging;

use crate::config::AppConfig;

#[derive(Clone)]
pub struct AppState {
    db: SqlitePool,
    config: AppConfig,
    reqwest: Client,
    typst_packages: Arc<DashMap<TypstPackagePayload, axum::body::Bytes>>,
    gemini_in_flight: Arc<DashSet<i64>>,
}

fn is_sqlite_busy(err: &sqlx::Error) -> bool {
    let sqlx::Error::Database(db_err) = err else {
        return false;
    };
    db_err
        .code()
        .and_then(|c| c.parse::<i32>().ok())
        .is_some_and(|code| matches!(code & 0xff, 5 | 6))
}

pub async fn begin_immediate(
    db: &SqlitePool,
) -> std::result::Result<sqlx::Transaction<'static, sqlx::Sqlite>, common::error::Error> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut delay_ms = 5u64;
    loop {
        match db.begin_with("BEGIN IMMEDIATE").await {
            Ok(tx) => return Ok(tx),
            Err(err) if is_sqlite_busy(&err) => {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    tracing::warn!(error = ?err, "Timed out waiting for SQLite write lock");
                    return Err(common::error::Error::InternalServerError(
                        "Timed out waiting for database write lock".to_string(),
                    ));
                }
                let sleep_dur = Duration::from_millis(delay_ms).min(deadline - now);
                tokio::time::sleep(sleep_dur).await;
                delay_ms = (delay_ms * 2).min(100);
            }
            Err(err) => return Err(err.into()),
        }
    }
}

impl AppState {
    pub async fn new(config: AppConfig, db: SqlitePool) -> Result<Self> {
        Ok(Self {
            db,
            config,
            reqwest: Client::builder()
                .https_only(true)
                .connect_timeout(Duration::from_secs(10))
                .tcp_keepalive(Some(Duration::from_secs(60)))
                .timeout(Duration::from_secs(1200))
                .build()?,
            typst_packages: Arc::new(DashMap::new()),
            gemini_in_flight: Arc::new(DashSet::new()),
        })
    }

    pub fn db(&self) -> &SqlitePool {
        &self.db
    }

    pub async fn begin_immediate(
        &self,
    ) -> std::result::Result<sqlx::Transaction<'static, sqlx::Sqlite>, common::error::Error> {
        begin_immediate(&self.db).await
    }

    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    pub async fn serve(self, listen_address: std::net::SocketAddr) -> Result<()> {
        let app = self.app();

        let listener = tokio::net::TcpListener::bind(&listen_address)
            .await
            .unwrap();
        tracing::info!("listening on http://{}", &listen_address);
        axum::serve(listener, app).await?;

        Ok(())
    }

    pub fn app(self) -> Router {
        let api_router = Router::new()
            .route("/login", post(auth::login))
            .route("/admin/login", post(auth::admin_login))
            .route("/staff/login", post(auth::staff_login))
            .route("/whoami", post(auth::whoami))
            .route("/logout", post(auth::logout))
            .route(
                "/user/contestants_with_languages",
                post(api_handlers::languages::get_user_contestants),
            )
            .route(
                "/user/assign_language_to_contestant",
                post(api_handlers::languages::assign_language_to_contestant),
            )
            .route(
                "/user/toggle_language_public_status",
                post(api_handlers::languages::toggle_language_public_status),
            )
            .route(
                "/user/all_languages",
                get(api_handlers::languages::get_all_languages),
            )
            .route(
                "/user/translation_status",
                get(api_handlers::user::get_user_translation_status),
            )
            .route(
                "/user/finalize_translation",
                post(api_handlers::user::finalize_translation),
            )
            .route(
                "/user/set_translation_session_token",
                post(api_handlers::user::set_translation_session_token),
            )
            .route("/get_ai_translation", post(gemini::get_ai_translation))
            .route(
                "/tasks/{task_id}/statement_versions/latest",
                get(api_handlers::statement_versions::get_latest_statement_version),
            )
            .route(
                "/statement_version/{version_id}",
                get(api_handlers::statement_versions::get_statement_version),
            )
            .route(
                "/tasks/{task_id}/statement_versions/all",
                get(api_handlers::statement_versions::get_all_statement_versions),
            )
            .route(
                "/update_translation",
                post(api_handlers::task::update_translation),
            )
            .route("/tasks/{task_id}", get(api_handlers::task::get_task_by_id))
            .route(
                "/tasks/import",
                post(api_handlers::task::import_task)
                    .layer(DefaultBodyLimit::max(1024 * 1024 * 1024)),
            )
            .route(
                "/languages/{language_id}",
                get(api_handlers::languages::get_language_by_id),
            )
            .route(
                "/typst_packages",
                post(api_handlers::typst_packages::get_typst_package),
            )
            .route(
                "/admin/users/overview",
                get(api_handlers::admin::get_users_overview),
            )
            .route(
                "/admin/users/set_budget",
                post(api_handlers::admin::set_user_budget),
            )
            .route(
                "/admin/users/set_all_budgets",
                post(api_handlers::admin::set_all_users_budget),
            )
            .route(
                "/admin/users/toggle_contest_finalization",
                post(api_handlers::admin::toggle_user_contest_finalization),
            )
            .route(
                "/admin/users/add_language",
                post(api_handlers::admin::add_user_language),
            )
            .route(
                "/admin/users/impersonate",
                post(api_handlers::admin::impersonate_user),
            )
            .route(
                "/admin/users/update_passwords",
                post(api_handlers::admin::update_passwords_jsonl),
            )
            .route(
                "/admin/users/import",
                post(api_handlers::admin::import_users),
            )
            .route(
                "/admin/export/translations/{contest_id}",
                get(api_handlers::admin::export_translations),
            )
            .route(
                "/admin/update_task_files",
                post(api_handlers::admin::update_task_files)
                    .layer(DefaultBodyLimit::max(1024 * 1024 * 1024)),
            )
            .route(
                "/admin/create_contest",
                post(api_handlers::admin::create_contest),
            )
            .route(
                "/admin/contest/contestant/print_status",
                post(api_handlers::admin::update_contestant_print_status),
            )
            .route(
                "/admin/contestant/update",
                post(api_handlers::admin::update_contestant),
            )
            .route("/all", get(api_handlers::contest::all))
            .fallback(|| async { common::error::Error::NotFound });

        let files_router = Router::new()
            .route("/{hash}/{filename}", get(file_storage::get_file))
            .fallback(|| async { common::error::Error::NotFound });

        let spa_fallback = Router::new()
            .fallback_service(ServeFile::new("dist/index.html").precompressed_br())
            .layer(axum::middleware::from_fn(reject_missing_static_assets));

        Router::new()
            .nest("/api", api_router)
            .route("/api/", any(|| async { common::error::Error::NotFound }))
            .nest("/files", files_router)
            .route("/files/", any(|| async { common::error::Error::NotFound }))
            .fallback_service(
                ServeDir::new("dist")
                    .precompressed_br()
                    .fallback(spa_fallback),
            )
            .layer(axum::middleware::from_fn(add_response_headers))
            .layer(axum::middleware::from_fn(trace_requests))
            .with_state(self)
    }
}

fn is_static_asset_path(path: &str) -> bool {
    if path == "/cjk" || path.starts_with("/cjk/") {
        return true;
    }
    let Some(filename) = path.strip_prefix('/') else {
        return false;
    };
    if filename.contains('/') {
        return false;
    }
    let Some((_, ext)) = filename.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "js" | "mjs"
            | "wasm"
            | "css"
            | "map"
            | "ttf"
            | "otf"
            | "woff"
            | "woff2"
            | "ico"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "svg"
            | "json"
            | "br"
    )
}

fn is_content_hashed_asset(path: &str) -> bool {
    let Some(filename) = path.strip_prefix('/') else {
        return false;
    };
    if filename.contains('/') {
        return false;
    }
    let Some(stem) = filename
        .strip_suffix("_bg.wasm")
        .or_else(|| filename.strip_suffix(".js"))
        .or_else(|| filename.strip_suffix(".css"))
    else {
        return false;
    };
    let Some((_, hash)) = stem.rsplit_once('-') else {
        return false;
    };
    hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

async fn reject_missing_static_assets(req: Request, next: Next) -> Response {
    if is_static_asset_path(req.uri().path()) {
        common::error::Error::NotFound.into_response()
    } else {
        next.run(req).await
    }
}

async fn add_response_headers(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let mut response = next.run(req).await;
    let status = response.status();
    let headers = response.headers_mut();

    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));

    let is_private_endpoint = path == "/api"
        || path.starts_with("/api/")
        || path == "/files"
        || path.starts_with("/files/");

    if !headers.contains_key(header::CACHE_CONTROL) {
        let cache_control = if is_private_endpoint {
            "no-store"
        } else if (status.is_success() || status == StatusCode::NOT_MODIFIED)
            && is_content_hashed_asset(&path)
        {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(cache_control),
        );
    }

    if status == StatusCode::NOT_MODIFIED
        && !is_private_endpoint
        && !headers.contains_key(header::VARY)
    {
        headers.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    }

    response
}

pub async fn init() -> Result<SqlitePool> {
    color_eyre::install()?;

    // ignore missing .env files.
    let _ = dotenvy::dotenv();

    init_logging();
    let database_url = std::env::var("DATABASE_URL").unwrap_or("./db.sqlite".to_string());

    let connect_options = SqliteConnectOptions::from_str(&database_url)?
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(Duration::from_secs(5));
    let db = SqlitePoolOptions::new()
        .connect_with(connect_options)
        .await?;

    sqlx::migrate!().run(&db).await?;

    Ok(db)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_asset_and_content_hash_classifiers() {
        assert!(is_static_asset_path("/cjk"));
        assert!(is_static_asset_path("/cjk/NotoSans.otf"));
        assert!(is_static_asset_path("/codemirror.js"));
        assert!(is_static_asset_path("/main-9f4a7ceaf9e6cd88.css"));
        assert!(is_static_asset_path("/typst_translation_worker_bg.wasm"));
        assert!(!is_static_asset_path("/"));
        assert!(!is_static_asset_path("/task/alpha"));
        assert!(!is_static_asset_path("/task/foo.js"));

        assert!(is_content_hashed_asset("/main-9f4a7ceaf9e6cd88.css"));
        assert!(is_content_hashed_asset(
            "/typst_translation_main-fa97fe7b69f90159.js"
        ));
        assert!(is_content_hashed_asset(
            "/typst_translation_main-fa97fe7b69f90159_bg.wasm"
        ));
        assert!(!is_content_hashed_asset("/codemirror.js"));
        assert!(!is_content_hashed_asset("/typst_translation_worker.js"));
        assert!(!is_content_hashed_asset(
            "/typst_translation_worker_bg.wasm"
        ));
        assert!(!is_content_hashed_asset("/index.html"));
    }
}
