use crate::AppState;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use axum::{
    Json, Router,
    extract::{ConnectInfo, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::net::{IpAddr, SocketAddr};
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/auth/signup", post(signup))
        .route("/v1/auth/login", post(login))
        .route("/v1/auth/logout", post(logout))
        .route("/v1/me", get(profile).patch(crate::social::edit))
        .route("/v1/ws-ticket", post(ticket))
        .layer(axum::extract::DefaultBodyLimit::max(4096))
}

pub struct Error(
    pub(crate) StatusCode,
    pub(crate) &'static str,
    pub(crate) &'static str,
);

pub struct Account(pub Uuid);

impl axum::extract::FromRequestParts<AppState> for Account {
    type Rejection = Error;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Error> {
        let user = sqlx::query_scalar(
            "SELECT user_id FROM sessions WHERE token_hash=$1 AND revoked_at IS NULL AND expires_at>now()",
        )
        .bind(bearer(&parts.headers)?)
        .fetch_optional(&state.database)
        .await?
        .ok_or(EXPIRED)?;
        Ok(Account(user))
    }
}

const INVALID: Error = Error(
    StatusCode::BAD_REQUEST,
    "invalid_input",
    "Check your name, email and password.",
);
const DENIED: Error = Error(
    StatusCode::UNAUTHORIZED,
    "invalid_credentials",
    "Wrong email or password.",
);
const EXPIRED: Error = Error(
    StatusCode::UNAUTHORIZED,
    "invalid_session",
    "Sign in again.",
);
const BUSY: Error = Error(
    StatusCode::TOO_MANY_REQUESTS,
    "rate_limited",
    "Too many attempts. Try again in a minute.",
);
const INTERNAL: Error = Error(
    StatusCode::SERVICE_UNAVAILABLE,
    "unavailable",
    "Service temporarily unavailable.",
);

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1,"message":self.2}))).into_response()
    }
}
impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        INTERNAL
    }
}

#[derive(Deserialize)]
struct Credentials {
    email: String,
    password: String,
    #[serde(default)]
    name: String,
}
#[derive(Serialize, sqlx::FromRow)]
pub struct User {
    id: Uuid,
    email: String,
    name: String,
    avatar_key: Option<String>,
    notifications_enabled: bool,
}
type Input = Result<Json<Credentials>, JsonRejection>;
type Reply = Result<Json<serde_json::Value>, Error>;

pub fn hash_password(password: &str) -> Result<String, Error> {
    Argon2::default()
        .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
        .map(|hash| hash.to_string())
        .map_err(|_| INTERNAL)
}
pub fn digest(value: &str) -> Vec<u8> {
    Sha256::digest(value.as_bytes()).to_vec()
}
fn token() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// The caller's address: behind our own proxy, the one the proxy saw.
pub fn client(headers: &HeaderMap, peer: SocketAddr) -> IpAddr {
    std::env::var_os("KUDDU_BEHIND_PROXY")
        .and_then(|_| headers.get("x-forwarded-for")?.to_str().ok())
        .and_then(|seen| seen.rsplit(',').next()?.trim().parse().ok())
        .unwrap_or_else(|| peer.ip())
}

/// Counts one try against `key`, and refuses past `limit` a minute.
pub(crate) async fn attempt(state: &AppState, key: &str, limit: i32) -> Result<(), Error> {
    sqlx::query("DELETE FROM auth_limits WHERE until_at <= now()")
        .execute(&state.database)
        .await?;
    let attempts: i32 = sqlx::query_scalar(
        "INSERT INTO auth_limits VALUES ($1,1,now()+interval '1 minute')
        ON CONFLICT(bucket) DO UPDATE SET attempts=auth_limits.attempts+1 RETURNING attempts",
    )
    .bind(digest(key))
    .fetch_one(&state.database)
    .await?;
    if attempts > limit {
        return Err(BUSY);
    }
    Ok(())
}

async fn credentials(
    state: &AppState,
    address: IpAddr,
    input: Input,
) -> Result<Credentials, Error> {
    let Json(mut data) = input.map_err(|_| INVALID)?;
    data.email = data.email.trim().to_lowercase();
    data.name = data.name.trim().to_owned();
    attempt(state, &format!("ip:{address}"), 40).await?;
    attempt(state, &format!("email:{}", data.email), 10).await?;
    Ok(data)
}

