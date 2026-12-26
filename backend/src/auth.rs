use axum::Json;
use axum::extract::{FromRequestParts, OptionalFromRequestParts, State};
use axum::http::request::Parts;
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use common::error::Error;
use common::user::{ExtUser, LoginParams, User, WhoAmIResponse};
use derive_more::{Deref, DerefMut};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use tracing::{error, instrument};

use crate::AppState;
use crate::db_ops::user_db;

pub const COOKIE_NAME: &str = "__Host-typst-translation-login";

#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub user_id: Option<i64>,
    pub login_epoch: i64,
    pub admin: bool,
    pub staff: bool,
    /// Expiration time (as UTC timestamp)
    pub exp: i64,
}

impl Claims {
    fn from_auth_any(a: &Option<AuthAny>) -> Self {
        Claims {
            user_id: a.as_ref().and_then(|x| x.user.as_ref().map(|x| x.id)),
            login_epoch: a
                .as_ref()
                .and_then(|x| x.user.as_ref().map(|x| x.login_epoch))
                .unwrap_or_default(),
            admin: a.as_ref().is_some_and(|x| x.is_admin),
            staff: a.as_ref().is_some_and(|x| x.is_staff),
            exp: 0,
        }
    }
}

#[instrument(skip_all)]
pub fn generate_jwt(mut claims: Claims, jwt_signing_key: &str) -> String {
    claims.exp = chrono::Utc::now()
        .checked_add_signed(chrono::Duration::hours(24))
        .expect("valid timestamp")
        .timestamp();

    let header = Header::new(jsonwebtoken::Algorithm::HS256);
    encode(
        &header,
        &claims,
        &EncodingKey::from_secret(jwt_signing_key.as_bytes()).expect("non-empty jwt_signing_key"),
    )
    .expect("Failed to encode JWT")
}

#[instrument(skip_all)]
pub fn add_cookie(cookies: CookieJar, claims: Claims, state: &AppState) -> CookieJar {
    let token = generate_jwt(claims, &state.config.jwt_signing_key);
    cookies.add(
        Cookie::build((COOKIE_NAME, token))
            .path("/")
            .http_only(true)
            .same_site(SameSite::Lax)
            .secure(true)
            .build(),
    )
}

#[instrument(skip_all)]
pub fn remove_cookie(cookies: CookieJar) -> CookieJar {
    cookies.add(
        Cookie::build((COOKIE_NAME, ""))
            .path("/")
            .http_only(true)
            .same_site(SameSite::Lax)
            .secure(true)
            .max_age(time::Duration::seconds(0))
            .build(),
    )
}

fn resolve_existing_session(
    cookies: CookieJar,
    current_user: Result<Option<AuthAny>, (CookieJar, Error)>,
) -> (CookieJar, Result<Option<AuthAny>, Error>) {
    match current_user {
        Ok(u) => (cookies, Ok(u)),
        Err((removed, Error::LoginInvalidated)) => (removed, Ok(None)),
        Err((cookies, err)) => (cookies, Err(err)),
    }
}

#[instrument(skip_all)]
pub async fn login(
    State(state): State<AppState>,
    cookies: CookieJar,
    current_user: Result<Option<AuthAny>, (CookieJar, Error)>,
    Json(login_data): Json<LoginParams>,
) -> (CookieJar, Result<(), Error>) {
    let (cookies, current_user) = match resolve_existing_session(cookies, current_user) {
        (cookies, Ok(u)) => (cookies, u),
        (cookies, Err(err)) => return (cookies, Err(err)),
    };
    let pool = state.db();

    let user = match user_db::get_user_by_username(pool, &login_data.username).await {
        Ok(Some(user)) => user,
        Ok(None) => return (cookies, Err(Error::Forbidden)),
        Err(e) => return (cookies, Err(e)),
    };

    // Compare passwords directly (as per user instruction)
    if user.password != login_data.password {
        return (cookies, Err(Error::Forbidden));
    }

    // Do not update login_epoch, it is meant for password changes.
    let cookies = add_cookie(
        cookies,
        Claims {
            user_id: Some(user.id),
            login_epoch: user.login_epoch,
            ..Claims::from_auth_any(&current_user)
        },
        &state,
    );
    (cookies, Ok(()))
}

