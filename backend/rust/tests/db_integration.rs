//! Opt-in integration tests against a real PostgreSQL database.
//!
//! Run with:
//!   $env:TEST_DATABASE_URL = "postgres://admin:password@localhost:5432/mydb_test"
//!   cargo test --test db_integration -- --ignored
//!
//! They are marked `#[ignore]` so `cargo test` stays hermetic and never touches a developer DB
//! unless explicitly requested. Use a disposable database: tests seed and create/delete rows.

use std::net::SocketAddr;
use std::sync::OnceLock;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use rust_backend::auth::password;
use rust_backend::build_router;
use rust_backend::config::{Config, SmtpConfig};
use rust_backend::db;
use rust_backend::state::AppState;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message;
use tower::ServiceExt;
use uuid::Uuid;

/// Serialises the ignored DB tests when Cargo runs them in parallel against the same database.
static DB_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

async fn lock_db() -> tokio::sync::MutexGuard<'static, ()> {
    DB_LOCK.get_or_init(|| Mutex::new(())).lock().await
}

async fn test_pool() -> PgPool {
    let database_url = std::env::var("TEST_DATABASE_URL")
        .expect("TEST_DATABASE_URL must be set to run the DB integration tests");
    let pool = db::connect(&database_url)
        .await
        .expect("should connect to PostgreSQL");
    db::init_schema(&pool)
        .await
        .expect("schema DDL should be idempotent");
    db::seed::seed(&pool).await.expect("seed should succeed");
    pool
}

fn test_app(pool: &PgPool, upload_dir: &std::path::Path) -> Router {
    let config = Config {
        port: 3636,
        database_url: "postgres://unused".to_string(),
        jwt_secret: "integration-test-secret".to_string(),
        base_website_url: "http://localhost:5173".to_string(),
        cors_origin: "http://localhost:5173".to_string(),
        upload_dir: upload_dir.to_path_buf(),
        smtp: SmtpConfig {
            host: None,
            port: 587,
            user: None,
            password: None,
            from: "no-reply@localhost".to_string(),
        },
    };
    build_router(AppState::new(pool.clone(), config))
}

async fn send(app: &Router, mut req: Request<Body>) -> axum::response::Response {
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40_000))));
    app.clone().oneshot(req).await.expect("request should run")
}

async fn send_json(
    app: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let req = match body {
        Some(body) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("valid request"),
        None => builder.body(Body::empty()).expect("valid request"),
    };
    let response = send(app, req).await;
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body should collect")
        .to_bytes();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("body should be JSON")
    };
    (status, json)
}

