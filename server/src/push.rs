//! Alerts a phone about new messages through Firebase Cloud Messaging.
//!
//! `FIREBASE_KEY` names a service account key file. Without it nothing is sent.

use crate::{AppState, auth::Error};
use axum::{
    Json, Router,
    extract::{State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    routing::put,
};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Mutex;
use uuid::Uuid;

const PREVIEW: usize = 140;

#[derive(Deserialize)]
struct ServiceAccount {
    project_id: String,
    client_email: String,
    private_key: String,
}

#[derive(Clone, Default)]
pub struct Push(Option<Arc<Sender>>);

struct Sender {
    account: ServiceAccount,
    key: EncodingKey,
    client: reqwest::Client,
    /// The access token in use, and when to stop using it.
    access: Mutex<Option<(String, Instant)>>,
}

impl Push {
    pub fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let Ok(path) = std::env::var("FIREBASE_KEY") else {
            println!("Push is off: FIREBASE_KEY is not set");
            return Ok(Self::default());
        };
        let account: ServiceAccount = serde_json::from_slice(&std::fs::read(path)?)?;
        let key = EncodingKey::from_rsa_pem(account.private_key.as_bytes())?;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()?;
        println!("Push is on for Firebase project {}", account.project_id);
        Ok(Self(Some(Arc::new(Sender {
            account,
            key,
            client,
            access: Mutex::new(None),
        }))))
    }
}

#[derive(Serialize)]
struct Claims<'a> {
    iss: &'a str,
    scope: &'a str,
    aud: &'a str,
    iat: u64,
    exp: u64,
}

impl Sender {
    async fn access(&self) -> Result<String, String> {
        let mut held = self.access.lock().await;
        if let Some((token, until)) = held.as_ref()
            && Instant::now() < *until
        {
            return Ok(token.clone());
        }
        // Fixed here, not read from the key file, so the signed claim can go nowhere else.
        let endpoint = "https://oauth2.googleapis.com/token";
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "clock before 1970")?
            .as_secs();
        let claims = Claims {
            iss: &self.account.client_email,
            scope: "https://www.googleapis.com/auth/firebase.messaging",
            aud: endpoint,
            iat: now,
            exp: now + 3600,
        };
        let assertion = jsonwebtoken::encode(&Header::new(Algorithm::RS256), &claims, &self.key)
            .map_err(|error| error.to_string())?;
        let reply: Value = self
            .client
            .post(endpoint)
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                ("assertion", &assertion),
            ])
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|error| error.to_string())?
            .json()
            .await
            .map_err(|error| error.to_string())?;
        let token = reply["access_token"]
            .as_str()
            .ok_or("no access token")?
            .to_owned();
        *held = Some((token.clone(), Instant::now() + Duration::from_secs(3000)));
        Ok(token)
    }

    /// Sends one message. `Ok(false)` means the phone's token is dead.
    async fn send(&self, message: Value) -> Result<bool, String> {
        let url = format!(
            "https://fcm.googleapis.com/v1/projects/{}/messages:send",
            self.account.project_id
        );
        let reply = self
            .client
            .post(url)
            .bearer_auth(self.access().await?)
            .json(&json!({ "message": message }))
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = reply.status();
        if status.is_success() {
            return Ok(true);
        }
        let body = reply.text().await.unwrap_or_default();
        if status == StatusCode::NOT_FOUND || body.contains("UNREGISTERED") {
            return Ok(false);
        }
        Err(format!(
            "Firebase answered {status}: {}",
            body.chars().take(300).collect::<String>()
        ))
    }
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/v1/me/push", put(register).delete(forget))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    token: String,
}

