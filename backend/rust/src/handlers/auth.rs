use axum::Json;
use axum::extract::{Multipart, State};
use chrono::{Duration, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::FromRow;
use uuid::Uuid;

use crate::activity::log_activity;
use crate::auth::{jwt, password};
use crate::error::AppError;
use crate::extract::ApiJson;
use crate::state::AppState;
use crate::upload::save_upload;
use crate::validation::{is_valid_email, normalize_email};

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct LogoutRequest {
    #[serde(rename = "sessionId")]
    pub session_id: String,
}

#[derive(Debug, Deserialize)]
pub struct VerificationRequest {
    #[serde(rename = "verificationToken")]
    pub verification_token: String,
}

#[derive(Debug, Deserialize)]
pub struct PasswordResetRequest {
    pub email: String,
}

#[derive(Debug, Deserialize)]
pub struct ResetTokenRequest {
    #[serde(rename = "resetPasswordToken")]
    pub reset_password_token: String,
}

#[derive(Debug, Deserialize)]
pub struct PasswordResetConfirmationRequest {
    #[serde(rename = "resetPasswordToken")]
    pub reset_password_token: String,
    #[serde(rename = "newPassword")]
    pub new_password: String,
}

#[derive(Debug, FromRow)]
struct LoginUserRow {
    email: String,
    password: String,
    role: String,
    is_verified: bool,
    failed_login_attempts: i32,
    account_locked_until: Option<chrono::NaiveDateTime>,
}

/// `POST /auth/login`
pub async fn login(
    State(state): State<AppState>,
    ApiJson(payload): ApiJson<LoginRequest>,
) -> Result<Json<Value>, AppError> {
    let email = normalize_email(&payload.email);
    if email.is_empty() || payload.password.is_empty() {
        return Err(AppError::bad_request("Email and password are required"));
    }

    let user = sqlx::query_as::<_, LoginUserRow>(
        "SELECT email, password, role, is_verified, failed_login_attempts, account_locked_until \
         FROM users WHERE email = $1",
    )
    .bind(&email)
    .fetch_optional(&state.pool)
    .await?;

    let Some(user) = user else {
        return Err(AppError::unauthorized("Invalid email"));
    };

    let now = Utc::now().naive_utc();

    if let Some(locked_until) = user.account_locked_until
        && locked_until > now
    {
        return Err(AppError::unauthorized("Account locked, try again later"));
    }

    if !password::verify(payload.password, user.password.clone()).await? {
        let attempts = user.failed_login_attempts + 1;
        if attempts >= 5 {
            let locked_until = now + Duration::minutes(15);
            sqlx::query(
                "UPDATE users SET failed_login_attempts = 0, account_locked_until = $1 \
                 WHERE email = $2",
            )
            .bind(locked_until)
            .bind(&user.email)
            .execute(&state.pool)
            .await?;
            return Err(AppError::unauthorized(
                "Invalid login attempt. Please try again later.",
            ));
        }

        sqlx::query("UPDATE users SET failed_login_attempts = $1 WHERE email = $2")
            .bind(attempts)
            .bind(&user.email)
            .execute(&state.pool)
            .await?;
        return Err(AppError::unauthorized("Invalid password, Try Again."));
    }

    if !user.is_verified {
        return Err(AppError::unauthorized(
            "Email not verified, check your email",
        ));
    }

    // Successful login clears any stale failure counter.
    sqlx::query(
        "UPDATE users SET failed_login_attempts = 0, account_locked_until = NULL \
         WHERE email = $1",
    )
    .bind(&user.email)
    .execute(&state.pool)
    .await?;

    // Reuse an active session if one exists (Express/Go behaviour).
    let existing_session: Option<String> = sqlx::query_scalar(
        "SELECT session_id FROM sessions WHERE email = $1 AND expires_at > $2 \
         ORDER BY expires_at DESC LIMIT 1",
    )
    .bind(&user.email)
    .bind(now)
    .fetch_optional(&state.pool)
    .await?;

    if let Some(session_id) = existing_session {
        return Ok(Json(json!({ "token": session_id })));
    }

    let token = jwt::generate_token(&user.email, &user.role, &state.config.jwt_secret)?;
    let expires_at = now + Duration::seconds(jwt::TOKEN_TTL_SECS);

    sqlx::query("INSERT INTO sessions (session_id, email, expires_at) VALUES ($1, $2, $3)")
        .bind(&token)
        .bind(&user.email)
        .bind(expires_at)
        .execute(&state.pool)
        .await?;

    sqlx::query("UPDATE users SET last_login = $1 WHERE email = $2")
        .bind(now)
        .bind(&user.email)
        .execute(&state.pool)
        .await?;

    log_activity(&state.pool, &user.email, "Logged in").await;

    Ok(Json(json!({ "token": token })))
}

/// `POST /auth/logout`
pub async fn logout(
    State(state): State<AppState>,
    ApiJson(payload): ApiJson<LogoutRequest>,
) -> Result<Json<Value>, AppError> {
    if payload.session_id.trim().is_empty() {
        return Err(AppError::bad_request("No session ID provided"));
    }

    let claims = jwt::decode_token_ignore_expiry(&payload.session_id, &state.config.jwt_secret);

    sqlx::query("DELETE FROM sessions WHERE session_id = $1")
        .bind(&payload.session_id)
        .execute(&state.pool)
        .await?;

    if let Some(claims) = claims {
        log_activity(&state.pool, &claims.email, "Logged out").await;
    }

    Ok(Json(json!({ "message": "Logged out successfully" })))
}

/// `POST /auth/register` (multipart/form-data)
pub async fn register(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Result<Json<Value>, AppError> {
    let mut email = String::new();
    let mut password_value = String::new();
    let mut name = String::new();
    let mut phone_number: Option<String> = None;
    let mut avatar_path: Option<String> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| AppError::bad_request(format!("Invalid multipart form: {error}")))?
    {
        let field_name = field.name().unwrap_or_default().to_string();
        match field_name.as_str() {
            "email" => {
                email = field
                    .text()
                    .await
                    .map_err(|error| AppError::bad_request(error.to_string()))?;
            }
            "password" => {
                password_value = field
                    .text()
                    .await
                    .map_err(|error| AppError::bad_request(error.to_string()))?;
            }
            "name" => {
                name = field
                    .text()
                    .await
                    .map_err(|error| AppError::bad_request(error.to_string()))?;
            }
            "phoneNumber" => {
                let value = field
                    .text()
                    .await
                    .map_err(|error| AppError::bad_request(error.to_string()))?;
                if !value.trim().is_empty() {
                    phone_number = Some(value);
                }
            }
            "avatar" => {
                if let Some(file_name) = field.file_name().map(str::to_string) {
                    let bytes = field
                        .bytes()
                        .await
                        .map_err(|error| AppError::bad_request(error.to_string()))?;
                    if !bytes.is_empty() {
                        avatar_path =
                            Some(save_upload(&state.config.upload_dir, &file_name, &bytes).await?);
                    }
                }
            }
            _ => {}
        }
    }

    let email = normalize_email(&email);
    let name = name.trim().to_string();

    if email.is_empty() || password_value.is_empty() || name.is_empty() {
        return Err(AppError::bad_request(
            "email, password, and name are required",
        ));
    }
    if !is_valid_email(&email) {
        return Err(AppError::bad_request("Invalid email address"));
    }
    if password_value.len() < 6 {
        return Err(AppError::bad_request(
            "Password must be at least 6 characters",
        ));
    }

    let existing: Option<String> = sqlx::query_scalar("SELECT email FROM users WHERE email = $1")
        .bind(&email)
        .fetch_optional(&state.pool)
        .await?;
    if existing.is_some() {
        return Err(AppError::bad_request("Email already exists"));
    }

    let hashed_password = password::hash(password_value).await?;
    let verification_token = Uuid::new_v4().simple().to_string();

    let mut tx = state.pool.begin().await?;

    sqlx::query(
        "INSERT INTO users \
         (email, password, name, avatar_url, phone_number, verification_token, is_verified) \
         VALUES ($1, $2, $3, $4, $5, $6, false)",
    )
    .bind(&email)
    .bind(&hashed_password)
    .bind(&name)
    .bind(&avatar_path)
    .bind(&phone_number)
    .bind(&verification_token)
    .execute(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => {
            AppError::bad_request("Email already exists")
        }
        _ => AppError::from(error),
    })?;

    sqlx::query(
        "INSERT INTO user_settings (user_email, email_digest, task_reminders) \
         VALUES ($1, true, true) ON CONFLICT (user_email) DO NOTHING",
    )
    .bind(&email)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    state
        .email
        .send_verification_email(&email, &verification_token)
        .await;

    Ok(Json(json!({ "message": "Email sent successfully" })))
}

