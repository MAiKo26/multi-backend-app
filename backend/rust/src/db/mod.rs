pub mod schema;
pub mod seed;

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

use crate::error::AppError;

pub async fn connect(database_url: &str) -> Result<PgPool, AppError> {
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(database_url)
        .await
        .map_err(|error| AppError::internal(format!("failed to connect to PostgreSQL: {error}")))?;
    Ok(pool)
}

/// Create tables if they do not exist. Safe to run on every boot.
pub async fn init_schema(pool: &PgPool) -> Result<(), AppError> {
    sqlx::raw_sql(schema::SCHEMA_SQL).execute(pool).await?;
    Ok(())
}