/// Keeps this phone's token for as long as the session that sent it lasts.
async fn register(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<Registration>, JsonRejection>,
) -> Result<StatusCode, Error> {
    let session = crate::auth::bearer(&headers)?;
    let token = body.ok().map(|Json(body)| body.token);
    let Some(token) = token.filter(|t| !t.is_empty() && t.len() <= 4096) else {
        return Err(Error(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "Check the request fields.",
        ));
    };
    let mut tx = state.database.begin().await?;
    sqlx::query("DELETE FROM push_tokens WHERE session_hash=$1 AND token<>$2")
        .bind(&session)
        .bind(&token)
        .execute(&mut *tx)
        .await?;
    let kept = sqlx::query(
        "INSERT INTO push_tokens(token,session_hash)
         SELECT $1,token_hash FROM sessions
         WHERE token_hash=$2 AND revoked_at IS NULL AND expires_at>now()
         ON CONFLICT(token) DO UPDATE SET session_hash=excluded.session_hash, updated_at=now()",
    )
    .bind(&token)
    .bind(&session)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if kept == 0 {
        return Err(Error(
            StatusCode::UNAUTHORIZED,
            "session_expired",
            "Sign in again.",
        ));
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn forget(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode, Error> {
    sqlx::query("DELETE FROM push_tokens WHERE session_hash=$1")
        .bind(crate::auth::bearer(&headers)?)
        .execute(&state.database)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Whether a message asks its reader to allow something (bridge/channel.py).
fn asks_permission(text: &str) -> bool {
    let Some(line) = text.lines().last() else {
        return false;
    };
    let words: Vec<_> = line.split(' ').collect();
    matches!(words.as_slice(), ["Reply", "yes", a, "or", "no", b] if a == b && a.len() == 5)
}

/// What the lock screen shows. A permission request can hold a command with secrets in it, so
/// only its existence is told.
fn preview(text: &str, photo: bool) -> String {
    if asks_permission(text) {
        return "Needs your OK 👀".to_owned();
    }
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() && photo {
        "📷 Photo".to_owned()
    } else if line.chars().count() > PREVIEW {
        line.chars().take(PREVIEW).collect::<String>() + "…"
    } else {
        line
    }
}

#[derive(sqlx::FromRow)]
struct Phone {
    token: String,
    /// The sender as this reader saved them, or by their own name.
    sender: String,
    community: Option<String>,
}

/// Tells the other members' phones, without holding up the request that sent the message.
pub fn notify(state: &AppState, conversation: Uuid, sender: Uuid, text: &str, photo: bool) {
    let Some(push) = state.push.0.clone() else {
        return;
    };
    let database = state.database.clone();
    let body = preview(text, photo);
    tokio::spawn(async move {
        let phones = sqlx::query_as::<_, Phone>(
            "SELECT p.token, coalesce(saved.name,author.display_name) AS sender, c.title AS community
             FROM conversation_members m
             JOIN conversations c ON c.id=m.conversation_id
             JOIN users reader ON reader.id=m.user_id AND reader.notifications_enabled
             JOIN users author ON author.id=$2
             LEFT JOIN contacts saved ON saved.owner_id=m.user_id AND saved.user_id=$2
             JOIN sessions s ON s.user_id=m.user_id AND s.revoked_at IS NULL AND s.expires_at>now()
             JOIN push_tokens p ON p.session_hash=s.token_hash
             WHERE m.conversation_id=$1 AND m.user_id<>$2 AND m.left_at IS NULL
               AND NOT EXISTS(SELECT 1 FROM blocks WHERE blocker_id=m.user_id AND blocked_id=$2)",
        )
        .bind(conversation)
        .bind(sender)
        .fetch_all(&database)
        .await;
        let phones = match phones {
            Ok(phones) => phones,
            Err(error) => return eprintln!("push: cannot read phones: {error}"),
        };
        for phone in phones {
            let title = match &phone.community {
                Some(community) => format!("{} · {community}", phone.sender),
                None => phone.sender,
            };
            let message = json!({
                "token": phone.token,
                "notification": {"title": title, "body": body},
                "data": {"navigate": format!("/chat/{conversation}")},
                // One alert for each chat: a newer message replaces the older one.
                "android": {"priority": "high", "notification": {"channel_id": "messages", "tag": conversation}},
            });
            match push.send(message).await {
                Ok(true) => {}
                Ok(false) => {
                    let gone = sqlx::query("DELETE FROM push_tokens WHERE token=$1")
                        .bind(&phone.token)
                        .execute(&database)
                        .await;
                    if let Err(error) = gone {
                        eprintln!("push: cannot drop a dead token: {error}");
                    }
                }
                Err(error) => eprintln!("push: {error}"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::preview;

    #[test]
    fn a_permission_request_shows_no_command() {
        let asked = "Can I?\n\ncurl -H 'Authorization: secret'\n\nReply yes abcde or no abcde";
        assert_eq!(preview(asked, false), "Needs your OK 👀");
    }

    #[test]
    fn a_long_message_is_cut_and_a_photo_is_named() {
        assert_eq!(preview("a\n\nb", false), "a b");
        assert_eq!(preview("", true), "📷 Photo");
        assert_eq!(preview(&"x".repeat(200), false).chars().count(), 141);
    }
}
