use chrono::Utc;
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};

use crate::error::AppError;

/// Session/token lifetime, matching the Express + Go backends (1 hour).
pub const TOKEN_TTL_SECS: i64 = 3600;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Claims {
    pub email: String,
    pub role: String,
    pub exp: usize,
    pub iat: usize,
}

pub fn generate_token(email: &str, role: &str, secret: &str) -> Result<String, AppError> {
    let now = Utc::now().timestamp();
    let claims = Claims {
        email: email.to_string(),
        role: role.to_string(),
        iat: now as usize,
        exp: (now + TOKEN_TTL_SECS) as usize,
    };

    let encoding_key = EncodingKey::from_secret(secret.as_bytes())
        .map_err(|error| AppError::internal(format!("invalid JWT secret: {error}")))?;
    encode(&Header::new(Algorithm::HS256), &claims, &encoding_key)
        .map_err(|error| AppError::internal(format!("failed to generate token: {error}")))
}

/// Validate signature, algorithm and expiry. Expired/invalid tokens map to 403 like Express.
pub fn validate_token(token: &str, secret: &str) -> Result<Claims, AppError> {
    let validation = Validation::new(Algorithm::HS256);
    let decoding_key = DecodingKey::from_secret(secret.as_bytes())
        .map_err(|_| AppError::forbidden("Invalid Token"))?;
    decode::<Claims>(token, &decoding_key, &validation)
        .map(|data| data.claims)
        .map_err(|_| AppError::forbidden("Invalid Token"))
}

/// Decode claims without checking expiry. Used when logging out an expired session.
pub fn decode_token_ignore_expiry(token: &str, secret: &str) -> Option<Claims> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.validate_exp = false;
    validation.required_spec_claims.clear();
    let decoding_key = DecodingKey::from_secret(secret.as_bytes()).ok()?;
    decode::<Claims>(token, &decoding_key, &validation)
        .ok()
        .map(|data| data.claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "test-secret";

    #[test]
    fn generate_and_validate_roundtrip() {
        let token = generate_token("admin@example.com", "admin", SECRET).unwrap();
        let claims = validate_token(&token, SECRET).unwrap();
        assert_eq!(claims.email, "admin@example.com");
        assert_eq!(claims.role, "admin");
        assert!(claims.exp > claims.iat);
        assert_eq!(claims.exp - claims.iat, TOKEN_TTL_SECS as usize);
    }

    #[test]
    fn rejects_wrong_secret() {
        let token = generate_token("admin@example.com", "admin", SECRET).unwrap();
        let error = validate_token(&token, "other-secret").unwrap_err();
        assert!(matches!(error, AppError::Forbidden(_)));
    }

    #[test]
    fn rejects_expired_token() {
        let now = Utc::now().timestamp() as usize;
        let claims = Claims {
            email: "admin@example.com".to_string(),
            role: "admin".to_string(),
            iat: now - 7200,
            exp: now - 3600,
        };
        let encoding_key = EncodingKey::from_secret(SECRET.as_bytes()).unwrap();
        let token = encode(&Header::new(Algorithm::HS256), &claims, &encoding_key).unwrap();
        assert!(validate_token(&token, SECRET).is_err());
        // Logout can still identify the user from an expired token.
        assert_eq!(
            decode_token_ignore_expiry(&token, SECRET).unwrap().email,
            "admin@example.com"
        );
    }
}
