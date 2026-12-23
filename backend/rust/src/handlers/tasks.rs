use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::activity::log_activity;
use crate::auth::AuthUser;
use crate::error::{AppError, is_foreign_key_violation};
use crate::extract::ApiJson;
use crate::models::{StarredTask, Task, TaskComment};
use crate::state::AppState;
use crate::task_columns;

/// Generate a 32-char lowercase hex ID, matching Express `randomBytes(16).toString("hex")`.
pub fn new_hex_id() -> String {
    Uuid::new_v4().simple().to_string()
}

/// Load comments and stars for the given tasks in two batched queries (avoids N+1).
pub(crate) async fn attach_task_relations(
    pool: &PgPool,
    tasks: &mut [Task],
) -> Result<(), AppError> {
    if tasks.is_empty() {
        return Ok(());
    }

    let ids: Vec<String> = tasks.iter().map(|task| task.id.clone()).collect();

    let comments = sqlx::query_as::<_, TaskComment>(
        "SELECT comment_id AS id, task_id, user_id, content, created_at \
         FROM task_comments WHERE task_id = ANY($1) ORDER BY created_at ASC",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;

    let stars = sqlx::query_as::<_, StarredTask>(
        "SELECT task_id, user_id, created_at FROM starred_tasks \
         WHERE task_id = ANY($1) ORDER BY created_at ASC",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;

    for task in tasks.iter_mut() {
        task.task_comments = comments
            .iter()
            .filter(|comment| comment.task_id.as_deref() == Some(task.id.as_str()))
            .cloned()
            .collect();
        task.starred_tasks = stars
            .iter()
            .filter(|star| star.task_id.as_deref() == Some(task.id.as_str()))
            .cloned()
            .collect();
    }

    Ok(())
}

async fn fetch_task(pool: &PgPool, task_id: &str) -> Result<Option<Task>, AppError> {
    let task = sqlx::query_as::<_, Task>(concat!(
        "SELECT ",
        task_columns!(),
        " FROM tasks WHERE task_id = $1"
    ))
    .bind(task_id)
    .fetch_optional(pool)
    .await?;
    Ok(task)
}

async fn fetch_task_with_relations(pool: &PgPool, task_id: &str) -> Result<Option<Task>, AppError> {
    let Some(task) = fetch_task(pool, task_id).await? else {
        return Ok(None);
    };
    let mut tasks = vec![task];
    attach_task_relations(pool, &mut tasks).await?;
    Ok(tasks.pop())
}

/// `GET /tasks` — all tasks with `taskComments` and `starredTasks`.
pub async fn get_all_tasks(
    State(state): State<AppState>,
    _user: AuthUser,
) -> Result<Json<Vec<Task>>, AppError> {
    let mut tasks = sqlx::query_as::<_, Task>(concat!(
        "SELECT ",
        task_columns!(),
        " FROM tasks ORDER BY created_at ASC"
    ))
    .fetch_all(&state.pool)
    .await?;
    attach_task_relations(&state.pool, &mut tasks).await?;
    Ok(Json(tasks))
}

/// `GET /tasks/project/:projectId`
pub async fn get_tasks_by_project(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    _user: AuthUser,
) -> Result<Json<Vec<Task>>, AppError> {
    let mut tasks = sqlx::query_as::<_, Task>(concat!(
        "SELECT ",
        task_columns!(),
        " FROM tasks WHERE project_id = $1 ORDER BY created_at ASC"
    ))
    .bind(project_id)
    .fetch_all(&state.pool)
    .await?;
    attach_task_relations(&state.pool, &mut tasks).await?;
    Ok(Json(tasks))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTaskRequest {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub project_id: String,
}

/// `POST /tasks`
pub async fn create_task(
    State(state): State<AppState>,
    user: AuthUser,
    ApiJson(payload): ApiJson<CreateTaskRequest>,
) -> Result<(StatusCode, Json<Task>), AppError> {
    let name = payload.name.trim().to_string();
    let project_id = payload.project_id.trim().to_string();
    if name.is_empty() || project_id.is_empty() {
        return Err(AppError::bad_request("name and projectId are required"));
    }

    let task_id = new_hex_id();
    let task = sqlx::query_as::<_, Task>(concat!(
        "INSERT INTO tasks (task_id, name, description, project_id, stars, finished) \
         VALUES ($1, $2, $3, $4, 0, false) \
         RETURNING ",
        task_columns!()
    ))
    .bind(&task_id)
    .bind(&name)
    .bind(&payload.description)
    .bind(&project_id)
    .fetch_one(&state.pool)
    .await
    .map_err(|error| {
        if is_foreign_key_violation(&error) {
            AppError::bad_request("Project not found")
        } else {
            AppError::from(error)
        }
    })?;

    log_activity(
        &state.pool,
        &user.email,
        &format!("Created new task: {name} in project {project_id}"),
    )
    .await;

    Ok((StatusCode::CREATED, Json(task)))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateTaskRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub finished: Option<bool>,
}

/// `PUT /tasks/:taskId`
pub async fn update_task(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    user: AuthUser,
    ApiJson(payload): ApiJson<UpdateTaskRequest>,
) -> Result<Json<Task>, AppError> {
    let existing = fetch_task(&state.pool, &task_id)
        .await?
        .ok_or_else(|| AppError::not_found("Task not found"))?;

    let name = payload
        .name
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or(existing.name);
    let description = payload.description.unwrap_or(existing.description);
    let finished = payload.finished.unwrap_or(existing.finished);
    let finished_by = if finished {
        Some(user.email.clone())
    } else {
        None
    };

    let updated = sqlx::query_as::<_, Task>(concat!(
        "UPDATE tasks SET name = $1, description = $2, finished = $3, finished_by = $4 \
         WHERE task_id = $5 RETURNING ",
        task_columns!()
    ))
    .bind(&name)
    .bind(&description)
    .bind(finished)
    .bind(&finished_by)
    .bind(&task_id)
    .fetch_one(&state.pool)
    .await?;

    if finished {
        log_activity(&state.pool, &user.email, &format!("Completed task: {name}")).await;
    }

    let task = fetch_task_with_relations(&state.pool, &updated.id)
        .await?
        .unwrap_or(updated);
    Ok(Json(task))
}

/// `DELETE /tasks/:taskId`
pub async fn delete_task(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    _user: AuthUser,
) -> Result<Json<Value>, AppError> {
    sqlx::query("DELETE FROM tasks WHERE task_id = $1")
        .bind(&task_id)
        .execute(&state.pool)
        .await?;

    Ok(Json(json!({ "message": "Task deleted successfully" })))
}

#[derive(Debug, Deserialize)]
pub struct AddCommentRequest {
    pub content: String,
}

/// `POST /tasks/comments/:taskId`
pub async fn add_comment(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    user: AuthUser,
    ApiJson(payload): ApiJson<AddCommentRequest>,
) -> Result<(StatusCode, Json<TaskComment>), AppError> {
    let content = payload.content.trim().to_string();
    if content.is_empty() {
        return Err(AppError::bad_request("Comment content is required"));
    }
    if content.chars().count() > 255 {
        return Err(AppError::bad_request(
            "Comment must be at most 255 characters",
        ));
    }

    let task_exists: Option<String> =
        sqlx::query_scalar("SELECT task_id FROM tasks WHERE task_id = $1")
            .bind(&task_id)
            .fetch_optional(&state.pool)
            .await?;
    if task_exists.is_none() {
        return Err(AppError::not_found("Task not found"));
    }

    let comment = sqlx::query_as::<_, TaskComment>(
        "INSERT INTO task_comments (comment_id, task_id, user_id, content) \
         VALUES ($1, $2, $3, $4) \
         RETURNING comment_id AS id, task_id, user_id, content, created_at",
    )
    .bind(new_hex_id())
    .bind(&task_id)
    .bind(&user.email)
    .bind(&content)
    .fetch_one(&state.pool)
    .await?;

    let preview: String = content.chars().take(30).collect();
    let suffix = if content.chars().count() > 30 {
        "..."
    } else {
        ""
    };
    log_activity(
        &state.pool,
        &user.email,
        &format!("Commented on task {task_id}: {preview}{suffix}"),
    )
    .await;

    Ok((StatusCode::CREATED, Json(comment)))
}

/// `POST /tasks/star/:taskId` — toggles the caller's star and keeps `tasks.stars` in sync.
pub async fn toggle_star(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    let task_exists: Option<String> =
        sqlx::query_scalar("SELECT task_id FROM tasks WHERE task_id = $1")
            .bind(&task_id)
            .fetch_optional(&state.pool)
            .await?;
    if task_exists.is_none() {
        return Err(AppError::not_found("Task not found"));
    }

    let mut tx = state.pool.begin().await?;

    let existing: Option<String> =
        sqlx::query_scalar("SELECT task_id FROM starred_tasks WHERE task_id = $1 AND user_id = $2")
            .bind(&task_id)
            .bind(&user.email)
            .fetch_optional(&mut *tx)
            .await?;

    let (description, delta) = if existing.is_some() {
        sqlx::query("DELETE FROM starred_tasks WHERE task_id = $1 AND user_id = $2")
            .bind(&task_id)
            .bind(&user.email)
            .execute(&mut *tx)
            .await?;
        (format!("Unstarred task {task_id}"), -1)
    } else {
        sqlx::query("INSERT INTO starred_tasks (task_id, user_id) VALUES ($1, $2)")
            .bind(&task_id)
            .bind(&user.email)
            .execute(&mut *tx)
            .await?;
        (format!("Starred task {task_id}"), 1)
    };

    if delta > 0 {
        sqlx::query("UPDATE tasks SET stars = COALESCE(stars, 0) + 1 WHERE task_id = $1")
            .bind(&task_id)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query(
            "UPDATE tasks SET stars = GREATEST(COALESCE(stars, 0) - 1, 0) WHERE task_id = $1",
        )
        .bind(&task_id)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;

    log_activity(&state.pool, &user.email, &description).await;

    Ok(Json(json!({ "message": "Task starred" })))
}