/// `POST /auth/register/verification`
pub async fn verify_email(
    State(state): State<AppState>,
    ApiJson(payload): ApiJson<VerificationRequest>,
) -> Result<Json<Value>, AppError> {
    if payload.verification_token.trim().is_empty() {
        return Err(AppError::bad_request("Invalid verification token"));
    }

    let email: Option<String> =
        sqlx::query_scalar("SELECT email FROM users WHERE verification_token = $1")
            .bind(&payload.verification_token)
            .fetch_optional(&state.pool)
            .await?;

    let Some(email) = email else {
        return Err(AppError::bad_request("Invalid verification token"));
    };

    sqlx::query("UPDATE users SET is_verified = true, verification_token = NULL WHERE email = $1")
        .bind(&email)
        .execute(&state.pool)
        .await?;

    log_activity(
        &state.pool,
        &email,
        "Verified email and joined the platform",
    )
    .await;

    Ok(Json(json!({ "message": "Verification successful" })))
}

/// `POST /auth/password-reset`
pub async fn request_password_reset(
    State(state): State<AppState>,
    ApiJson(payload): ApiJson<PasswordResetRequest>,
) -> Result<Json<Value>, AppError> {
    let email = normalize_email(&payload.email);
    if email.is_empty() {
        return Err(AppError::bad_request("Email is required"));
    }

    let user_email: Option<String> = sqlx::query_scalar("SELECT email FROM users WHERE email = $1")
        .bind(&email)
        .fetch_optional(&state.pool)
        .await?;

    let Some(user_email) = user_email else {
        return Err(AppError::bad_request("Email not found"));
    };

    let reset_token = Uuid::new_v4().simple().to_string();
    let reset_expiry = Utc::now().naive_utc() + Duration::hours(1);

    sqlx::query(
        "UPDATE users SET reset_password_token = $1, reset_password_expiry = $2 \
         WHERE email = $3",
    )
    .bind(&reset_token)
    .bind(reset_expiry)
    .bind(&user_email)
    .execute(&state.pool)
    .await?;

    state
        .email
        .send_password_reset_email(&user_email, &reset_token)
        .await;

    Ok(Json(json!({
        "message": "Password reset link sent to email"
    })))
}

