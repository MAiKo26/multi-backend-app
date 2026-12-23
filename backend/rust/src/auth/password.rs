use crate::error::AppError;

/// Matches the bcrypt cost used by the Express and Go backends.
pub const BCRYPT_COST: u32 = 10;

/// Hash a password off the async runtime threads (bcrypt is CPU-bound).
pub async fn hash(password: String) -> Result<String, AppError> {
    tokio::task::spawn_blocking(move || bcrypt::hash(password, BCRYPT_COST))
        .await
        .map_err(|error| AppError::internal(format!("password task failed: {error}")))?
        .map_err(AppError::from)
}

/// Verify a password against a bcrypt hash off the async runtime threads.
pub async fn verify(password: String, hash: String) -> Result<bool, AppError> {
    tokio::task::spawn_blocking(move || bcrypt::verify(password, &hash))
        .await
        .map_err(|error| AppError::internal(format!("password task failed: {error}")))?
        .map_err(AppError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hash_and_verify_roundtrip() {
        let hashed = hash("123456789".to_string()).await.unwrap();
        assert_ne!(hashed, "123456789");
        assert!(
            verify("123456789".to_string(), hashed.clone())
                .await
                .unwrap()
        );
        assert!(!verify("wrong-password".to_string(), hashed).await.unwrap());
    }

    #[tokio::test]
    async fn hashes_use_cost_10() {
        let hashed = hash("secret".to_string()).await.unwrap();
        // bcrypt format: $2b$10$...
        assert!(hashed.starts_with("$2b$10$"));
    }
}