#[instrument(skip_all)]
pub async fn admin_login(
    State(state): State<AppState>,
    cookies: CookieJar,
    current_user: Result<Option<AuthAny>, (CookieJar, Error)>,
    Json(password): Json<String>,
) -> (CookieJar, Result<(), Error>) {
    let (cookies, current_user) = match resolve_existing_session(cookies, current_user) {
        (cookies, Ok(u)) => (cookies, u),
        (cookies, Err(err)) => return (cookies, Err(err)),
    };
    if password != state.config.admin_password {
        return (cookies, Err(Error::Forbidden));
    }
    let cookies = add_cookie(
        cookies,
        Claims {
            admin: true,
            ..Claims::from_auth_any(&current_user)
        },
        &state,
    );
    (cookies, Ok(()))
}

#[instrument(skip_all)]
pub async fn staff_login(
    State(state): State<AppState>,
    cookies: CookieJar,
    current_user: Result<Option<AuthAny>, (CookieJar, Error)>,
    Json(password): Json<String>,
) -> (CookieJar, Result<(), Error>) {
    let (cookies, current_user) = match resolve_existing_session(cookies, current_user) {
        (cookies, Ok(u)) => (cookies, u),
        (cookies, Err(err)) => return (cookies, Err(err)),
    };
    if password != state.config.staff_password {
        return (cookies, Err(Error::Forbidden));
    }
    let cookies = add_cookie(
        cookies,
        Claims {
            staff: true,
            ..Claims::from_auth_any(&current_user)
        },
        &state,
    );
    (cookies, Ok(()))
}

#[instrument(skip_all)]
pub async fn whoami(current_user: Option<AuthAny>) -> Json<WhoAmIResponse> {
    tracing::info!(user = ?current_user, "whoami");
    Json(current_user.map(|u| u.0))
}

#[instrument(skip_all)]
pub async fn logout(cookies: CookieJar) -> Result<CookieJar, Error> {
    Ok(remove_cookie(cookies))
}

#[derive(Debug, Deref, DerefMut)]
pub struct AuthUser(User);

#[derive(Debug)]
pub struct AuthAdmin;

#[derive(Debug)]
pub struct AuthStaff;

#[derive(Debug, Deref, DerefMut)]
pub struct AuthAny(ExtUser);

impl FromRequestParts<AppState> for AuthStaff {
    type Rejection = (CookieJar, Error);

    #[instrument(skip_all)]
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user = <AuthAny as FromRequestParts<_>>::from_request_parts(parts, state).await?;
        if user.is_admin || user.is_staff {
            Ok(AuthStaff)
        } else {
            let cookies = CookieJar::from_request_parts(parts, state).await.unwrap();
            Err((cookies, Error::Forbidden))
        }
    }
}

impl FromRequestParts<AppState> for AuthAdmin {
    type Rejection = (CookieJar, Error);

    #[instrument(skip_all)]
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user = <AuthAny as FromRequestParts<_>>::from_request_parts(parts, state).await?;
        if user.is_admin {
            Ok(AuthAdmin)
        } else {
            let cookies = CookieJar::from_request_parts(parts, state).await.unwrap();
            Err((cookies, Error::Forbidden))
        }
    }
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = (CookieJar, Error);

    #[instrument(skip_all)]
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user = <AuthAny as FromRequestParts<_>>::from_request_parts(parts, state).await?;
        match user.0.user {
            Some(u) => Ok(AuthUser(u)),
            None => {
                let cookies = CookieJar::from_request_parts(parts, state).await.unwrap();
                Err((cookies, Error::Forbidden))
            }
        }
    }
}

impl FromRequestParts<AppState> for AuthAny {
    type Rejection = (CookieJar, Error);

    #[instrument(skip_all)]
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user =
            <Self as OptionalFromRequestParts<AppState>>::from_request_parts(parts, state).await?;
        match user {
            Some(u) => Ok(u),
            None => {
                let cookies = CookieJar::from_request_parts(parts, state).await.unwrap();
                Err((cookies, Error::LoginRequired))
            }
        }
    }
}

impl OptionalFromRequestParts<AppState> for AuthAny {
    type Rejection = (CookieJar, Error);

