use std::path::Path;

use chrono::Utc;

use crate::error::AppError;

/// Same 10 MB cap as the Go backend.
pub const MAX_UPLOAD_SIZE: usize = 10 * 1024 * 1024;

/// Keep only a safe base name + alphanumeric extension, preventing path traversal.
pub fn sanitize_filename(original: &str) -> String {
    let path = Path::new(original);
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("file");
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");

    let clean_stem: String = stem
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let clean_stem = if clean_stem.is_empty() {
        "file".to_string()
    } else {
        clean_stem
    };

    let clean_extension: String = extension
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();

    if clean_extension.is_empty() {
        clean_stem
    } else {
        format!("{clean_stem}.{clean_extension}")
    }
}

/// Persist an uploaded file under `upload_dir` and return its public URL path.
pub async fn save_upload(
    upload_dir: &Path,
    original_name: &str,
    bytes: &[u8],
) -> Result<String, AppError> {
    if bytes.is_empty() {
        return Err(AppError::bad_request("Uploaded file is empty"));
    }
    if bytes.len() > MAX_UPLOAD_SIZE {
        return Err(AppError::bad_request("File too large (max 10MB)"));
    }

    tokio::fs::create_dir_all(upload_dir).await?;

    let filename = format!(
        "{}-{}",
        Utc::now().timestamp_millis(),
        sanitize_filename(original_name)
    );
    let destination = upload_dir.join(&filename);
    tokio::fs::write(&destination, bytes).await?;

    Ok(format!("/uploads/{filename}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_path_traversal_and_special_characters() {
        assert_eq!(sanitize_filename("../../evil file.png"), "evil_file.png");
        assert_eq!(sanitize_filename("C:\\tmp\\photo (1).JPG"), "photo__1_.JPG");
        assert_eq!(sanitize_filename(""), "file");
        assert_eq!(sanitize_filename("noext"), "noext");
        assert_eq!(sanitize_filename(".hidden"), "_hidden");
    }

    #[tokio::test]
    async fn saves_file_and_returns_public_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = save_upload(dir.path(), "avatar.png", b"fake-image-bytes")
            .await
            .unwrap();
        assert!(path.starts_with("/uploads/"));
        assert!(path.ends_with("-avatar.png"));
        let filename = path.trim_start_matches("/uploads/");
        assert!(dir.path().join(filename).exists());
    }

    #[tokio::test]
    async fn rejects_empty_and_oversized_files() {
        let dir = tempfile::tempdir().unwrap();
        let empty = save_upload(dir.path(), "a.png", b"").await.unwrap_err();
        assert!(matches!(empty, AppError::BadRequest(_)));

        let too_big = vec![0u8; MAX_UPLOAD_SIZE + 1];
        let error = save_upload(dir.path(), "big.bin", &too_big)
            .await
            .unwrap_err();
        assert!(matches!(error, AppError::BadRequest(_)));
    }
}
