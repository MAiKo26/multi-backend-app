use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgPool};

use crate::auth::AuthUser;
use crate::auth::password;
use crate::error::{AppError, is_foreign_key_violation, is_unique_violation};
use crate::extract::ApiJson;
use crate::models::{Profile, User, UserSettings};
use crate::state::AppState;
use crate::user_columns;
use crate::validation::{is_valid_email, normalize_email};

pub(crate) async fn fetch_user(pool: &PgPool, email: &str) -> Result<Option<User>, AppError> {
    Ok(sqlx::query_as::<_, User>(concat!(
        "SELECT ",
        user_columns!(),
        " FROM users WHERE email = $1"
    ))
    .bind(email)
    .fetch_optional(pool)
    .await?)
}

pub(crate) async fn fetch_profile(pool: &PgPool, email: &str) -> Result<Option<Profile>, AppError> {
    let Some(user) = fetch_user(pool, email).await? else {
        return Ok(None);
    };
    let user_settings = sqlx::query_as::<_, UserSettings>(
        "SELECT user_email, email_digest, task_reminders FROM user_settings \
         WHERE user_email = $1",
    )
    .bind(email)
    .fetch_optional(pool)
    .await?;

    Ok(Some(Profile {
        user,
        user_settings,
    }))
}

#[derive(Debug, FromRow, serde::Serialize)]
pub struct OnlineUser {
    pub email: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateUserRequest {
    pub email: String,
    pub password: String,
    pub name: String,
    #[serde(default)]
    pub phone_number: Option<String>,
    #[serde(default, alias = "avatarUrl")]
    pub avatar: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub is_verified: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateUserRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub phone_number: Option<String>,
    #[serde(default, alias = "avatarUrl")]
    pub avatar: Option<String>,
}

/// `GET /users`
pub async fn get_users(
    State(state): State<AppState>,
    _user: AuthUser,
) -> Result<Json<Vec<User>>, AppError> {
    let users = sqlx::query_as::<_, User>(concat!(
        "SELECT ",
        user_columns!(),
        " FROM users ORDER BY email"
    ))
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(users))
}

/// `GET /users/byteam/:teamId`
pub async fn get_users_by_team(
    State(state): State<AppState>,
    Path(team_id): Path<String>,
    _user: AuthUser,
) -> Result<Json<Vec<User>>, AppError> {
    let team_id: i32 = team_id
        .parse()
        .map_err(|_| AppError::bad_request("invalid team ID"))?;

    let users = sqlx::query_as::<_, User>(concat!(
        "SELECT ",
        user_columns!(),
        " FROM users \
         WHERE email IN (SELECT email FROM team_members WHERE team_id = $1) \
         ORDER BY email"
    ))
    .bind(team_id)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(users))
}

/// `GET /users/online` — returns `[{ "email": "..." }]`, matching the frontend + Express shape.
pub async fn get_online_users(
    State(state): State<AppState>,
    _user: AuthUser,
) -> Result<Json<Vec<OnlineUser>>, AppError> {
    let users = sqlx::query_as::<_, OnlineUser>(
        "SELECT DISTINCT email FROM sessions WHERE expires_at > $1 ORDER BY email",
    )
    .bind(Utc::now().naive_utc())
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(users))
}

/// `GET /users/bysession/:session`
pub async fn get_user_by_session(
    State(state): State<AppState>,
    Path(session): Path<String>,
    _user: AuthUser,
) -> Result<Json<User>, AppError> {
    let user = sqlx::query_as::<_, User>(concat!(
        "SELECT ",
        user_columns!(),
        " FROM users \
         WHERE email = (SELECT email FROM sessions WHERE session_id = $1 AND expires_at > $2)"
    ))
    .bind(&session)
    .bind(Utc::now().naive_utc())
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::unauthorized("Invalid session"))?;
    Ok(Json(user))
}

/// `GET /users/:id` — `:id` is the user's email (schema has email as primary key).
pub async fn get_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    _user: AuthUser,
) -> Result<Json<User>, AppError> {
    let email = normalize_email(&id);
    let user = fetch_user(&state.pool, &email)
        .await?
        .ok_or_else(|| AppError::not_found("user not found"))?;
    Ok(Json(user))
}

