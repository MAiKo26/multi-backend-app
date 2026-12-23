pub mod activity;
pub mod auth;
pub mod chat;
pub mod config;
pub mod db;
pub mod email;
pub mod error;
pub mod extract;
pub mod handlers;
pub mod models;
pub mod state;
pub mod upload;
pub mod validation;

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::Response;
use axum::routing::{get, post, put};
use tower_governor::GovernorError;
use tower_governor::GovernorLayer;
use tower_governor::governor::GovernorConfigBuilder;
use tower_governor::key_extractor::SmartIpKeyExtractor;
use tower_http::cors::{CorsLayer, ExposeHeaders};
use tower_http::services::ServeDir;
use tower_http::trace::TraceLayer;

use crate::error::AppError;
use crate::handlers::{
    activity as activity_handlers, auth as auth_handlers, chat as chat_handlers,
    profile as profile_handlers, projects as project_handlers, tasks as task_handlers,
    teams as team_handlers, upload as upload_handlers, users as user_handlers,
};
use crate::state::AppState;

/// Max request body size (slightly above the 10 MB upload limit so our own check can report it).
const MAX_BODY_SIZE: usize = 12 * 1024 * 1024;

/// Fallback for unknown routes, matching Express' `{ "message": "Route not found" }`.
async fn not_found() -> AppError {
    AppError::not_found("Route not found")
}

fn rate_limit_response(error: GovernorError, message: &'static str) -> Response {
    let (status, headers) = match &error {
        GovernorError::TooManyRequests { headers, .. } => {
            (StatusCode::TOO_MANY_REQUESTS, headers.clone())
        }
        GovernorError::UnableToExtractKey => (StatusCode::INTERNAL_SERVER_ERROR, None),
        GovernorError::Other { code, headers, .. } => (*code, headers.clone()),
    };

    let body = Body::from(serde_json::json!({ "message": message }).to_string());
    let mut response = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)
        .expect("static response parts are valid");

    if let Some(headers) = headers {
        *response.headers_mut() = headers;
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
    }
    response
}