    #[instrument(skip_all)]
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Option<Self>, Self::Rejection> {
        let cookies = CookieJar::from_request_parts(parts, state).await.unwrap();
        let Some(cookie) = cookies.get(COOKIE_NAME) else {
            return Ok(None);
        };

        if cookie.value().is_empty() {
            return Ok(None);
        }

        let jwt = cookie.value();
        let decoding_key = DecodingKey::from_secret(state.config.jwt_signing_key.as_bytes())
            .expect("non-empty jwt_signing_key");
        let validation = Validation::new(jsonwebtoken::Algorithm::HS256);

        let token_data = match decode::<Claims>(jwt, &decoding_key, &validation) {
            Ok(data) => data,
            Err(e) => {
                error!("JWT decoding error: {:?}", e);
                return Err((remove_cookie(cookies), Error::LoginInvalidated));
            }
        };

        let mut user = ExtUser {
            user: None,
            is_admin: token_data.claims.admin,
            is_staff: token_data.claims.staff,
        };

        if let Some(user_id) = token_data.claims.user_id {
            let pool = state.db();
            user.user = user_db::get_by_id(pool, user_id).await.map_err(|e| {
                error!("Failed to fetch user from DB: {e}");
                (
                    cookies.clone(),
                    Error::InternalServerError(format!("Failed to fetch user from DB: {e}")),
                )
            })?;

            if user
                .user
                .as_ref()
                .is_none_or(|x| x.login_epoch != token_data.claims.login_epoch)
            {
                if user.is_admin || user.is_staff {
                    user.user = None;
                } else {
                    return Err((remove_cookie(cookies), Error::LoginInvalidated));
                }
            }
        };

        if user.user.is_none() && !user.is_admin && !user.is_staff {
            Ok(None)
        } else {
            Ok(Some(AuthAny(user)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn test_state_with_user() -> (AppState, i64, &'static str) {
        let pool = sqlx::SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();

        let user_id: i64 = sqlx::query_scalar(
            "INSERT INTO users (username, password, login_epoch, automatic_translation_budget, tokens_used) VALUES (?, ?, ?, ?, ?) RETURNING id",
        )
        .bind("ukr")
        .bind("aaa")
        .bind(2_i64)
        .bind(0_i64)
        .bind(0_i64)
        .fetch_one(&pool)
        .await
        .unwrap();

        let secret = "secret_test_key_12345";
        let state = AppState::new(
            crate::config::AppConfig {
                jwt_signing_key: secret.to_string(),
                admin_password: "admin".to_string(),
                staff_password: "staff".to_string(),
                listen_address: "127.0.0.1:0".to_string(),
                gemini_api_key: String::new(),
            },
            pool,
        )
        .await
        .unwrap();
        (state, user_id, secret)
    }

    #[test]
    fn test_jwt_generation_and_decoding() {
        let claims = Claims {
            user_id: Some(1),
            login_epoch: 12345,
            admin: true,
            staff: false,
            exp: 0,
        };
        let secret = "secret_test_key_12345";
        let token = generate_jwt(claims, secret);
        assert!(!token.is_empty());

        let decoding_key = DecodingKey::from_secret(secret.as_bytes()).unwrap();
        let validation = Validation::new(jsonwebtoken::Algorithm::HS256);
        let token_data = decode::<Claims>(&token, &decoding_key, &validation).unwrap();
        assert_eq!(token_data.claims.user_id, Some(1));
        assert_eq!(token_data.claims.login_epoch, 12345);
        assert!(token_data.claims.admin);
        assert!(!token_data.claims.staff);
    }

    #[tokio::test]
    async fn test_stale_login_epoch_preserves_admin_and_staff_sessions() {
        let (state, user_id, secret) = test_state_with_user().await;

        let extract = |claims: Claims| {
            let state = state.clone();
            async move {
                let token = generate_jwt(claims, secret);
                let (mut parts, ()) = axum::http::Request::builder()
                    .header(axum::http::header::COOKIE, format!("{COOKIE_NAME}={token}"))
                    .body(())
                    .unwrap()
                    .into_parts();
                <AuthAny as OptionalFromRequestParts<AppState>>::from_request_parts(
                    &mut parts, &state,
                )
                .await
            }
        };

        let (jar, err) = extract(Claims {
            user_id: Some(user_id),
            login_epoch: 1,
            admin: false,
            staff: false,
            exp: 0,
        })
        .await
        .unwrap_err();
        assert_eq!(err, Error::LoginInvalidated);
        assert!(jar.get(COOKIE_NAME).is_some_and(|c| c.value().is_empty()));

        let admin = extract(Claims {
            user_id: Some(user_id),
            login_epoch: 1,
            admin: true,
            staff: false,
            exp: 0,
        })
        .await
        .unwrap()
        .unwrap();
        assert!(admin.is_admin);
        assert!(!admin.is_staff);
        assert!(admin.user.is_none());

        let staff = extract(Claims {
            user_id: Some(user_id + 999),
            login_epoch: 1,
            admin: false,
            staff: true,
            exp: 0,
        })
        .await
        .unwrap()
        .unwrap();
        assert!(staff.is_staff);
        assert!(staff.user.is_none());
    }

    #[tokio::test]
    async fn test_missing_cookie_and_role_mismatch_errors() {
        let (state, _user_id, secret) = test_state_with_user().await;

        let (mut parts, ()) = axum::http::Request::builder()
            .body(())
            .unwrap()
            .into_parts();
        let (jar, err) =
            <AuthAny as FromRequestParts<AppState>>::from_request_parts(&mut parts, &state)
                .await
                .unwrap_err();
        assert_eq!(err, Error::LoginRequired);
        assert!(jar.get(COOKIE_NAME).is_none());

        let (mut parts, ()) = axum::http::Request::builder()
            .body(())
            .unwrap()
            .into_parts();
        let (jar, err) =
            <AuthUser as FromRequestParts<AppState>>::from_request_parts(&mut parts, &state)
                .await
                .unwrap_err();
        assert_eq!(err, Error::LoginRequired);
        assert!(jar.get(COOKIE_NAME).is_none());

        let admin_token = generate_jwt(
            Claims {
                user_id: None,
                login_epoch: 0,
                admin: true,
                staff: false,
                exp: 0,
            },
            secret,
        );
        let (mut parts, ()) = axum::http::Request::builder()
            .header(
                axum::http::header::COOKIE,
                format!("{COOKIE_NAME}={admin_token}"),
            )
            .body(())
            .unwrap()
            .into_parts();
        let (jar, err) =
            <AuthUser as FromRequestParts<AppState>>::from_request_parts(&mut parts, &state)
                .await
                .unwrap_err();
        assert_eq!(err, Error::Forbidden);
        let resp = axum::response::IntoResponse::into_response((jar, err));
        assert_eq!(resp.status(), axum::http::StatusCode::FORBIDDEN);
        assert_eq!(
            resp.headers()
                .get_all(axum::http::header::SET_COOKIE)
                .iter()
                .count(),
            0
        );
    }

    #[tokio::test]
    async fn test_login_clears_invalid_cookie_on_failure_and_propagates_internal_error() {
        let (state, _user_id, _secret) = test_state_with_user().await;

        let invalid_err = Err((remove_cookie(CookieJar::new()), Error::LoginInvalidated));
        let resp = axum::response::IntoResponse::into_response(
            login(
                State(state.clone()),
                CookieJar::new(),
                invalid_err,
                Json(LoginParams {
                    username: "ukr".to_string(),
                    password: "wrong".to_string(),
                }),
            )
            .await,
        );
        assert_eq!(resp.status(), axum::http::StatusCode::FORBIDDEN);
        let set_cookies: Vec<_> = resp
            .headers()
            .get_all(axum::http::header::SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect();
        assert_eq!(set_cookies.len(), 1);
        assert!(set_cookies[0].starts_with(&format!("{COOKIE_NAME}=;")));
        assert!(set_cookies[0].contains("Max-Age=0"));

        let invalid_err = Err((remove_cookie(CookieJar::new()), Error::LoginInvalidated));
        let resp = axum::response::IntoResponse::into_response(
            login(
                State(state.clone()),
                CookieJar::new(),
                invalid_err,
                Json(LoginParams {
                    username: "ukr".to_string(),
                    password: "aaa".to_string(),
                }),
            )
            .await,
        );
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        let set_cookies: Vec<_> = resp
            .headers()
            .get_all(axum::http::header::SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect();
        assert_eq!(set_cookies.len(), 1);
        assert!(!set_cookies[0].starts_with(&format!("{COOKIE_NAME}=;")));
        assert!(!set_cookies[0].contains("Max-Age=0"));

        let mut existing_headers = axum::http::HeaderMap::new();
        existing_headers.insert(
            axum::http::header::COOKIE,
            format!("{COOKIE_NAME}=existing-token").parse().unwrap(),
        );
        let existing_jar = CookieJar::from_headers(&existing_headers);
        let db_err = Err((
            existing_jar.clone(),
            Error::InternalServerError("db down".to_string()),
        ));
        let resp = axum::response::IntoResponse::into_response(
            login(
                State(state),
                existing_jar,
                db_err,
                Json(LoginParams {
                    username: "ukr".to_string(),
                    password: "aaa".to_string(),
                }),
            )
            .await,
        );
        assert_eq!(resp.status(), axum::http::StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            resp.headers()
                .get_all(axum::http::header::SET_COOKIE)
                .iter()
                .count(),
            0
        );
    }
}
