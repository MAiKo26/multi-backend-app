use axum::Json;
use axum::extract::{Multipart, State};
use serde_json::{Value, json};

use crate::error::AppError;
use crate::state::AppState;
use crate::upload::save_upload;

/// `POST /upload/avatar` — accepts multipart field `file` (or `avatar`).
/// Returns `{ "fileName": "...", "path": "/uploads/..." }` like the .NET backend.
pub async fn upload_avatar(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Result<Json<Value>, AppError> {
    let mut saved: Option<(String, String)> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| AppError::bad_request(format!("Invalid multipart form: {error}")))?
    {
        let field_name = field.name().unwrap_or_default().to_string();
        if field_name != "file" && field_name != "avatar" {
            continue;
        }
        let Some(file_name) = field.file_name().map(str::to_string) else {
            continue;
        };
        let bytes = field
            .bytes()
            .await
            .map_err(|error| AppError::bad_request(error.to_string()))?;
        if bytes.is_empty() {
            return Err(AppError::bad_request("No file uploaded."));
        }
        let path = save_upload(&state.config.upload_dir, &file_name, &bytes).await?;
        let file_name = path.trim_start_matches("/uploads/").to_string();
        saved = Some((file_name, path));
        break;
    }

    let Some((file_name, path)) = saved else {
        return Err(AppError::bad_request("No file uploaded."));
    };

    Ok(Json(json!({ "fileName": file_name, "path": path })))
}