async fn login(app: &Router, email: &str, password: &str) -> String {
    let (status, body) = send_json(
        app,
        Method::POST,
        "/auth/login",
        None,
        Some(json!({ "email": email, "password": password })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "login failed: {body}");
    body["token"]
        .as_str()
        .expect("login response should contain a token")
        .to_string()
}

async fn insert_verified_user(
    pool: &PgPool,
    email: &str,
    name: &str,
    role: &str,
    password_hash: &str,
) {
    sqlx::query(
        "INSERT INTO users (email, password, name, role, is_verified) \
         VALUES ($1, $2, $3, $4, true)",
    )
    .bind(email)
    .bind(password_hash)
    .bind(name)
    .bind(role)
    .execute(pool)
    .await
    .expect("test user should insert");
    sqlx::query(
        "INSERT INTO user_settings (user_email, email_digest, task_reminders) \
         VALUES ($1, true, true) ON CONFLICT (user_email) DO NOTHING",
    )
    .bind(email)
    .execute(pool)
    .await
    .expect("test user settings should insert");
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL pointing at a disposable PostgreSQL database"]
async fn schema_seed_and_seed_queries_work() {
    let _guard = lock_db().await;
    let pool = test_pool().await;

    db::init_schema(&pool)
        .await
        .expect("running schema DDL twice should succeed");
    db::seed::seed(&pool)
        .await
        .expect("seed should be idempotent");

    let user_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(user_count >= 5);

    let admin_role: Option<String> =
        sqlx::query_scalar("SELECT role FROM users WHERE email = 'admin@example.com'")
            .fetch_optional(&pool)
            .await
            .unwrap();
    assert_eq!(admin_role.as_deref(), Some("admin"));

    let team_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM teams")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(team_count >= 4);

    let task_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(task_count >= 3);

    let general_room: Option<String> =
        sqlx::query_scalar("SELECT room_id FROM chat_rooms WHERE room_id = 'general'")
            .fetch_optional(&pool)
            .await
            .unwrap();
    assert_eq!(general_room.as_deref(), Some("general"));
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL pointing at a disposable PostgreSQL database"]
async fn api_flows_against_real_database() {
    let _guard = lock_db().await;
    let pool = test_pool().await;
    let upload_dir = tempfile::tempdir().expect("temp upload dir");
    let app = test_app(&pool, upload_dir.path());

    let suffix = Uuid::new_v4().simple().to_string();
    let admin_email = format!("api-admin-{suffix}@example.com");
    let user_email = format!("api-user-{suffix}@example.com");
    let password_hash = password::hash("testpass123".to_string()).await.unwrap();
    insert_verified_user(&pool, &admin_email, "API Admin", "admin", &password_hash).await;

    // Auth: admin login + non-admin enforcement.
    let admin_token = login(&app, &admin_email, "testpass123").await;

    // POST /users creates a verified user (default), then that user can log in.
    let (status, created_user) = send_json(
        &app,
        Method::POST,
        "/users",
        Some(&admin_token),
        Some(json!({ "email": user_email, "password": "testpass123", "name": "API User" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created_user}");
    assert_eq!(created_user["email"], user_email);
    assert!(created_user.get("password").is_none());

    let user_token = login(&app, &user_email, "testpass123").await;
    let (status, body) = send_json(&app, Method::GET, "/teams", Some(&user_token), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["message"], "Admin access required");

    // GET /users omits sensitive fields.
    let (status, users) = send_json(&app, Method::GET, "/users", Some(&admin_token), None).await;
    assert_eq!(status, StatusCode::OK);
    let users = users.as_array().expect("users array");
    assert!(users.iter().all(|user| user.get("password").is_none()));

    // Teams: admin list with nested users, then CRUD.
    let (status, teams) = send_json(&app, Method::GET, "/teams", Some(&admin_token), None).await;
    assert_eq!(status, StatusCode::OK);
    let teams = teams.as_array().expect("teams array");
    let seeded_team = teams
        .iter()
        .find(|team| {
            team["teamMembers"]
                .as_array()
                .is_some_and(|members| !members.is_empty())
        })
        .expect("at least one seeded team has members");
    assert!(seeded_team["teamMembers"][0]["users"]["email"].is_string());

    let (status, team) = send_json(
        &app,
        Method::POST,
        "/teams",
        Some(&admin_token),
        Some(json!({ "name": format!("API Team {suffix}"), "memberEmails": [user_email] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{team}");
    let team_id = team["id"].as_i64().expect("team id");

    let (status, by_user) = send_json(
        &app,
        Method::GET,
        &format!("/teams/byuser/{user_email}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let by_user = by_user.as_array().expect("teams by user array");
    let matching_team = by_user
        .iter()
        .find(|team| team["id"].as_i64() == Some(team_id))
        .expect("created team should be listed for member");
    assert_eq!(matching_team["teamMembers"].as_array().unwrap().len(), 1);

    let (status, duplicate_member) = send_json(
        &app,
        Method::POST,
        "/teams/members",
        Some(&admin_token),
        Some(json!({ "teamId": team_id, "email": user_email })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{duplicate_member}");

    let (status, updated_team) = send_json(
        &app,
        Method::PUT,
        &format!("/teams/{team_id}"),
        Some(&admin_token),
        Some(json!({ "name": format!("API Team Renamed {suffix}") })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated_team}");
    assert_eq!(updated_team["name"], format!("API Team Renamed {suffix}"));

    // Projects: create, list with tasks, add member.
    let (status, project) = send_json(
        &app,
        Method::POST,
        "/projects",
        Some(&admin_token),
        Some(json!({ "name": format!("API Project {suffix}"), "teamId": team_id })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let project_id = project["id"].as_str().expect("project id").to_string();

    let (status, project_member) = send_json(
        &app,
        Method::POST,
        "/projects/members",
        Some(&admin_token),
        Some(json!({ "projectId": project_id, "email": user_email })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{project_member}");

    let (status, projects) = send_json(
        &app,
        Method::GET,
        &format!("/projects/{team_id}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let projects = projects.as_array().expect("projects array");
    assert!(
        projects
            .iter()
            .any(|project| project["id"] == project_id.as_str())
    );

    // Tasks: create, list, finish, comment, star toggle, delete.
    let (status, task) = send_json(
        &app,
        Method::POST,
        "/tasks",
        Some(&admin_token),
        Some(json!({
            "name": format!("API Task {suffix}"),
            "description": "integration task",
            "projectId": project_id,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{task}");
    let task_id = task["id"].as_str().expect("task id").to_string();
    assert_eq!(task["stars"], 0);
    assert!(task["taskComments"].as_array().unwrap().is_empty());

    let (status, updated_task) = send_json(
        &app,
        Method::PUT,
        &format!("/tasks/{task_id}"),
        Some(&admin_token),
        Some(json!({ "finished": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated_task}");
    assert_eq!(updated_task["finished"], true);
    assert_eq!(updated_task["finishedBy"], admin_email.as_str());
    assert_eq!(updated_task["name"], format!("API Task {suffix}"));

    let (status, comment) = send_json(
        &app,
        Method::POST,
        &format!("/tasks/comments/{task_id}"),
        Some(&user_token),
        Some(json!({ "content": "integration comment" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{comment}");
    assert_eq!(comment["content"], "integration comment");

    for expected_stars in [1, 0] {
        let (status, star) = send_json(
            &app,
            Method::POST,
            &format!("/tasks/star/{task_id}"),
            Some(&user_token),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{star}");

        let (status, tasks) = send_json(&app, Method::GET, "/tasks", Some(&user_token), None).await;
        assert_eq!(status, StatusCode::OK);
        let task = tasks
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["id"] == task_id.as_str())
            .expect("task should be listed");
        assert_eq!(task["stars"], expected_stars);
        assert_eq!(
            task["taskComments"].as_array().unwrap().len(),
            1,
            "comment should be attached"
        );
        let stars = task["starredTasks"].as_array().unwrap();
        assert_eq!(stars.len(), usize::try_from(expected_stars).unwrap());
    }

    // Profile + settings + multipart update.
    let (status, profile) = send_json(&app, Method::GET, "/profile", Some(&user_token), None).await;
    assert_eq!(status, StatusCode::OK, "{profile}");
    assert_eq!(profile["email"], user_email.as_str());
    assert!(profile["userSettings"].is_object());
    assert!(profile.get("password").is_none());

    let (status, settings) = send_json(
        &app,
        Method::PUT,
        "/profile/settings",
        Some(&user_token),
        Some(json!({ "emailDigest": false, "taskReminders": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    let (_, profile) = send_json(&app, Method::GET, "/profile", Some(&user_token), None).await;
    assert_eq!(profile["userSettings"]["emailDigest"], false);
    assert_eq!(profile["userSettings"]["taskReminders"], false);

    let boundary = "----integration-boundary";
    let multipart_body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\nAPI User Updated\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"phoneNumber\"\r\n\r\n555-1234\r\n\
         --{boundary}--\r\n"
    );
    let request = Request::builder()
        .method(Method::PUT)
        .uri("/profile")
        .header(header::AUTHORIZATION, format!("Bearer {user_token}"))
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(multipart_body))
        .unwrap();
    let response = send(&app, request).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["name"], "API User Updated");
    assert_eq!(body["phoneNumber"], "555-1234");

    // Activity: completed task is logged with nested user.
    let (status, activity) =
        send_json(&app, Method::GET, "/activity", Some(&admin_token), None).await;
    assert_eq!(status, StatusCode::OK, "{activity}");
    let activity = activity.as_array().expect("activity array");
    assert!(activity.iter().any(|entry| {
        entry["description"] == format!("Completed task: API Task {suffix}")
            && entry["users"]["email"] == admin_email.as_str()
    }));

    let (status, user_activity) = send_json(
        &app,
        Method::GET,
        &format!("/activity/user/{admin_email}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        user_activity
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["userId"] == admin_email.as_str())
    );

    // Upload + static serving.
    let upload_boundary = "----upload-boundary";
    let upload_body = format!(
        "--{upload_boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"api avatar.txt\"\r\n\
         Content-Type: text/plain\r\n\r\nhello upload\r\n--{upload_boundary}--\r\n"
    );
    let request = Request::builder()
        .method(Method::POST)
        .uri("/upload/avatar")
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={upload_boundary}"),
        )
        .body(Body::from(upload_body))
        .unwrap();
    let response = send(&app, request).await;
    assert_eq!(response.status(), StatusCode::OK);
    let uploaded: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let path = uploaded["path"].as_str().expect("upload path");
    assert!(path.starts_with("/uploads/"));
    assert!(uploaded["fileName"].as_str().unwrap().ends_with(".txt"));

    let request = Request::builder()
        .method(Method::GET)
        .uri(path)
        .body(Body::empty())
        .unwrap();
    let response = send(&app, request).await;
    assert_eq!(response.status(), StatusCode::OK);
    let served = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&served[..], b"hello upload");

    // Chat history (seeded general room).
    let (status, history) = send_json(
        &app,
        Method::GET,
        "/chat/history/general",
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!history.as_array().expect("history array").is_empty());

    // Missing entities return 404; delete created rows.
    let (status, _) = send_json(
        &app,
        Method::DELETE,
        "/teams/999999",
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/tasks/{task_id}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/projects/{project_id}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/teams/{team_id}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/users/{user_email}"),
        Some(&admin_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Best-effort cleanup of the test admin (activity rows cascade).
    let _ = sqlx::query("DELETE FROM users WHERE email = $1")
        .bind(&admin_email)
        .execute(&pool)
        .await;
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL pointing at a disposable PostgreSQL database"]
async fn websocket_chat_broadcasts_and_persists() {
    let _guard = lock_db().await;
    let pool = test_pool().await;
    let upload_dir = tempfile::tempdir().expect("temp upload dir");
    let app = test_app(&pool, upload_dir.path());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("ephemeral listener");
    let addr = listener.local_addr().expect("listener address");
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async {
            let _ = shutdown_rx.await;
        })
        .await
        .expect("test server should run");
    });

    let (mut sender, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/chat/general"))
        .await
        .expect("sender should connect");
    // `/chat/` maps to the general room as well.
    let (mut receiver, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/chat/"))
        .await
        .expect("receiver should connect");

    let content = format!("ws integration {}", Uuid::new_v4().simple());
    let payload = json!({
        "content": content,
        "roomId": "general",
        "senderId": "admin@example.com",
        "createdAt": "2026-01-01T00:00:00.000Z",
    })
    .to_string();
    sender
        .send(Message::Text(payload.clone().into()))
        .await
        .expect("message should send");

    let received = tokio::time::timeout(Duration::from_secs(5), receiver.next())
        .await
        .expect("receiver should get broadcast in time")
        .expect("stream should yield a message")
        .expect("message should be valid");
    match received {
        Message::Text(text) => {
            let parsed: Value = serde_json::from_str(&text).expect("broadcast should be JSON");
            assert_eq!(parsed["content"], content.as_str());
        }
        other => panic!("expected text message, got {other:?}"),
    }

    // The sender already appended its own message locally and should not receive an echo.
    let echo = tokio::time::timeout(Duration::from_millis(300), sender.next()).await;
    assert!(echo.is_err(), "sender should not receive its own message");

    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM chat_messages WHERE content = $1")
        .bind(&content)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored, 1, "message should be persisted once");

    let _ = sender.close(None).await;
    let _ = receiver.close(None).await;
    let _ = shutdown_tx.send(());
    let _ = tokio::time::timeout(Duration::from_secs(5), server).await;

    let _ = sqlx::query("DELETE FROM chat_messages WHERE content = $1")
        .bind(&content)
        .execute(&pool)
        .await;
}
