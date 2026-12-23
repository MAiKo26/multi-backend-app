use axum::Json;
use axum::extract::{Multipart, State};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::activity::log_activity;
use crate::auth::AuthUser;
use crate::auth::password;
use crate::error::AppError;
use crate::extract::ApiJson;
use crate::handlers::users::fetch_profile;
use crate::models::Profile;
use crate::state::AppState;
use crate::upload::save_upload;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSettingsRequest {
    #[serde(default)]
    pub email_notifications: Option<bool>,
    #[serde(default)]
    pub push_notifications: Option<bool>,
    #[serde(default)]
    pub email_digest: Option<bool>,
    #[serde(default)]
    pub task_reminders: Option<bool>,
}

/// `GET /profile`
pub async fn get_profile(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Profile>, AppError> {
    let profile = fetch_profile(&state.pool, &user.email)
        .await?
        .ok_or_else(|| AppError::not_found("User not found"))?;
    Ok(Json(profile))
}

/// `PUT /profile` (multipart/form-data: name, phoneNumber, avatar)
pub async fn update_profile(
    State(state): State<AppState>,
    user: AuthUser,
    mut multipart: Multipart,
) -> Result<Json<Profile>, AppError> {
    let mut name: Option<String> = None;
    let mut phone_number: Option<String> = None;
    let mut avatar_path: Option<String> = None;
    let mut avatar_changed = false;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| AppError::bad_request(format!("Invalid multipart form: {error}")))?
    {
        let field_name = field.name().unwrap_or_default().to_string();
        match field_name.as_str() {
            "name" => {
                let value = field
                    .text()
                    .await
                    .map_err(|error| AppError::bad_request(error.to_string()))?;
                if !value.trim().is_empty() {
                    name = Some(value.trim().to_string());
                }
            }
            "phoneNumber" => {
                let value = field
                    .text()
                    .await
                    .map_err(|error| AppError::bad_request(error.to_string()))?;
                if !value.is_empty() {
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
                        avatar_changed = true;
                    }
                }
            }
            _ => {}
        }
    }

    if name.is_some() || phone_number.is_some() || avatar_path.is_some() {
        sqlx::query(
            "UPDATE users SET name = COALESCE($1, name), \
             phone_number = COALESCE($2, phone_number), \
             avatar_url = COALESCE($3, avatar_url) WHERE email = $4",
        )
        .bind(name)
        .bind(phone_number)
        .bind(avatar_path)
        .bind(&user.email)
        .execute(&state.pool)
        .await?;

        let description = if avatar_changed {
            "Updated profile and changed avatar"
        } else {
            "Updated profile"
        };
        log_activity(&state.pool, &user.email, description).await;
    }

    let profile = fetch_profile(&state.pool, &user.email)
        .await?
        .ok_or_else(|| AppError::not_found("User not found"))?;
    Ok(Json(profile))
}

/// `PUT /profile/password`
pub async fn update_password(
    State(state): State<AppState>,
    user: AuthUser,
    ApiJson(payload): ApiJson<UpdatePasswordRequest>,
) -> Result<Json<Value>, AppError> {
    if payload.new_password.len() < 6 {
        return Err(AppError::bad_request(
            "New password must be at least 6 characters",
        ));
    }

    let current_hash: Option<String> =
        sqlx::query_scalar("SELECT password FROM users WHERE email = $1")
            .bind(&user.email)
            .fetch_optional(&state.pool)
            .await?;

    let Some(current_hash) = current_hash else {
        return Err(AppError::not_found("User not found"));
    };

    if !password::verify(payload.current_password, current_hash).await? {
        return Err(AppError::bad_request("Current password is incorrect"));
    }

    let new_hash = password::hash(payload.new_password).await?;
    sqlx::query("UPDATE users SET password = $1 WHERE email = $2")
        .bind(new_hash)
        .bind(&user.email)
        .execute(&state.pool)
        .await?;

    log_activity(&state.pool, &user.email, "Changed password").await;

    Ok(Json(json!({ "message": "Password updated successfully" })))
}

/// `PUT /profile/settings`
pub async fn update_settings(
    State(state): State<AppState>,
    user: AuthUser,
    ApiJson(payload): ApiJson<UpdateSettingsRequest>,
) -> Result<Json<Value>, AppError> {
    let profile = fetch_profile(&state.pool, &user.email)
        .await?
        .ok_or_else(|| AppError::not_found("User not found"))?;

    let email_notifications = payload
        .email_notifications
        .unwrap_or_else(|| profile.user.email_notifications.unwrap_or(true));
    let push_notifications = payload
        .push_notifications
        .unwrap_or_else(|| profile.user.push_notifications.unwrap_or(true));
    let email_digest = payload.email_digest.unwrap_or_else(|| {
        profile
            .user_settings
            .as_ref()
            .and_then(|settings| settings.email_digest)
            .unwrap_or(true)
    });
    let task_reminders = payload.task_reminders.unwrap_or_else(|| {
        profile
            .user_settings
            .as_ref()
            .and_then(|settings| settings.task_reminders)
            .unwrap_or(true)
    });

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE users SET email_notifications = $1, push_notifications = $2 WHERE email = $3",
    )
    .bind(email_notifications)
    .bind(push_notifications)
    .bind(&user.email)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO user_settings (user_email, email_digest, task_reminders) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (user_email) DO UPDATE SET \
         email_digest = EXCLUDED.email_digest, task_reminders = EXCLUDED.task_reminders",
    )
    .bind(&user.email)
    .bind(email_digest)
    .bind(task_reminders)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    log_activity(&state.pool, &user.email, "Updated notification preferences").await;

    Ok(Json(json!({ "message": "Settings updated successfully" })))
}
