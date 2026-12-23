use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::activity::log_activity;
use crate::auth::AuthUser;
use crate::error::{AppError, is_foreign_key_violation};
use crate::extract::ApiJson;
use crate::handlers::tasks::{attach_task_relations, new_hex_id};
use crate::models::{Project, Task};
use crate::state::AppState;
use crate::task_columns;
use crate::validation::normalize_email;

/// `GET /projects/:teamId` helper: load projects for a team with tasks + relations.
pub(crate) async fn load_projects_for_team(
    pool: &PgPool,
    team_id: i32,
) -> Result<Vec<Project>, AppError> {
    let mut projects = sqlx::query_as::<_, Project>(
        "SELECT project_id AS id, name, created_at, team_id FROM projects \
         WHERE team_id = $1 ORDER BY created_at ASC",
    )
    .bind(team_id)
    .fetch_all(pool)
    .await?;

    if projects.is_empty() {
        return Ok(projects);
    }

    let project_ids: Vec<String> = projects.iter().map(|project| project.id.clone()).collect();
    let mut tasks = sqlx::query_as::<_, Task>(concat!(
        "SELECT ",
        task_columns!(),
        " FROM tasks WHERE project_id = ANY($1) ORDER BY created_at ASC"
    ))
    .bind(&project_ids)
    .fetch_all(pool)
    .await?;
    attach_task_relations(pool, &mut tasks).await?;

    for project in &mut projects {
        let project_tasks: Vec<Task> = tasks
            .iter()
            .filter(|task| task.project_id == project.id)
            .cloned()
            .collect();
        project.tasks = Some(project_tasks);
    }

    Ok(projects)
}

/// `GET /projects/:teamId`
pub async fn get_projects_by_team(
    State(state): State<AppState>,
    Path(id): Path<String>,
    _user: AuthUser,
) -> Result<Json<Vec<Project>>, AppError> {
    let team_id: i32 = id
        .parse()
        .map_err(|_| AppError::bad_request("invalid team ID"))?;
    let projects = load_projects_for_team(&state.pool, team_id).await?;
    Ok(Json(projects))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProjectRequest {
    pub name: String,
    pub team_id: i32,
}

/// `POST /projects`
pub async fn create_project(
    State(state): State<AppState>,
    user: AuthUser,
    ApiJson(payload): ApiJson<CreateProjectRequest>,
) -> Result<(StatusCode, Json<Project>), AppError> {
    let name = payload.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::bad_request("Project name is required"));
    }

    let project = sqlx::query_as::<_, Project>(
        "INSERT INTO projects (project_id, name, team_id) VALUES ($1, $2, $3) \
         RETURNING project_id AS id, name, created_at, team_id",
    )
    .bind(new_hex_id())
    .bind(&name)
    .bind(payload.team_id)
    .fetch_one(&state.pool)
    .await
    .map_err(|error| {
        if is_foreign_key_violation(&error) {
            AppError::bad_request("Team not found")
        } else {
            AppError::from(error)
        }
    })?;

    log_activity(
        &state.pool,
        &user.email,
        &format!("Created new project: {name} in team {}", payload.team_id),
    )
    .await;

    Ok((StatusCode::CREATED, Json(project)))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddProjectMemberRequest {
    pub project_id: String,
    pub email: String,
}

/// `POST /projects/members`
pub async fn add_project_member(
    State(state): State<AppState>,
    user: AuthUser,
    ApiJson(payload): ApiJson<AddProjectMemberRequest>,
) -> Result<Json<Value>, AppError> {
    let email = normalize_email(&payload.email);

    let project_exists: Option<String> =
        sqlx::query_scalar("SELECT project_id FROM projects WHERE project_id = $1")
            .bind(&payload.project_id)
            .fetch_optional(&state.pool)
            .await?;
    if project_exists.is_none() {
        return Err(AppError::not_found("Project not found"));
    }

    let existing: Option<String> = sqlx::query_scalar(
        "SELECT email FROM project_members WHERE project_id = $1 AND email = $2",
    )
    .bind(&payload.project_id)
    .bind(&email)
    .fetch_optional(&state.pool)
    .await?;
    if existing.is_some() {
        return Err(AppError::bad_request("User already in project"));
    }

    sqlx::query("INSERT INTO project_members (project_id, email) VALUES ($1, $2)")
        .bind(&payload.project_id)
        .bind(&email)
        .execute(&state.pool)
        .await
        .map_err(|error| {
            if is_foreign_key_violation(&error) {
                AppError::bad_request("User not found")
            } else {
                AppError::from(error)
            }
        })?;

    log_activity(
        &state.pool,
        &user.email,
        &format!("Added user {email} to project {}", payload.project_id),
    )
    .await;

    Ok(Json(json!({ "message": "Member added successfully" })))
}

/// `DELETE /projects/:projectId`
pub async fn delete_project(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    user: AuthUser,
) -> Result<Json<Value>, AppError> {
    let project: Option<Project> = sqlx::query_as::<_, Project>(
        "SELECT project_id AS id, name, created_at, team_id FROM projects WHERE project_id = $1",
    )
    .bind(&project_id)
    .fetch_optional(&state.pool)
    .await?;

    let Some(project) = project else {
        return Err(AppError::not_found("Project not found"));
    };

    sqlx::query("DELETE FROM projects WHERE project_id = $1")
        .bind(&project_id)
        .execute(&state.pool)
        .await?;

    log_activity(
        &state.pool,
        &user.email,
        &format!("Deleted project: {}", project.name),
    )
    .await;

    Ok(Json(json!({ "message": "Project deleted successfully" })))
}
