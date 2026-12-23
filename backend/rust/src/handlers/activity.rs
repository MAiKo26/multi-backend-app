use axum::Json;
use axum::extract::{Path, State};

use crate::auth::AuthUser;
use crate::error::AppError;
use crate::models::{Activity, ActivityRow};
use crate::state::AppState;

macro_rules! activity_select {
    () => {
        "SELECT a.history_id AS id, a.user_id, a.description, a.done_at, \
         u.email AS user_email, u.name AS user_name, u.avatar_url AS user_avatar \
         FROM activity_history a LEFT JOIN users u ON u.email = a.user_id"
    };
}

/// `GET /activity`
pub async fn get_all_activities(
    State(state): State<AppState>,
    _user: AuthUser,
) -> Result<Json<Vec<Activity>>, AppError> {
    let rows =
        sqlx::query_as::<_, ActivityRow>(concat!(activity_select!(), " ORDER BY a.done_at ASC"))
            .fetch_all(&state.pool)
            .await?;
    Ok(Json(rows.into_iter().map(Activity::from).collect()))
}

/// `GET /activity/user/:email`
pub async fn get_activity_by_email(
    State(state): State<AppState>,
    Path(email): Path<String>,
    _user: AuthUser,
) -> Result<Json<Vec<Activity>>, AppError> {
    let rows = sqlx::query_as::<_, ActivityRow>(concat!(
        activity_select!(),
        " WHERE a.user_id = $1 ORDER BY a.done_at ASC"
    ))
    .bind(email)
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(rows.into_iter().map(Activity::from).collect()))
}
