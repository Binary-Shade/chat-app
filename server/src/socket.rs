use crate::{AppState, auth::digest};
use axum::{
    Router,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::time::{Duration, interval, timeout};
use uuid::Uuid;

#[derive(Clone, Default)]
pub struct Presence(Arc<Mutex<HashMap<Uuid, usize>>>);

impl Presence {
    pub fn online(&self, id: Uuid) -> bool {
        self.0.lock().unwrap().contains_key(&id)
    }

    fn change(&self, id: Uuid, joined: bool) -> bool {
        let mut users = self.0.lock().unwrap();
        let count = users.entry(id).or_default();
        if joined {
            *count += 1;
            return *count == 1;
        }
        *count -= 1;
        if *count == 0 {
            users.remove(&id);
            return true;
        }
        false
    }
}

#[derive(Clone)]
pub struct Event {
    recipients: Arc<[Uuid]>,
    frame: Message,
}

impl Event {
    pub fn updated(state: &AppState, recipients: &[Uuid], conversation: Uuid, actor: Uuid) {
        Self::publish(
            state,
            recipients,
            conversation,
            actor,
            "conversation.updated",
            json!({}),
        );
    }

    pub fn publish(
        state: &AppState,
        recipients: &[Uuid],
        conversation: Uuid,
        actor: Uuid,
        kind: &str,
        mut payload: Value,
    ) {
        payload["kind"] = json!(kind);
        payload["conversation_id"] = if conversation.is_nil() {
            json!("")
        } else {
            json!(conversation)
        };
        payload["user_id"] = json!(actor);
        payload["online"] = json!(state.presence.online(actor));
        // No connected clients is normal. History remains available on reconnect.
        let _ = state.events.send(Self {
            recipients: Arc::from(recipients),
            frame: Message::Text(payload.to_string().into()),
        });
    }
}

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/v1/ws",
        get(
            |State(state): State<AppState>, upgrade: WebSocketUpgrade| async move {
                upgrade
                    .max_message_size(65536)
                    .max_frame_size(65536)
                    .on_upgrade(move |socket| run(state, socket))
            },
        ),
    )
}
#[derive(Deserialize)]
struct Hello {
    ticket: String,
}

async fn authenticate(state: &AppState, socket: &mut WebSocket) -> Option<(Uuid, Vec<u8>)> {
    let Message::Text(body) = socket.recv().await?.ok()? else {
        return None;
    };
    let hello: Hello = serde_json::from_str(&body).ok()?;
    sqlx::query_as("UPDATE ws_tickets t SET consumed_at=now() FROM sessions s
        WHERE t.ticket_hash=$1 AND t.consumed_at IS NULL AND t.expires_at>now()
        AND s.token_hash=t.session_hash AND s.user_id=t.user_id AND s.revoked_at IS NULL AND s.expires_at>now()
        RETURNING t.user_id,t.session_hash")
        .bind(digest(&hello.ticket))
        .fetch_optional(&state.database).await.ok()?
}
async fn run(state: AppState, mut socket: WebSocket) {
    let Ok(Some((user, session))) =
        timeout(Duration::from_secs(10), authenticate(&state, &mut socket)).await
    else {
        let _ = socket.send(Message::Close(None)).await;
        return;
    };
    let first = state.presence.change(user, true);
    if first {
        announce(&state, user).await;
    }
    serve(&state, user, &session, &mut socket).await;
    if state.presence.change(user, false) {
        state.nearby.close(&state, user);
        announce(&state, user).await;
    }
}

async fn announce(state: &AppState, user: Uuid) {
    let peers = sqlx::query_scalar::<_, Uuid>(
        "SELECT DISTINCT other.user_id FROM conversation_members mine
        JOIN conversation_members other USING(conversation_id)
        WHERE mine.user_id=$1 AND other.user_id<>$1
          AND mine.left_at IS NULL AND other.left_at IS NULL
          AND NOT blocked_between($1,other.user_id)",
    )
    .bind(user)
    .fetch_all(&state.database)
    .await;
    if let Ok(peers) = peers {
        Event::publish(state, &peers, Uuid::nil(), user, "presence", json!({}));
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Command {
    Typing {
        conversation_id: Uuid,
        typing: bool,
    },
    #[cfg(debug_assertions)]
    Probe,
}

async fn typing(state: &AppState, user: Uuid, id: Uuid, active: bool) -> bool {
    let recipients = sqlx::query_scalar::<_, Uuid>(
        "SELECT other.user_id FROM conversation_members mine
         JOIN conversation_members other USING(conversation_id)
         WHERE mine.user_id=$1 AND mine.conversation_id=$2 AND other.user_id<>$1
           AND mine.left_at IS NULL AND other.left_at IS NULL",
    )
    .bind(user)
    .bind(id)
    .fetch_all(&state.database)
    .await;
    let Ok(mut peers) = recipients else {
        return false;
    };
    if peers.is_empty() {
        return false;
    }
    // Typing past a block reaches no one, without closing the writer's socket.
    let open = sqlx::query_scalar::<_, Uuid>(
        "SELECT other FROM unnest($2::uuid[]) AS other WHERE NOT blocked_between($1,other)",
    )
    .bind(user)
    .bind(&peers)
    .fetch_all(&state.database)
    .await;
    let Ok(open) = open else { return false };
    peers = open;
    Event::publish(
        state,
        &peers,
        id,
        user,
        "typing",
        json!({"typing":active,"ttl_ms":5000}),
    );
    true
}

async fn serve(state: &AppState, user: Uuid, session: &[u8], socket: &mut WebSocket) {
    let mut events = state.events.subscribe();
    let event = Message::Text(
        json!({"kind":"presence","conversation_id":"","user_id":user,"online":true})
            .to_string()
            .into(),
    );
    if socket.send(event.clone()).await.is_err() {
        return;
    }
    let mut check = interval(Duration::from_secs(5));
    loop {
        let mut command = None;
        let outgoing = tokio::select! {
            _ = check.tick() => None,
            event = events.recv() => {
                // A lagged reader must reconnect and catch up from the database.
                let Ok(event) = event else { break };
                if !event.recipients.contains(&user) {
                    continue;
                }
                Some(event.frame)
            }
            frame = socket.recv() => match frame {
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(Message::Text(text))) => {
                    let Ok(parsed)=serde_json::from_str::<Command>(&text) else {break};
                    command=Some(parsed);
                    None
                }
                _ => break,
            }
        };
        let live = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM sessions
             WHERE token_hash=$1 AND revoked_at IS NULL AND expires_at>now())",
        )
        .bind(session)
        .fetch_one(&state.database)
        .await;
        if !matches!(live, Ok(true)) {
            break;
        }
        let outgoing = match command {
            Some(Command::Typing {
                conversation_id,
                typing: active,
            }) => {
                if !typing(state, user, conversation_id, active).await {
                    break;
                }
                None
            }
            #[cfg(debug_assertions)]
            Some(Command::Probe) => Some(event.clone()),
            None => outgoing,
        };
        if let Some(frame) = outgoing {
            match timeout(Duration::from_secs(5), socket.send(frame)).await {
                Ok(Ok(())) => {}
                _ => return,
            }
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}