/// `POST /users`
pub async fn create_user(
    State(state): State<AppState>,
    _user: AuthUser,
    ApiJson(payload): ApiJson<CreateUserRequest>,
) -> Result<(StatusCode, Json<User>), AppError> {
    let email = normalize_email(&payload.email);
    let name = payload.name.trim().to_string();

    if email.is_empty() || payload.password.is_empty() || name.is_empty() {
        return Err(AppError::bad_request(
            "email, password, and name are required",
        ));
    }
    if !is_valid_email(&email) {
        return Err(AppError::bad_request("Invalid email address"));
    }
    if payload.password.len() < 6 {
        return Err(AppError::bad_request(
            "Password must be at least 6 characters",
        ));
    }

    let role = payload.role.unwrap_or_else(|| "user".to_string());
    if role != "user" && role != "admin" {
        return Err(AppError::bad_request("Invalid role"));
    }

    let existing: Option<String> = sqlx::query_scalar("SELECT email FROM users WHERE email = $1")
        .bind(&email)
        .fetch_optional(&state.pool)
        .await?;
    if existing.is_some() {
        return Err(AppError::bad_request("Email already exists"));
    }

    let hashed_password = password::hash(payload.password).await?;
    let is_verified = payload.is_verified.unwrap_or(true);

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO users (email, password, name, avatar_url, phone_number, role, is_verified) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(&email)
    .bind(&hashed_password)
    .bind(&name)
    .bind(&payload.avatar)
    .bind(&payload.phone_number)
    .bind(&role)
    .bind(is_verified)
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        if is_unique_violation(&error) {
            AppError::bad_request("Email already exists")
        } else {
            AppError::from(error)
        }
    })?;

    sqlx::query(
        "INSERT INTO user_settings (user_email, email_digest, task_reminders) \
         VALUES ($1, true, true) ON CONFLICT (user_email) DO NOTHING",
    )
    .bind(&email)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let created = fetch_user(&state.pool, &email)
        .await?
        .ok_or_else(|| AppError::internal("created user not found"))?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `PATCH /users/:id` — `:id` is the user's email.
pub async fn update_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    _user: AuthUser,
    ApiJson(payload): ApiJson<UpdateUserRequest>,
) -> Result<Json<User>, AppError> {
    let email = normalize_email(&id);
    if fetch_user(&state.pool, &email).await?.is_none() {
        return Err(AppError::not_found("user not found"));
    }

    let name = payload
        .name
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.trim().to_string());
    let phone_number = payload.phone_number.filter(|value| !value.is_empty());
    let avatar = payload.avatar.filter(|value| !value.is_empty());

    sqlx::query(
        "UPDATE users SET name = COALESCE($1, name), \
         phone_number = COALESCE($2, phone_number), \
         avatar_url = COALESCE($3, avatar_url) WHERE email = $4",
    )
    .bind(name)
    .bind(phone_number)
    .bind(avatar)
    .bind(&email)
    .execute(&state.pool)
    .await?;

    let updated = fetch_user(&state.pool, &email)
        .await?
        .ok_or_else(|| AppError::not_found("user not found"))?;
    Ok(Json(updated))
}

/// `DELETE /users/:id` — `:id` is the user's email.
pub async fn delete_user(
    State(state): State<AppState>,
    Path(id): Path<String>,
    _user: AuthUser,
) -> Result<Json<Value>, AppError> {
    let email = normalize_email(&id);

    let result = sqlx::query("DELETE FROM users WHERE email = $1")
        .bind(&email)
        .execute(&state.pool)
        .await
        .map_err(|error| {
            if is_foreign_key_violation(&error) {
                AppError::bad_request(
                    "Cannot delete user because they are referenced by other records",
                )
            } else {
                AppError::from(error)
            }
        })?;

    if result.rows_affected() == 0 {
        return Err(AppError::not_found("user not found"));
    }

    Ok(Json(json!({ "message": "User deleted successfully" })))
}
