use std::env;
use std::path::PathBuf;

/// Application configuration loaded from environment variables (and `.env`).
#[derive(Debug, Clone)]
pub struct Config {
    pub port: u16,
    pub database_url: String,
    pub jwt_secret: String,
    pub base_website_url: String,
    pub cors_origin: String,
    pub upload_dir: PathBuf,
    pub smtp: SmtpConfig,
}

#[derive(Debug, Clone)]
pub struct SmtpConfig {
    pub host: Option<String>,
    pub port: u16,
    pub user: Option<String>,
    pub password: Option<String>,
    pub from: String,
}

impl Config {
    pub fn from_env() -> Self {
        dotenvy::dotenv().ok();

        let port = env_or("PORT", "3636").parse::<u16>().unwrap_or_else(|_| {
            tracing::warn!("Invalid PORT value, falling back to 3636");
            3636
        });

        let smtp_host = env_opt("SMTP_HOST");
        let smtp_user = env_opt("SMTP_USER");
        let smtp_password = env_opt("SMTP_PASS").or_else(|| env_opt("SMTP_PASSWORD"));
        let smtp_from = env_opt("SMTP_FROM")
            .or_else(|| smtp_user.clone())
            .unwrap_or_else(|| "no-reply@localhost".to_string());

        let upload_dir = env_opt("UPLOAD_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(default_upload_dir);

        Self {
            port,
            database_url: env_or(
                "DATABASE_URL",
                "postgres://admin:password@localhost:5432/mydb",
            ),
            jwt_secret: env_or("JWT_SECRET", "supersecret"),
            base_website_url: env_or("BASE_WEBSITE_URL", "http://localhost:5173"),
            cors_origin: env_or("CORS_ORIGIN", "http://localhost:5173"),
            upload_dir,
            smtp: SmtpConfig {
                host: smtp_host,
                port: env_or("SMTP_PORT", "587").parse().unwrap_or(587),
                user: smtp_user,
                password: smtp_password,
                from: smtp_from,
            },
        }
    }
}

/// Default to the shared `backend/uploads` directory used by the other backends.
fn default_upload_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../uploads")
}

fn env_or(key: &str, default: &str) -> String {
    env_opt(key).unwrap_or_else(|| default.to_string())
}

fn env_opt(key: &str) -> Option<String> {
    env::var(key).ok().filter(|value| !value.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_upload_dir_points_to_backend_uploads() {
        let dir = default_upload_dir();
        assert!(dir.ends_with("uploads"));
        assert!(dir.to_string_lossy().contains("backend"));
    }

    #[test]
    fn env_opt_treats_empty_as_none() {
        // SAFETY: test-only single-threaded env mutation; unique key name.
        unsafe { env::set_var("RUST_BACKEND_TEST_EMPTY", "   ") };
        assert_eq!(env_opt("RUST_BACKEND_TEST_EMPTY"), None);
        unsafe { env::remove_var("RUST_BACKEND_TEST_EMPTY") };
    }
}
