use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

/// Public user representation. Sensitive auth fields (password hash, tokens) are never selected
/// into this struct.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub email: String,
    pub name: String,
    pub avatar: Option<String>,
    pub phone_number: Option<String>,
    pub role: String,
    pub is_verified: bool,
    pub last_login: Option<NaiveDateTime>,
    pub subscription_status: Option<String>,
    pub subscription_id: Option<String>,
    pub customer_id: Option<String>,
    pub mba_points: Option<i32>,
    pub email_notifications: Option<bool>,
    pub push_notifications: Option<bool>,
    pub created_at: NaiveDateTime,
}

/// Column list matching [`User`]; alias `avatar_url` to `avatar`.
/// A macro (rather than a `const`) so `concat!` keeps every query a `&'static str`,
/// which `sqlx 0.9` requires for its injection-safety check.
#[macro_export]
macro_rules! user_columns {
    () => {
        "email, name, avatar_url AS avatar, phone_number, role, \
         is_verified, last_login, subscription_status, subscription_id, customer_id, mba_points, \
         email_notifications, push_notifications, created_at"
    };
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct UserSettings {
    pub user_email: String,
    pub email_digest: Option<bool>,
    pub task_reminders: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    #[serde(flatten)]
    pub user: User,
    pub user_settings: Option<UserSettings>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    pub id: i32,
    pub name: String,
    pub created_at: NaiveDateTime,
    #[sqlx(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_members: Option<Vec<TeamMember>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct TeamMember {
    pub team_id: i32,
    pub email: String,
    #[sqlx(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub users: Option<ActivityUser>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub created_at: NaiveDateTime,
    pub team_id: i32,
    #[sqlx(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tasks: Option<Vec<Task>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub name: String,
    pub description: String,
    pub created_at: NaiveDateTime,
    pub project_id: String,
    pub stars: i32,
    pub finished: bool,
    pub finished_by: Option<String>,
    #[sqlx(skip)]
    pub task_comments: Vec<TaskComment>,
    #[sqlx(skip)]
    pub starred_tasks: Vec<StarredTask>,
}

/// Column list matching [`Task`], exposed as a macro for `concat!` in static SQL queries.
#[macro_export]
macro_rules! task_columns {
    () => {
        "task_id AS id, name, description, created_at, project_id, \
         COALESCE(stars, 0) AS stars, finished, finished_by"
    };
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct TaskComment {
    pub id: String,
    pub task_id: Option<String>,
    pub user_id: Option<String>,
    pub content: String,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct StarredTask {
    pub task_id: Option<String>,
    pub user_id: Option<String>,
    pub created_at: NaiveDateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityUser {
    pub email: String,
    pub name: String,
    pub avatar: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub id: String,
    pub user_id: Option<String>,
    pub description: String,
    pub done_at: NaiveDateTime,
    pub users: Option<ActivityUser>,
}

#[derive(Debug, FromRow)]
pub struct ActivityRow {
    pub id: String,
    pub user_id: Option<String>,
    pub description: String,
    pub done_at: NaiveDateTime,
    pub user_email: Option<String>,
    pub user_name: Option<String>,
    pub user_avatar: Option<String>,
}

impl From<ActivityRow> for Activity {
    fn from(row: ActivityRow) -> Self {
        let users = row.user_email.map(|email| ActivityUser {
            email,
            name: row.user_name.unwrap_or_default(),
            avatar: row.user_avatar,
        });
        Self {
            id: row.id,
            user_id: row.user_id,
            description: row.description,
            done_at: row.done_at,
            users,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: i32,
    pub room_id: Option<String>,
    pub sender_id: Option<String>,
    pub content: String,
    pub created_at: NaiveDateTime,
    pub read_by: Option<String>,
}

/// Incoming WebSocket chat payload sent by the frontend.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessageInput {
    #[serde(default)]
    pub room_id: Option<String>,
    pub sender_id: String,
    pub content: String,
    #[serde(default)]
    pub read_by: Option<serde_json::Value>,
    #[serde(default)]
    pub created_at: Option<String>,
}
