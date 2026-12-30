use crate::{
    AppState,
    auth::{Account, Error},
    conversations::{ensure_direct, members},
    social::{Body, INVALID, MISSING, Reply},
    socket::Event,
};
use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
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

/// The community an admin's screen is letting people into.
#[derive(Clone)]
struct Circle {
    id: Uuid,
    name: String,
}

#[derive(Clone)]
struct Screen {
    circle: Option<Circle>,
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
    fn screen(&self, user: Uuid, address: IpAddr) -> Option<&Screen> {
        let screen = self.screens.get(&user)?;
        (screen.address == address && screen.until > Instant::now()).then_some(screen)
    }

    fn peer(&self, user: Uuid, address: IpAddr) -> Option<&Peer> {
        self.screen(user, address).map(|screen| &screen.peer)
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
    /// The two who tapped, once no tap has followed the one at `last` and no third joined in.
    fn settled(&self, address: IpAddr, last: Instant) -> Option<(Screen, Screen)> {
        let mut lobby = self.0.lock().unwrap();
        if lobby.bumps.get(&address).and_then(|w| w.last) != Some(last) {
            return None;
        }
        let window = lobby.bumps.remove(&address)?;
        if window.cancelled || window.users.len() != 2 {
            return None;
        }
        let mut pair = window
            .users
            .into_iter()
            .filter_map(|id| lobby.screen(id, address).cloned());
        Some((pair.next()?, pair.next()?))
    }

    pub fn close(&self, state: &AppState, id: Uuid) {
        self.0.lock().unwrap().remove(state, id);
    }
}

/// Who lets whom into what, when exactly one of two screens has a community open.
fn hosting<'a>(a: &'a Screen, b: &'a Screen) -> Option<(&'a Peer, &'a Circle, &'a Peer)> {
    match (&a.circle, &b.circle) {
        (Some(circle), None) => Some((&a.peer, circle, &b.peer)),
        (None, Some(circle)) => Some((&b.peer, circle, &a.peer)),
        _ => None,
    }
}

/// Invites `guest` into the community, and tells both. `None` if they are already in it, which the
/// host is told.
async fn offer(
    state: &AppState,
    host: &Peer,
    circle: &Circle,
    guest: &Peer,
) -> Result<Option<(Uuid, i64)>, Error> {
    let mut tx = state.database.begin().await?;
    let inside: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM conversation_members
           WHERE conversation_id=$1 AND user_id=$2 AND left_at IS NULL)",
    )
    .bind(circle.id)
    .bind(guest.id)
    .fetch_one(&mut *tx)
    .await?;
    if inside {
        guest.notify(state, host.id, "connect.member", circle.id, None);
        host.notify(state, guest.id, "connect.member", circle.id, None);
        return Ok(None);
    }
    sqlx::query(
        "DELETE FROM connect_requests
         WHERE expires_at<=now() OR (sender_id IN ($1,$2) AND receiver_id IN ($1,$2))",
    )
    .bind(host.id)
    .bind(guest.id)
    .execute(&mut *tx)
    .await?;
    let (id, expires_at): (Uuid, i64) = sqlx::query_as(
        "INSERT INTO connect_requests(sender_id,receiver_id,circle_id) VALUES($1,$2,$3)
         RETURNING id,floor(extract(epoch FROM expires_at)*1000)::bigint",
    )
    .bind(host.id)
    .bind(guest.id)
    .bind(circle.id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Event::publish(
        state,
        &[guest.id],
        circle.id,
        host.id,
        "connect.invited",
        json!({"name":host.name,"avatar_key":host.avatar_key,"request_id":id,"circle":circle.name}),
    );
    guest.notify(state, host.id, "connect.inviting", circle.id, Some(id));
    Ok(Some((id, expires_at)))
}

/// A failed lookup counts as blocked.
async fn blocked(state: &AppState, one: Uuid, other: Uuid) -> bool {
    let answer: Result<bool, _> = sqlx::query_scalar("SELECT blocked_between($1,$2)")
        .bind(one)
        .bind(other)
        .fetch_one(&state.database)
        .await;
    !matches!(answer, Ok(false))
}

fn network(headers: &HeaderMap, peer: SocketAddr) -> IpAddr {
    // Phones on the development LAN reach the API before the router performs NAT.
    match crate::auth::client(headers, peer) {
        IpAddr::V4(ip) if cfg!(debug_assertions) && ip.octets()[..3] == [192, 168, 1] => {
            IpAddr::from([192, 168, 1, 0])
        }
        // Each phone has its own IPv6 address; those on one network share its first half.
        IpAddr::V6(ip) if ip.to_ipv4_mapped().is_none() => {
            IpAddr::from(std::net::Ipv6Addr::from(u128::from(ip) >> 64 << 64))
        }
        ip => ip,
    }
}

