use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::activity::log_activity;
use crate::auth::{AdminUser, AuthUser};
use crate::error::{AppError, is_foreign_key_violation, is_unique_violation};
use crate::extract::ApiJson;
use crate::models::{ActivityUser, Team, TeamMember};
use crate::state::AppState;
use crate::validation::normalize_email;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTeamRequest {
    pub name: String,
    #[serde(default)]
    pub member_emails: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateTeamRequest {
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddTeamMemberRequest {
    pub team_id: i32,
    pub email: String,
}

async fn fetch_team(pool: &PgPool, id: i32) -> Result<Option<Team>, AppError> {
    Ok(sqlx::query_as::<_, Team>(
        "SELECT team_id AS id, name, created_at FROM teams WHERE team_id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

/// `GET /teams` (admin only) — includes `teamMembers` with nested `users`.
pub async fn get_all_teams(
    State(state): State<AppState>,
    _admin: AdminUser,
) -> Result<Json<Vec<Team>>, AppError> {
    let mut teams = sqlx::query_as::<_, Team>(
        "SELECT team_id AS id, name, created_at FROM teams ORDER BY team_id",
    )
    .fetch_all(&state.pool)
    .await?;

    let rows: Vec<(i32, String, String, Option<String>)> = sqlx::query_as(
        "SELECT tm.team_id, tm.email, u.name, u.avatar_url \
         FROM team_members tm JOIN users u ON u.email = tm.email \
         ORDER BY tm.team_id, tm.email",
    )
    .fetch_all(&state.pool)
    .await?;

    let mut by_team: HashMap<i32, Vec<TeamMember>> = HashMap::new();
    for (team_id, email, name, avatar) in rows {
        by_team.entry(team_id).or_default().push(TeamMember {
            team_id,
            email: email.clone(),
            users: Some(ActivityUser {
                email,
                name,
                avatar,
            }),
        });
    }
    for team in &mut teams {
        team.team_members = Some(by_team.remove(&team.id).unwrap_or_default());
    }

    Ok(Json(teams))
}

/// `POST /teams` (admin only)
pub async fn create_team(
    State(state): State<AppState>,
    admin: AdminUser,
    ApiJson(payload): ApiJson<CreateTeamRequest>,
) -> Result<(StatusCode, Json<Team>), AppError> {
    let name = payload.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::bad_request("Team name is required"));
    }

    let member_emails: Vec<String> = payload
        .member_emails
        .into_iter()
        .map(|email| normalize_email(&email))
        .filter(|email| !email.is_empty())
        .collect();

    let mut tx = state.pool.begin().await?;

    let team = sqlx::query_as::<_, Team>(
        "INSERT INTO teams (name) VALUES ($1) RETURNING team_id AS id, name, created_at",
    )
    .bind(&name)
    .fetch_one(&mut *tx)
    .await?;

    for email in &member_emails {
        let inserted = sqlx::query(
            "INSERT INTO team_members (team_id, email) VALUES ($1, $2) \
             ON CONFLICT (email, team_id) DO NOTHING",
        )
        .bind(team.id)
        .bind(email)
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            if is_foreign_key_violation(&error) {
                AppError::bad_request(format!("User not found: {email}"))
            } else {
                AppError::from(error)
            }
        })?;
        let _ = inserted;
    }

    tx.commit().await?;

    log_activity(
        &state.pool,
        &admin.0.email,
        &format!("Created new team: {name}"),
    )
    .await;

    Ok((StatusCode::CREATED, Json(team)))
}

/// `PUT /teams/:id` (admin only)
pub async fn update_team(
    State(state): State<AppState>,
    Path(id): Path<String>,
    _admin: AdminUser,
    ApiJson(payload): ApiJson<UpdateTeamRequest>,
) -> Result<Json<Team>, AppError> {
    let team_id: i32 = id
        .parse()
        .map_err(|_| AppError::bad_request("invalid team ID"))?;
    let name = payload.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::bad_request("Team name is required"));
    }

    let team = sqlx::query_as::<_, Team>(
        "UPDATE teams SET name = $1 WHERE team_id = $2 \
         RETURNING team_id AS id, name, created_at",
    )
    .bind(&name)
    .bind(team_id)
    .fetch_optional(&state.pool)
    .await?
    .ok_or_else(|| AppError::not_found("Team not found"))?;

    Ok(Json(team))
}

