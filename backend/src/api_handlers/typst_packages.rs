use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use common::error::Error;
use common::typst_packages::TypstPackagePayload;
use reqwest::StatusCode;
use reqwest::header::{CONTENT_ENCODING, CONTENT_TYPE};

use crate::AppState;
use crate::auth::AuthAny;

fn is_valid_ident(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_valid_version(s: &str) -> bool {
    let mut parts = s.split('.');
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(a), Some(b), Some(c), None)
            if [a, b, c]
                .into_iter()
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u32>().is_ok())
    )
}

pub async fn get_typst_package(
    State(app_state): State<AppState>,
    _: AuthAny,
    Json(payload): Json<TypstPackagePayload>,
) -> Result<impl IntoResponse, Error> {
    if !is_valid_ident(&payload.namespace)
        || !is_valid_ident(&payload.name)
        || !is_valid_version(&payload.version)
    {
        return Err(Error::InvalidInput(
            "Invalid Typst package specification".to_string(),
        ));
    }

    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_ENCODING, "gzip".parse().unwrap());
    headers.insert(CONTENT_TYPE, "application/x-tar".parse().unwrap());

    if let Some(cached) = app_state.typst_packages.get(&payload) {
        return Ok((headers, cached.clone()));
    }

    let url = format!(
        "https://packages.typst.org/{}/{}-{}.tar.gz",
        payload.namespace, payload.name, payload.version
    );
    let response = app_state
        .reqwest
        .get(url)
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err(Error::NotFound);
    }
    let gz_data = response.error_for_status()?.bytes().await?;
    app_state.typst_packages.insert(payload, gz_data.clone());
    Ok((headers, gz_data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_package_identifiers() {
        assert!(is_valid_ident("preview"));
        assert!(is_valid_ident("cetz-plot_2"));
        assert!(!is_valid_ident(""));
        assert!(!is_valid_ident("../etc"));
        assert!(!is_valid_ident("foo/bar"));
        assert!(!is_valid_ident("a.b"));
        assert!(!is_valid_ident(&"a".repeat(65)));
    }

    #[test]
    fn validates_package_versions() {
        assert!(is_valid_version("0.1.0"));
        assert!(is_valid_version("12.34.56"));
        assert!(!is_valid_version(""));
        assert!(!is_valid_version("1.2"));
        assert!(!is_valid_version("1.2.3.4"));
        assert!(!is_valid_version("1.2.3-beta"));
        assert!(!is_valid_version("1..3"));
    }
}