#[derive(Deserialize)]
struct Opening {
    circle: Option<Uuid>,
}

async fn open(
    State(state): State<AppState>,
    Account(user): Account,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(opening): Query<Opening>,
) -> Reply {
    let circle = match opening.circle {
        Some(id) => Some(Circle {
            id,
            name: sqlx::query_scalar(
                "SELECT title FROM conversations WHERE id=$1 AND admin_id=$2 AND kind='group'
                   AND coalesce(ends_at>now(),true)",
            )
            .bind(id)
            .bind(user)
            .fetch_optional(&state.database)
            .await?
            .ok_or(MISSING)?,
        }),
        None => None,
    };
    let peer: Peer =
        sqlx::query_as("SELECT id,display_name AS name,avatar_key FROM users WHERE id=$1")
            .bind(user)
            .fetch_one(&state.database)
            .await?;
    let address = network(&headers, addr);
    let requests: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('request_id',r.id,'user_id',u.id,'name',u.display_name,
          'avatar_key',u.avatar_key,'incoming',r.receiver_id=$1,'circle_id',r.circle_id,
          'circle',(SELECT title FROM conversations WHERE id=r.circle_id),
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
            circle,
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
    let shut: Vec<Uuid> = sqlx::query_scalar(
        "SELECT blocked_id FROM blocks WHERE blocker_id=$1
         UNION SELECT blocker_id FROM blocks WHERE blocked_id=$1",
    )
    .bind(user)
    .fetch_all(&state.database)
    .await?;
    let peers: Vec<_> = peers
        .into_iter()
        .filter(|p| !shut.contains(&p.id))
        .collect();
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
    headers: HeaderMap,
) -> Result<StatusCode, Error> {
    let address = network(&headers, addr);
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
        let Some((a, b)) = state.nearby.settled(address, now) else {
            return;
        };
        if blocked(&state, a.peer.id, b.peer.id).await {
            return;
        }
        match hosting(&a, &b) {
            // A missed invitation is put right by tapping again.
            Some((host, circle, guest)) => {
                let _ = offer(&state, host, circle, guest).await;
            }
            None => {
                a.peer
                    .notify(&state, b.peer.id, "connect.matched", Uuid::nil(), None);
                b.peer
                    .notify(&state, a.peer.id, "connect.matched", Uuid::nil(), None);
            }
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
    headers: HeaderMap,
    body: Body<Target>,
) -> Reply {
    let target = body.map_err(|_| INVALID)?.0.user_id;
    if target == user {
        return Err(INVALID);
    }
    let address = network(&headers, addr);
    let (mine, theirs) = {
        let lobby = state.nearby.0.lock().unwrap();
        let theirs = lobby.screen(target, address).ok_or(MISSING)?.clone();
        (lobby.screen(user, address).ok_or(MISSING)?.clone(), theirs)
    };
    if blocked(&state, user, target).await {
        return Err(MISSING);
    }
    // With a community on one side, asking is inviting into it, whoever picked whom.
    if let Some((host, circle, guest)) = hosting(&mine, &theirs) {
        let (id, expires_at) = offer(&state, host, circle, guest).await?.ok_or(Error(
            StatusCode::CONFLICT,
            "member",
            "They are already in this community.",
        ))?;
        return Ok(Json(json!({"request_id":id,"expires_at":expires_at})));
    }
    let sender = mine.peer;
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
    let (peer, circle): (Uuid, Option<Uuid>) = sqlx::query_as(
        "DELETE FROM connect_requests WHERE id=$1 AND receiver_id=$2 AND expires_at>now()
         RETURNING sender_id,circle_id",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    if let Some(circle) = circle {
        // The invitation holds only while its sender still runs the community.
        let runs: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM conversations WHERE id=$1 AND admin_id=$2)",
        )
        .bind(circle)
        .bind(peer)
        .fetch_one(&mut *tx)
        .await?;
        if !runs {
            return Err(MISSING);
        }
        crate::circles::admit(&mut tx, circle, user, true).await?;
        let recipients = members(&mut tx, circle).await?;
        let guest: Peer =
            sqlx::query_as("SELECT id,display_name AS name,avatar_key FROM users WHERE id=$1")
                .bind(user)
                .fetch_one(&mut *tx)
                .await?;
        tx.commit().await?;
        guest.notify(&state, peer, "connect.joined", circle, Some(id));
        Event::updated(&state, &recipients, circle, user);
        return Ok(Json(json!({"conversation_id":circle,"request_id":id})));
    }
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