/// `DELETE /teams/:id` (admin only)
pub async fn delete_team(
    State(state): State<AppState>,
    Path(id): Path<String>,
    admin: AdminUser,
) -> Result<Json<Value>, AppError> {
    let team_id: i32 = id
        .parse()
        .map_err(|_| AppError::bad_request("invalid team ID"))?;

    let team = fetch_team(&state.pool, team_id)
        .await?
        .ok_or_else(|| AppError::not_found("Team not found"))?;

    sqlx::query("DELETE FROM teams WHERE team_id = $1")
        .bind(team_id)
        .execute(&state.pool)
        .await?;

    log_activity(
        &state.pool,
        &admin.0.email,
        &format!("Deleted team: {}", team.name),
    )
    .await;

    Ok(Json(json!({ "message": "Team deleted successfully" })))
}

/// `POST /teams/members` (admin only)
pub async fn add_team_member(
    State(state): State<AppState>,
    admin: AdminUser,
    ApiJson(payload): ApiJson<AddTeamMemberRequest>,
) -> Result<Json<Value>, AppError> {
    let email = normalize_email(&payload.email);

    let team_exists: Option<i32> =
        sqlx::query_scalar("SELECT team_id FROM teams WHERE team_id = $1")
            .bind(payload.team_id)
            .fetch_optional(&state.pool)
            .await?;
    if team_exists.is_none() {
        return Err(AppError::not_found("Team not found"));
    }

    let user_exists: Option<String> =
        sqlx::query_scalar("SELECT email FROM users WHERE email = $1")
            .bind(&email)
            .fetch_optional(&state.pool)
            .await?;
    if user_exists.is_none() {
        return Err(AppError::bad_request("User not found"));
    }

    let existing: Option<String> =
        sqlx::query_scalar("SELECT email FROM team_members WHERE team_id = $1 AND email = $2")
            .bind(payload.team_id)
            .bind(&email)
            .fetch_optional(&state.pool)
            .await?;
    if existing.is_some() {
        return Err(AppError::bad_request("User already in team"));
    }

    sqlx::query("INSERT INTO team_members (team_id, email) VALUES ($1, $2)")
        .bind(payload.team_id)
        .bind(&email)
        .execute(&state.pool)
        .await
        .map_err(|error| {
            if is_unique_violation(&error) {
                AppError::bad_request("User already in team")
            } else {
                AppError::from(error)
            }
        })?;

    log_activity(
        &state.pool,
        &admin.0.email,
        &format!("Added user {email} to team {}", payload.team_id),
    )
    .await;

    Ok(Json(json!({ "message": "Member added successfully" })))
}

/// `GET /teams/byuser/:email`
pub async fn get_teams_by_user(
    State(state): State<AppState>,
    Path(email): Path<String>,
    _user: AuthUser,
) -> Result<Json<Vec<Team>>, AppError> {
    let email = normalize_email(&email);

    let mut teams = sqlx::query_as::<_, Team>(
        "SELECT t.team_id AS id, t.name, t.created_at FROM teams t \
         WHERE EXISTS (SELECT 1 FROM team_members tm \
                       WHERE tm.team_id = t.team_id AND tm.email = $1) \
         ORDER BY t.team_id",
    )
    .bind(&email)
    .fetch_all(&state.pool)
    .await?;

    for team in &mut teams {
        team.team_members = Some(vec![TeamMember {
            team_id: team.id,
            email: email.clone(),
            users: None,
        }]);
    }

    Ok(Json(teams))
}
