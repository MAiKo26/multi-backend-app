use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::password;
use crate::error::AppError;

fn new_id() -> String {
    Uuid::new_v4().simple().to_string()
}

/// Seed data mirroring `backend/express/src/db/seed.ts`.
/// Skipped entirely when at least one user already exists.
pub async fn seed(pool: &PgPool) -> Result<(), AppError> {
    let user_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(pool)
        .await?;
    if user_count > 0 {
        tracing::info!("Database already seeded, skipping");
        return Ok(());
    }

    tracing::info!("Seeding database...");
    let password_hash = password::hash("123456789".to_string()).await?;

    let mut tx = pool.begin().await?;

    let users = [
        ("admin@example.com", "Admin User", "admin"),
        ("manager@example.com", "Project Manager", "user"),
        ("dev1@example.com", "Developer One", "user"),
        ("dev2@example.com", "Developer Two", "user"),
        ("tester@example.com", "QA Tester", "user"),
    ];

    for (email, name, role) in users {
        sqlx::query(
            "INSERT INTO users (email, password, name, role, is_verified) \
             VALUES ($1, $2, $3, $4, true)",
        )
        .bind(email)
        .bind(&password_hash)
        .bind(name)
        .bind(role)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO user_settings (user_email, email_digest, task_reminders) \
             VALUES ($1, true, true)",
        )
        .bind(email)
        .execute(&mut *tx)
        .await?;
    }

    let teams = [
        (1, "Frontend Team"),
        (2, "Backend Team"),
        (3, "DevOps Team"),
        (4, "QA Team"),
    ];
    for (id, name) in teams {
        sqlx::query("INSERT INTO teams (team_id, name) VALUES ($1, $2)")
            .bind(id)
            .bind(name)
            .execute(&mut *tx)
            .await?;
    }
    // Keep the serial sequence ahead of the explicitly seeded team IDs.
    sqlx::query(
        "SELECT setval(pg_get_serial_sequence('teams', 'team_id'), \
         (SELECT COALESCE(MAX(team_id), 1) FROM teams))",
    )
    .execute(&mut *tx)
    .await?;

    let team_members = [
        (1, "admin@example.com"),
        (2, "admin@example.com"),
        (3, "admin@example.com"),
        (4, "admin@example.com"),
        (1, "manager@example.com"),
        (2, "manager@example.com"),
        (1, "dev1@example.com"),
        (2, "dev2@example.com"),
        (4, "tester@example.com"),
    ];
    for (team_id, email) in team_members {
        sqlx::query("INSERT INTO team_members (team_id, email) VALUES ($1, $2)")
            .bind(team_id)
            .bind(email)
            .execute(&mut *tx)
            .await?;
    }

    let projects = [
        ("proj-fe-1", "Website Redesign", 1),
        ("proj-be-1", "API Development", 2),
        ("proj-qa-1", "Testing Framework", 4),
    ];
    for (id, name, team_id) in projects {
        sqlx::query("INSERT INTO projects (project_id, name, team_id) VALUES ($1, $2, $3)")
            .bind(id)
            .bind(name)
            .bind(team_id)
            .execute(&mut *tx)
            .await?;
    }

    let project_members = [
        ("proj-fe-1", "admin@example.com"),
        ("proj-fe-1", "manager@example.com"),
        ("proj-fe-1", "dev1@example.com"),
        ("proj-be-1", "admin@example.com"),
        ("proj-be-1", "manager@example.com"),
        ("proj-be-1", "dev2@example.com"),
        ("proj-qa-1", "admin@example.com"),
        ("proj-qa-1", "tester@example.com"),
    ];
    for (project_id, email) in project_members {
        sqlx::query("INSERT INTO project_members (project_id, email) VALUES ($1, $2)")
            .bind(project_id)
            .bind(email)
            .execute(&mut *tx)
            .await?;
    }

    let tasks = [
        (
            "task-1",
            "Design Homepage",
            "Create new homepage design",
            "proj-fe-1",
            2,
        ),
        (
            "task-2",
            "Implement Auth API",
            "Develop authentication endpoints",
            "proj-be-1",
            1,
        ),
        (
            "task-3",
            "Write E2E Tests",
            "Create end-to-end tests for main features",
            "proj-qa-1",
            0,
        ),
    ];
    for (id, name, description, project_id, stars) in tasks {
        sqlx::query(
            "INSERT INTO tasks (task_id, name, description, project_id, stars) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(id)
        .bind(name)
        .bind(description)
        .bind(project_id)
        .bind(stars)
        .execute(&mut *tx)
        .await?;
    }

    let comments = [
        (
            "task-1",
            "dev1@example.com",
            "Started working on the mockups",
        ),
        ("task-2", "dev2@example.com", "JWT implementation completed"),
    ];
    for (task_id, user_id, content) in comments {
        sqlx::query(
            "INSERT INTO task_comments (comment_id, task_id, user_id, content) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(new_id())
        .bind(task_id)
        .bind(user_id)
        .bind(content)
        .execute(&mut *tx)
        .await?;
    }

    let starred_tasks = [
        ("manager@example.com", "task-1"),
        ("dev1@example.com", "task-1"),
        ("dev2@example.com", "task-2"),
    ];
    for (user_id, task_id) in starred_tasks {
        sqlx::query("INSERT INTO starred_tasks (user_id, task_id) VALUES ($1, $2)")
            .bind(user_id)
            .bind(task_id)
            .execute(&mut *tx)
            .await?;
    }

    let notifications = [
        (
            "notif-1",
            "task_assignment",
            "New Task Assigned",
            "You have been assigned to 'Design Homepage'",
            "/tasks/task-1",
        ),
        (
            "notif-2",
            "comment",
            "New Comment",
            "New comment on 'Implement Auth API'",
            "/tasks/task-2",
        ),
    ];
    for (id, kind, title, content, link) in notifications {
        sqlx::query(
            "INSERT INTO notifications (notification_id, type, title, content, link) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(id)
        .bind(kind)
        .bind(title)
        .bind(content)
        .bind(link)
        .execute(&mut *tx)
        .await?;
    }

    let user_notifications = [
        ("dev1@example.com", "notif-1"),
        ("dev2@example.com", "notif-2"),
    ];
    for (user_id, notification_id) in user_notifications {
        sqlx::query("INSERT INTO user_notifications (user_id, notification_id) VALUES ($1, $2)")
            .bind(user_id)
            .bind(notification_id)
            .execute(&mut *tx)
            .await?;
    }

    let activities = [
        ("admin@example.com", "Created Frontend Team"),
        ("manager@example.com", "Created Website Redesign project"),
        ("dev1@example.com", "Added comment to Design Homepage task"),
    ];
    for (user_id, description) in activities {
        sqlx::query(
            "INSERT INTO activity_history (history_id, user_id, description) VALUES ($1, $2, $3)",
        )
        .bind(new_id())
        .bind(user_id)
        .bind(description)
        .execute(&mut *tx)
        .await?;
    }

    // General chat room + two starter messages (from the Go seed, mapped to Express users).
    sqlx::query("INSERT INTO chat_rooms (room_id) VALUES ('general') ON CONFLICT DO NOTHING")
        .execute(&mut *tx)
        .await?;
    for (sender_id, content) in [
        ("dev1@example.com", "Hey everyone!"),
        ("dev2@example.com", "Hi there!"),
    ] {
        sqlx::query(
            "INSERT INTO chat_messages (room_id, sender_id, content) VALUES ('general', $1, $2)",
        )
        .bind(sender_id)
        .bind(content)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    tracing::info!("Database seeded successfully");
    Ok(())
}
