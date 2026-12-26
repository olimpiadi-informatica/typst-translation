use std::any::{Any, TypeId};

use common::error::Error;
use gloo_net::http::{Request, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;

async fn parse_error_response(
    response: Response,
    auth_ctx: Option<(crate::user::ExtUserContext, u64)>,
) -> Error {
    let status = response.status();
    let status_text = response.status_text();
    let status_label = if status_text.is_empty() {
        format!("HTTP {status}")
    } else {
        format!("HTTP {status} {status_text}")
    };
    let Ok(body) = response.text().await else {
        return Error::NetworkError(status_label);
    };
    if let Ok(err) = serde_json::from_str::<Error>(&body) {
        if let Some((user_ctx, auth_gen)) = auth_ctx {
            match err {
                Error::LoginRequired | Error::LoginInvalidated => {
                    user_ctx.clear_if_generation(auth_gen);
                }
                Error::Forbidden if user_ctx.is_impersonating_untracked() => {
                    user_ctx.refresh_if_generation(auth_gen);
                }
                _ => {}
            }
        }
        return err;
    }
    let trimmed = body.trim();
    if trimmed.is_empty() || trimmed.starts_with('<') {
        Error::NetworkError(status_label)
    } else {
        let snippet: String = trimmed.chars().take(200).collect();
        Error::NetworkError(format!("HTTP {status}: {snippet}"))
    }
}

fn current_auth_context() -> Option<(crate::user::ExtUserContext, u64)> {
    let user_ctx = leptos::prelude::use_context::<crate::user::ExtUserContext>()?;
    let auth_gen = user_ctx.generation_untracked()?;
    Some((user_ctx, auth_gen))
}

async fn request<T: DeserializeOwned + Any>(request: Request) -> Result<T, Error> {
    let auth_ctx = current_auth_context();
    let response = request.send().await?;
    if response.status() >= 200 && response.status() < 300 {
        // workaround resp.json() not successfully decoding an empty response as ().
        let resp = if TypeId::of::<T>() == TypeId::of::<()>() {
            serde_json::from_str("null").unwrap()
        } else {
            response.json::<T>().await?
        };
        Ok(resp)
    } else {
        Err(parse_error_response(response, auth_ctx).await)
    }
}

pub async fn api_get<T: DeserializeOwned + Any>(url: &str) -> Result<T, Error> {
    request(Request::get(url).build()?).await
}

pub async fn api_post<Req: Serialize, Resp: DeserializeOwned + Any>(
    url: &str,
    req: &Req,
) -> Result<Resp, Error> {
    request(Request::post(url).json(req)?).await
}

pub async fn file_get(hash: &str, name: &str) -> Result<Vec<u8>, Error> {
    let auth_ctx = current_auth_context();
    let encoded_name = String::from(js_sys::encode_uri_component(name));
    let url = format!("/files/{hash}/{encoded_name}");
    let response = Request::get(&url).send().await?;
    if response.status() >= 200 && response.status() < 300 {
        Ok(response.binary().await?)
    } else {
        Err(parse_error_response(response, auth_ctx).await)
    }
}