async fn signup(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    input: Input,
) -> Reply {
    let data = credentials(&state, client(&headers, peer), input).await?;
    let Some((local, domain)) = data.email.split_once('@') else {
        return Err(INVALID);
    };
    if data.name.is_empty()
        || data.name.chars().count() > 40
        || data.email.chars().count() > 80
        || data.email.chars().any(char::is_whitespace)
        || local.is_empty()
        || domain.contains('@')
        || !domain.contains('.')
        || domain.split('.').any(str::is_empty)
        || !(8..=64).contains(&data.password.chars().count())
    {
        return Err(INVALID);
    }
    let permit = state.workers.try_acquire_owned().map_err(|_| BUSY)?;
    let hash = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        hash_password(&data.password)
    })
    .await
    .map_err(|_| INTERNAL)??;
    let mut tx = state.database.begin().await?;
    let user = sqlx::query_as::<_,User>(
        "INSERT INTO users(email,display_name,password_hash) VALUES($1,$2,$3)
        ON CONFLICT(email) DO NOTHING RETURNING id,email,display_name AS name,avatar_key,notifications_enabled"
    )
        .bind(data.email).bind(data.name).bind(hash).fetch_optional(&mut *tx).await?
        .ok_or(Error(StatusCode::CONFLICT,"email_taken","Email already registered. Sign in instead."))?;
    session(tx, user).await
}

async fn login(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    input: Input,
) -> Reply {
    let data = credentials(&state, client(&headers, peer), input).await?;
    let stored: Option<(Uuid, String)> =
        sqlx::query_as("SELECT id, password_hash FROM users WHERE email=$1")
            .bind(&data.email)
            .fetch_optional(&state.database)
            .await?;
    let permit = state.workers.try_acquire_owned().map_err(|_| BUSY)?;
    let id = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let encoded = stored
            .as_ref()
            .map(|(_, hash)| hash.as_str())
            .unwrap_or(&state.dummy);
        let hash = PasswordHash::new(encoded).map_err(|_| INTERNAL)?;
        Argon2::default()
            .verify_password(data.password.as_bytes(), &hash)
            .map_err(|_| DENIED)?;
        stored.map(|(id, _)| id).ok_or(DENIED)
    })
    .await
    .map_err(|_| INTERNAL)??;
    let mut tx = state.database.begin().await?;
    let user = sqlx::query_as::<_, User>(
        "SELECT id,email,display_name AS name,avatar_key,notifications_enabled FROM users WHERE id=$1"
    ).bind(id).fetch_optional(&mut *tx).await?.ok_or(DENIED)?;
    session(tx, user).await
}

async fn session(mut tx: sqlx::Transaction<'_, sqlx::Postgres>, user: User) -> Reply {
    let secret = token();
    sqlx::query(
        "INSERT INTO sessions(token_hash,user_id,expires_at) VALUES ($1,$2,now()+interval '30 days')"
    )
        .bind(digest(&secret)).bind(user.id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({"user":user,"token":secret})))
}

pub fn bearer(headers: &HeaderMap) -> Result<Vec<u8>, Error> {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(digest)
        .ok_or(EXPIRED)
}

async fn profile(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<User>, Error> {
    let user = sqlx::query_as(
        "SELECT id,email,display_name AS name,avatar_key,notifications_enabled FROM users
        JOIN sessions ON users.id=sessions.user_id WHERE token_hash=$1 AND revoked_at IS NULL AND expires_at>now()"
    )
        .bind(bearer(&headers)?).fetch_optional(&state.database).await?.ok_or(EXPIRED)?;
    Ok(Json(user))
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode, Error> {
    let user:Option<Uuid> = sqlx::query_scalar("UPDATE sessions SET revoked_at=now() WHERE token_hash=$1 AND revoked_at IS NULL RETURNING user_id")
        .bind(bearer(&headers)?)
        .fetch_optional(&state.database)
        .await?;
    if let Some(user) = user {
        state.nearby.close(&state, user);
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn ticket(State(state): State<AppState>, headers: HeaderMap) -> Reply {
    let hash = bearer(&headers)?;
    let secret = token();
    sqlx::query("DELETE FROM ws_tickets WHERE expires_at<=now()")
        .execute(&state.database)
        .await?;
    let expires_at: i64 = sqlx::query_scalar(
        "INSERT INTO ws_tickets(ticket_hash,user_id,session_hash,expires_at)
        SELECT $1,user_id,token_hash,least(expires_at,now()+interval '30 seconds') FROM sessions
        WHERE token_hash=$2 AND revoked_at IS NULL AND expires_at>now()
        RETURNING (extract(epoch from expires_at)*1000)::bigint",
    )
    .bind(digest(&secret))
    .bind(hash)
    .fetch_optional(&state.database)
    .await?
    .ok_or(EXPIRED)?;
    Ok(Json(json!({"ticket":secret,"expires_at":expires_at})))
}
