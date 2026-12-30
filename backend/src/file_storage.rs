use std::path::PathBuf;

use axum::body::Body;
use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum_extra::response::Attachment;
use common::error::Error;
use tokio_util::io::ReaderStream;
use tracing::{info, warn};

use crate::auth::AuthAny;

pub const FILES_DIR: &str = "files";
const CACHE_CONTROL_IMMUTABLE: &str = "private, max-age=31536000, immutable";

pub fn hash(data: &[u8]) -> String {
    blake3::hash(data).to_hex().to_string()
}

pub fn path_of_file(hash: &str) -> Result<PathBuf, Error> {
    if hash.len() != blake3::OUT_LEN * 2
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::InternalServerError("invalid hash".to_string()));
    }
    Ok(PathBuf::new()
        .join(FILES_DIR)
        .join(&hash[0..2])
        .join(&hash[2..4])
        .join(hash))
}

fn if_none_match_matches(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .any(|candidate| {
            candidate == "*" || candidate.strip_prefix("W/").unwrap_or(candidate) == etag
        })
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
        std::fs::write(&tempfile, &data)
            .and_then(|()| std::fs::rename(&tempfile, &save_path))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&tempfile);
            })
    })
    .await
    .map_err(tokio::io::Error::other)??;
    Ok(hash)
}

pub async fn get_file(
    Path((hash, filename)): Path<(String, String)>,
    user: AuthAny,
    headers: HeaderMap,
) -> Result<Response, Error> {
    info!(?user, ?filename, ?hash, "File access attempt");
    let path = path_of_file(&hash).map_err(|err| {
        warn!(%hash, %err, "Requested invalid hash");
        Error::NotFound
    })?;
    let file = tokio::fs::File::open(&path).await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            warn!(%hash, "File not found");
            Error::NotFound
        } else {
            Error::from(err)
        }
    })?;
    let etag_str = format!("\"{hash}\"");

    if if_none_match_matches(&headers, &etag_str) {
        return Ok(Response::builder()
            .status(StatusCode::NOT_MODIFIED)
            .header(header::ETAG, &etag_str)
            .header(header::CACHE_CONTROL, CACHE_CONTROL_IMMUTABLE)
            .body(Body::empty())
            .unwrap());
    }

    let meta = file.metadata().await?;
    Ok(Attachment::new(
        Response::builder()
            .header(header::ETAG, &etag_str)
            .header(header::CACHE_CONTROL, CACHE_CONTROL_IMMUTABLE)
            .header(header::CONTENT_LENGTH, meta.len())
            .body(Body::from_stream(ReaderStream::new(file)))
            .unwrap(),
    )
    .filename(filename)
    .content_type("application/octet-stream")
    .into_response())
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    #[test]
    fn if_none_match_parsing() {
        let etag = "\"abc123\"";

        let mut headers = HeaderMap::new();
        assert!(!if_none_match_matches(&headers, etag));

        headers.insert(header::IF_NONE_MATCH, HeaderValue::from_static("\"other\""));
        assert!(!if_none_match_matches(&headers, etag));

        headers.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_static("\"abc123\""),
        );
        assert!(if_none_match_matches(&headers, etag));

        headers.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_static("W/\"abc123\""),
        );
        assert!(if_none_match_matches(&headers, etag));

        headers.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_static("\"foo\", \"abc123\", \"bar\""),
        );
        assert!(if_none_match_matches(&headers, etag));

        headers.insert(header::IF_NONE_MATCH, HeaderValue::from_static("*"));
        assert!(if_none_match_matches(&headers, etag));
    }
}
