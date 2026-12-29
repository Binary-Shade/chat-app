use crate::{
    AppState,
    auth::{Account, Error},
    conversations::ensure_direct,
    social::{Body, INVALID, MISSING, Reply},
    socket::Event,
};
use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Path, State},
    http::StatusCode,
    routing::{delete, post},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/connect/open", post(open).delete(close))
        .route("/v1/connect/bump", post(bump))
        .route("/v1/connect/requests", post(request))
        .route("/v1/connect/requests/{id}", delete(cancel))
        .route("/v1/connect/requests/{id}/accept", post(accept))
        .layer(DefaultBodyLimit::max(4096))
}

#[derive(Clone, Serialize, sqlx::FromRow)]
struct Peer {
    id: Uuid,
    name: String,
    avatar_key: Option<String>,
}
impl Peer {
    fn notify(
        &self,
        state: &AppState,
        recipient: Uuid,
        kind: &str,
        chat: Uuid,
        request: Option<Uuid>,
    ) {
        Event::publish(
            state,
            &[recipient],
            chat,
            self.id,
            kind,
            json!({"name":self.name,"avatar_key":self.avatar_key,"request_id":request}),
        );
    }
}

struct Screen {
    peer: Peer,
    address: IpAddr,
    until: Instant,
}

#[derive(Default)]
struct Window {
    users: HashSet<Uuid>,
    last: Option<Instant>,
    cancelled: bool,
}

#[derive(Default)]
struct Lobby {
    screens: HashMap<Uuid, Screen>,
    bumps: HashMap<IpAddr, Window>,
}

impl Lobby {
    fn peer(&self, user: Uuid, address: IpAddr) -> Option<&Peer> {
        let screen = self.screens.get(&user)?;
        (screen.address == address && screen.until > Instant::now()).then_some(&screen.peer)
    }

    fn announce(&self, state: &AppState, screen: &Screen, visible: bool) {
        for other in self.screens.values().filter(|s| {
            s.peer.id != screen.peer.id && s.address == screen.address && s.until > Instant::now()
        }) {
            Event::publish(
                state,
                &[other.peer.id],
                Uuid::nil(),
                screen.peer.id,
                "connect.nearby",
                json!({"name":screen.peer.name,"avatar_key":screen.peer.avatar_key,"visible":visible}),
            );
        }
    }

    fn remove(&mut self, state: &AppState, id: Uuid) {
        if let Some(screen) = self.screens.remove(&id) {
            self.announce(state, &screen, false);
            if let Some(window) = self.bumps.get_mut(&screen.address) {
                if window.users.contains(&id) {
                    window.cancelled = true;
                }
            }
        }
    }
}

#[derive(Default, Clone)]
pub struct Nearby(Arc<Mutex<Lobby>>);
impl Nearby {
    pub fn close(&self, state: &AppState, id: Uuid) {
        self.0.lock().unwrap().remove(state, id);
    }
}

fn network(peer: SocketAddr) -> IpAddr {
    // Phones on the development LAN reach the API before the router performs NAT.
    match peer.ip() {
        IpAddr::V4(ip) if cfg!(debug_assertions) && ip.octets()[..3] == [192, 168, 1] => {
            IpAddr::from([192, 168, 1, 0])
        }
        ip => ip,
    }
}

async fn open(
    State(state): State<AppState>,
    Account(user): Account,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
) -> Reply {
    let peer: Peer =
        sqlx::query_as("SELECT id,display_name AS name,avatar_key FROM users WHERE id=$1")
            .bind(user)
            .fetch_one(&state.database)
            .await?;
    let address = network(addr);
    let requests: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('request_id',r.id,'user_id',u.id,'name',u.display_name,
          'avatar_key',u.avatar_key,'incoming',r.receiver_id=$1,
          'expires_at',floor(extract(epoch FROM r.expires_at)*1000)::bigint)
         FROM connect_requests r
         JOIN users u ON u.id=CASE WHEN r.sender_id=$1 THEN r.receiver_id ELSE r.sender_id END
         WHERE $1 IN (r.sender_id,r.receiver_id) AND r.expires_at>now() ORDER BY r.expires_at",
    )
    .bind(user)
    .fetch_all(&state.database)
    .await?;
    let until = Instant::now() + Duration::from_secs(30);
    let peers = {
        let mut lobby = state.nearby.0.lock().unwrap();
        let new = lobby.peer(user, address).is_none();
        if new {
            lobby.remove(&state, user)
        }
        let screen = Screen {
            peer,
            address,
            until,
        };
        if new {
            lobby.announce(&state, &screen, true)
        }
        lobby.screens.insert(user, screen);
        lobby
            .screens
            .values()
            .filter(|s| s.address == address && s.peer.id != user && s.until > Instant::now())
            .map(|s| s.peer.clone())
            .collect::<Vec<_>>()
    };
    let expiry = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep_until(until.into()).await;
        let mut lobby = expiry.nearby.0.lock().unwrap();
        if lobby.screens.get(&user).is_some_and(|s| s.until == until) {
            lobby.remove(&expiry, user);
        }
    });
    Ok(Json(
        json!({"nearby":peers,"requests":requests,"lease_seconds":30}),
    ))
}

