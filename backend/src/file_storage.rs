use std::path::PathBuf;

use axum::extract::Path;
use axum_extra::response::Attachment;
use common::error::Error;
use tracing::{info, warn};

use crate::auth::AuthAny;

pub const FILES_DIR: &str = "files";

pub fn hash(data: &[u8]) -> String {
    blake3::hash(data).to_hex().to_string()
}

pub fn path_of_file(hash: &str) -> Result<PathBuf, Error> {
    if !hash.chars().all(|x| x.is_ascii_hexdigit()) || hash.len() != blake3::OUT_LEN * 2 {
        return Err(Error::InternalServerError("invalid hash".to_string()));
    }
    Ok(PathBuf::new()
        .join(FILES_DIR)
        .join(&hash[0..2])
        .join(&hash[2..4])
        .join(hash))
}

pub async fn save_file(data: &[u8]) -> Result<String, tokio::io::Error> {
    let hash = hash(data);
    let save_path = path_of_file(&hash).map_err(tokio::io::Error::other)?;
    if tokio::fs::try_exists(&save_path).await? {
        return Ok(hash);
    }
    let data = data.to_vec();
    let hash_clone = hash.clone();
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        let parent = save_path.parent().unwrap();
        std::fs::create_dir_all(parent)?;
        let tempfile = parent.join(format!(".{hash_clone}.{}.tmp", uuid::Uuid::new_v4()));
        if let Err(err) = std::fs::write(&tempfile, &data) {
            let _ = std::fs::remove_file(&tempfile);
            return Err(err);
        }
        if let Err(err) = std::fs::rename(&tempfile, &save_path) {
            let _ = std::fs::remove_file(&tempfile);
            return Err(err);
        }
        Ok(())
    })
    .await
    .map_err(tokio::io::Error::other)??;
    Ok(hash)
}

pub async fn get_file(
    Path((hash, filename)): Path<(String, String)>,
    user: AuthAny,
) -> Result<impl axum::response::IntoResponse, Error> {
    info!(?user, ?filename, ?hash, "File access attempt");
    let path = path_of_file(&hash).map_err(|x| {
        warn!("requested invalid hash: {hash} err: {x}");
        Error::NotFound
    })?;
    let file_contents = tokio::fs::read(path).await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            warn!("File not found for hash {hash}");
            Error::NotFound
        } else {
            Error::from(err)
        }
    })?;
    Ok((
        [(
            axum::http::header::CACHE_CONTROL,
            "private, max-age=31536000, immutable",
        )],
        Attachment::new(file_contents)
            .filename(filename)
            .content_type("application/octet-stream"),
    ))
}