/// Build the complete application router.
///
/// Rate limits mirror Express (`express-rate-limit`):
/// - global API limiter: 10,000 requests per 10 minutes per IP
/// - auth limiter: 20 requests per hour per IP (layered on top of the API limiter)
///
/// `tower_governor` is a token bucket, so we translate the window/max pair into
/// `period = window / max` and `burst_size = max`.
pub fn build_router(state: AppState) -> Router {
    let cors_origin = state
        .config
        .cors_origin
        .parse::<HeaderValue>()
        .unwrap_or_else(|_| {
            tracing::warn!(
                origin = %state.config.cors_origin,
                "Invalid CORS_ORIGIN, falling back to http://localhost:5173"
            );
            HeaderValue::from_static("http://localhost:5173")
        });
    let upload_dir = state.config.upload_dir.clone();

    let cors = CorsLayer::new()
        .allow_origin(cors_origin)
        .allow_credentials(true)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::ACCEPT,
            header::ORIGIN,
        ])
        .expose_headers(ExposeHeaders::from([header::CONTENT_LENGTH]));

    let mut api_builder = GovernorConfigBuilder::default().key_extractor(SmartIpKeyExtractor);
    api_builder
        .period(Duration::from_millis(60))
        .burst_size(10_000);
    let api_config = api_builder
        .finish()
        .expect("API rate limit config is non-zero");
    let api_layer = GovernorLayer::new(api_config).error_handler(|error| {
        rate_limit_response(error, "Too many requests, please try again later")
    });

    let mut auth_builder = GovernorConfigBuilder::default().key_extractor(SmartIpKeyExtractor);
    auth_builder.period(Duration::from_secs(180)).burst_size(20);
    let auth_config = auth_builder
        .finish()
        .expect("auth rate limit config is non-zero");
    let auth_layer = GovernorLayer::new(auth_config).error_handler(|error| {
        rate_limit_response(error, "Too many login attempts, please try again later")
    });

    let auth_routes = Router::new()
        .route("/auth/register", post(auth_handlers::register))
        .route("/auth/login", post(auth_handlers::login))
        .route("/auth/logout", post(auth_handlers::logout))
        .route(
            "/auth/register/verification",
            post(auth_handlers::verify_email),
        )
        .route(
            "/auth/password-reset",
            post(auth_handlers::request_password_reset),
        )
        .route(
            "/auth/password-reset/verification",
            post(auth_handlers::verify_reset_token),
        )
        .route(
            "/auth/password-reset/confirmation",
            post(auth_handlers::reset_password),
        )
        .layer(auth_layer);

    let api_routes = Router::new()
        // Users
        .route(
            "/users",
            get(user_handlers::get_users).post(user_handlers::create_user),
        )
        .route(
            "/users/byteam/{team_id}",
            get(user_handlers::get_users_by_team),
        )
        .route("/users/online", get(user_handlers::get_online_users))
        .route(
            "/users/bysession/{session}",
            get(user_handlers::get_user_by_session),
        )
        .route(
            "/users/{id}",
            get(user_handlers::get_user)
                .patch(user_handlers::update_user)
                .delete(user_handlers::delete_user),
        )
        // Teams (admin-only mutations inside handlers)
        .route(
            "/teams",
            get(team_handlers::get_all_teams).post(team_handlers::create_team),
        )
        .route(
            "/teams/{id}",
            put(team_handlers::update_team).delete(team_handlers::delete_team),
        )
        .route("/teams/members", post(team_handlers::add_team_member))
        .route(
            "/teams/byuser/{email}",
            get(team_handlers::get_teams_by_user),
        )
        // Projects (`{id}` is a team ID on GET and a project ID on DELETE; Axum requires
        // one parameter name per path position, so both handlers use `Path<String>` + `id`).
        .route(
            "/projects/{id}",
            get(project_handlers::get_projects_by_team).delete(project_handlers::delete_project),
        )
        .route("/projects", post(project_handlers::create_project))
        .route(
            "/projects/members",
            post(project_handlers::add_project_member),
        )
        // Tasks
        .route(
            "/tasks",
            get(task_handlers::get_all_tasks).post(task_handlers::create_task),
        )
        .route(
            "/tasks/project/{project_id}",
            get(task_handlers::get_tasks_by_project),
        )
        .route(
            "/tasks/{task_id}",
            put(task_handlers::update_task).delete(task_handlers::delete_task),
        )
        .route(
            "/tasks/comments/{task_id}",
            post(task_handlers::add_comment),
        )
        .route("/tasks/star/{task_id}", post(task_handlers::toggle_star))
        // Profile
        .route(
            "/profile",
            get(profile_handlers::get_profile).put(profile_handlers::update_profile),
        )
        .route("/profile/password", put(profile_handlers::update_password))
        .route("/profile/settings", put(profile_handlers::update_settings))
        // Activity
        .route("/activity", get(activity_handlers::get_all_activities))
        .route(
            "/activity/user/{email}",
            get(activity_handlers::get_activity_by_email),
        )
        // Chat
        .route(
            "/chat/history/{room_id}",
            get(chat_handlers::get_history_messages),
        )
        .route("/chat", get(chat_handlers::chat_general))
        .route("/chat/", get(chat_handlers::chat_general))
        .route("/chat/{room_id}", get(chat_handlers::chat_room))
        // Upload
        .route("/upload/avatar", post(upload_handlers::upload_avatar));

    api_routes
        .merge(auth_routes)
        .layer(api_layer)
        .layer(cors)
        .layer(DefaultBodyLimit::max(MAX_BODY_SIZE))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
        .nest_service("/uploads", ServeDir::new(upload_dir))
        .fallback(not_found)
}