/// `POST /auth/password-reset/verification`
///
/// Only validates the token (does not consume it), because the frontend calls this on page load
/// and then calls `/auth/password-reset/confirmation` with the same token.
pub async fn verify_reset_token(
    State(state): State<AppState>,
    ApiJson(payload): ApiJson<ResetTokenRequest>,
) -> Result<Json<Value>, AppError> {
    if payload.reset_password_token.trim().is_empty() {
        return Err(AppError::bad_request("Invalid or expired reset token"));
    }

    let exists: Option<String> = sqlx::query_scalar(
        "SELECT email FROM users \
         WHERE reset_password_token = $1 AND reset_password_expiry > $2",
    )
    .bind(&payload.reset_password_token)
    .bind(Utc::now().naive_utc())
    .fetch_optional(&state.pool)
    .await?;

    if exists.is_none() {
        return Err(AppError::bad_request("Invalid or expired reset token"));
    }

    Ok(Json(json!({ "message": "Valid token" })))
}

/// `POST /auth/password-reset/confirmation`
pub async fn reset_password(
    State(state): State<AppState>,
    ApiJson(payload): ApiJson<PasswordResetConfirmationRequest>,
) -> Result<Json<Value>, AppError> {
    if payload.new_password.len() < 6 {
        return Err(AppError::bad_request(
            "Password must be at least 6 characters",
        ));
    }

    let email: Option<String> = sqlx::query_scalar(
        "SELECT email FROM users \
         WHERE reset_password_token = $1 AND reset_password_expiry > $2",
    )
    .bind(&payload.reset_password_token)
    .bind(Utc::now().naive_utc())
    .fetch_optional(&state.pool)
    .await?;

    let Some(email) = email else {
        return Err(AppError::bad_request("Invalid or expired reset token"));
    };

    let hashed_password = password::hash(payload.new_password).await?;

    sqlx::query(
        "UPDATE users SET password = $1, reset_password_token = NULL, \
         reset_password_expiry = NULL, failed_login_attempts = 0, \
         account_locked_until = NULL WHERE email = $2",
    )
    .bind(&hashed_password)
    .bind(&email)
    .execute(&state.pool)
    .await?;

    Ok(Json(json!({ "message": "Password reset successful" })))
}
