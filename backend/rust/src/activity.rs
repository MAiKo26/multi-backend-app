use sqlx::PgPool;
use uuid::Uuid;

/// Best-effort activity log entry; failures are logged and never fail the request.
pub async fn log_activity(pool: &PgPool, user_id: &str, description: &str) {
    let id = Uuid::new_v4().simple().to_string();
    if let Err(error) = sqlx::query(
        "INSERT INTO activity_history (history_id, user_id, description) VALUES ($1, $2, $3)",
    )
    .bind(id)
    .bind(user_id)
    .bind(description)
    .execute(pool)
    .await
    {
        tracing::error!(%error, "Failed to log activity");
    }
}