async fn close(State(state): State<AppState>, Account(user): Account) -> StatusCode {
    state.nearby.close(&state, user);
    StatusCode::NO_CONTENT
}

async fn bump(
    State(state): State<AppState>,
    Account(user): Account,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
) -> Result<StatusCode, Error> {
    let address = network(addr);
    let now = Instant::now();
    {
        let mut lobby = state.nearby.0.lock().unwrap();
        lobby.peer(user, address).ok_or(MISSING)?;
        let window = lobby.bumps.entry(address).or_default();
        if window
            .last
            .is_some_and(|last| now.duration_since(last) > Duration::from_secs(1))
        {
            *window = Window::default();
        }
        if !window.users.insert(user) {
            return Ok(StatusCode::ACCEPTED);
        }
        window.last = Some(now);
    }
    // Wait a full quiet second after the latest tap so a third phone can invalidate the pair.
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let mut lobby = state.nearby.0.lock().unwrap();
        if lobby.bumps.get(&address).and_then(|w| w.last) != Some(now) {
            return;
        }
        let Some(window) = lobby.bumps.remove(&address) else {
            return;
        };
        if window.cancelled || window.users.len() != 2 {
            return;
        }
        let mut pair = window
            .users
            .into_iter()
            .filter_map(|id| lobby.peer(id, address));
        if let (Some(a), Some(b)) = (pair.next(), pair.next()) {
            a.notify(&state, b.id, "connect.matched", Uuid::nil(), None);
            b.notify(&state, a.id, "connect.matched", Uuid::nil(), None);
        }
    });
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize)]
struct Target {
    user_id: Uuid,
}
async fn request(
    State(state): State<AppState>,
    Account(user): Account,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    body: Body<Target>,
) -> Reply {
    let target = body.map_err(|_| INVALID)?.0.user_id;
    if target == user {
        return Err(INVALID);
    }
    let address = network(addr);
    let sender = {
        let lobby = state.nearby.0.lock().unwrap();
        lobby.peer(target, address).ok_or(MISSING)?;
        lobby.peer(user, address).ok_or(MISSING)?.clone()
    };
    let mut tx = state.database.begin().await?;
    sqlx::query("DELETE FROM connect_requests WHERE expires_at<=now()")
        .execute(&mut *tx)
        .await?;
    let (id, expires_at): (Uuid, i64) = sqlx::query_as(
        "INSERT INTO connect_requests(sender_id,receiver_id) VALUES($1,$2)
         ON CONFLICT DO NOTHING RETURNING id,floor(extract(epoch FROM expires_at)*1000)::bigint",
    )
    .bind(user)
    .bind(target)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Error(
        StatusCode::CONFLICT,
        "pending",
        "A request is already pending.",
    ))?;
    tx.commit().await?;
    sender.notify(&state, target, "connect.requested", Uuid::nil(), Some(id));
    Ok(Json(json!({"request_id":id,"expires_at":expires_at})))
}

async fn cancel(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
) -> Result<StatusCode, Error> {
    let id = Uuid::parse_str(&id).map_err(|_| INVALID)?;
    let (sender,receiver):(Uuid,Uuid)=sqlx::query_as(
        "DELETE FROM connect_requests WHERE id=$1 AND $2 IN(sender_id,receiver_id) RETURNING sender_id,receiver_id"
    )
    .bind(id)
        .bind(user)
        .fetch_optional(&state.database).await?.ok_or(MISSING)?;
    Event::publish(
        &state,
        &[sender, receiver],
        Uuid::nil(),
        user,
        "connect.cancelled",
        json!({"request_id":id}),
    );
    Ok(StatusCode::NO_CONTENT)
}

async fn accept(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
) -> Reply {
    let id = Uuid::parse_str(&id).map_err(|_| INVALID)?;
    let mut tx = state.database.begin().await?;
    let peer:Uuid=sqlx::query_scalar(
        "DELETE FROM connect_requests WHERE id=$1 AND receiver_id=$2 AND expires_at>now() RETURNING sender_id"
    )
    .bind(id)
        .bind(user)
        .fetch_optional(&mut *tx).await?.ok_or(MISSING)?;
    let (chat, _) = ensure_direct(&mut tx, user, peer).await?;
    sqlx::query(
        "INSERT INTO contacts(owner_id,user_id,name)
         SELECT CASE WHEN id=$1 THEN $2 ELSE $1 END,id,display_name FROM users WHERE id IN($1,$2)
         ORDER BY id ON CONFLICT DO NOTHING",
    )
    .bind(user)
    .bind(peer)
    .execute(&mut *tx)
    .await?;
    let people: Vec<Peer> =
        sqlx::query_as("SELECT id,display_name AS name,avatar_key FROM users WHERE id IN ($1,$2)")
            .bind(user)
            .bind(peer)
            .fetch_all(&mut *tx)
            .await?;
    tx.commit().await?;
    for person in people {
        let other = if person.id == user { peer } else { user };
        person.notify(&state, other, "connect.accepted", chat, Some(id));
    }
    Event::updated(&state, &[user, peer], chat, user);
    Ok(Json(json!({"conversation_id":chat,"request_id":id})))
}
