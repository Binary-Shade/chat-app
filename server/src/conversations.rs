use crate::{
    AppState,
    auth::{Account, Error},
    socket::Event,
};
use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::StatusCode,
    routing::{delete, get, patch, post, put},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/conversations", get(list))
        .route("/v1/conversations/group", post(group))
        .route(
            "/v1/conversations/{id}/members",
            get(roster).post(crate::community::add),
        )
        .route(
            "/v1/conversations/{id}/members/{user_id}",
            delete(crate::community::remove),
        )
        .route(
            "/v1/conversations/{id}/admin",
            put(crate::community::hand_over),
        )
        .route("/v1/conversations/direct", post(direct))
        .route("/v1/conversations/{id}/messages", get(history).post(send))
        .route(
            "/v1/conversations/{id}",
            delete(remove_chat).patch(crate::community::edit),
        )
        .route("/v1/conversations/{id}/clear", post(clear))
        .route(
            "/v1/conversations/{id}/messages/{message_id}",
            patch(edit).delete(remove),
        )
        .route(
            "/v1/conversations/{id}/messages/{message_id}/reaction",
            put(react).delete(unreact),
        )
        .route("/v1/conversations/{id}/delivered", post(delivered))
        .route("/v1/conversations/{id}/read", post(read))
        .layer(DefaultBodyLimit::max(64 * 1024))
}

const MISSING: Error = Error(
    StatusCode::NOT_FOUND,
    "conversation_missing",
    "Conversation unavailable.",
);
const INVALID: Error = Error(
    StatusCode::BAD_REQUEST,
    "invalid_input",
    "Check the request fields.",
);
type Body<T> = Result<Json<T>, JsonRejection>;
type Reply = Result<Json<Value>, Error>;

#[derive(Deserialize)]
struct Direct {
    email: String,
}

#[derive(Deserialize)]
struct SendMessage {
    client_id: String,
    text: String,
    #[serde(default)]
    media_id: Option<Uuid>,
    /// The message this one answers, from the same chat.
    #[serde(default)]
    reply_to: Option<Uuid>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Message {
    id: Uuid,
    conversation_id: Uuid,
    sender_id: Uuid,
    sender_name: String,
    client_id: String,
    sequence: i64,
    text: String,
    sent_at: i64,
    status: String,
    reactions: Value,
    media: Option<Value>,
    reply_to: Option<Value>,
    edited: bool,
    deleted: bool,
    /// Set for a line about the community, with whom it is about.
    notice: Option<String>,
    about_id: Option<Uuid>,
    about_name: Option<String>,
}

async fn summaries(
    db: &mut PgConnection,
    user: Uuid,
    id: Option<Uuid>,
) -> Result<Vec<Value>, Error> {
    Ok(sqlx::query_scalar(
        "SELECT jsonb_build_object(
            'id', c.id, 'kind', c.kind, 'title', coalesce(c.title, saved.name, peer.display_name),
            'avatar_key', coalesce('m-'||c.photo_id::text, peer.avatar_key), 'peer_id', peer.id,
            'peer_email', CASE WHEN peer.deleted_at IS NULL THEN peer.email END,
            'gone', peer.deleted_at IS NOT NULL,
            'blocked', EXISTS(SELECT 1 FROM blocks WHERE blocker_id=$1 AND blocked_id=peer.id),
            'barred', blocked_between($1, peer.id),
            'about', c.about, 'admin_id', c.admin_id,
            'ends_at', floor(extract(epoch FROM c.ends_at)*1000)::bigint,
            'ended', coalesce(c.ends_at<=now(),false), 'creator_id', c.created_by,
            'creator_name', coalesce(founder_saved.name, founder.display_name),
            'created_at', floor(extract(epoch FROM c.created_at)*1000)::bigint,
            'last_sequence', c.last_sequence, 'last_message', CASE WHEN latest.id IS NOT NULL THEN
                to_jsonb(latest) || jsonb_build_object('sender_name', coalesce(author.name, latest.sender_name),
                    'about_name', coalesce(subject.name, latest.about_name)) END,
            'delivered', mine.delivered, 'last_read', mine.last_read, 'cleared', mine.cleared,
            'member_count', (SELECT count(*) FROM conversation_members WHERE conversation_id=c.id AND left_at IS NULL),
            'unread_count', (SELECT count(*) FROM messages
                WHERE conversation_id=c.id AND sequence>mine.last_read AND sender_id<>$1
                  AND deleted_at IS NULL AND notice IS NULL)
         )
         FROM conversation_members mine
         JOIN conversations c ON c.id=mine.conversation_id
         LEFT JOIN users peer ON peer.id=CASE WHEN c.direct_low=$1 THEN c.direct_high ELSE c.direct_low END
         LEFT JOIN message_details latest ON latest.conversation_id=c.id AND latest.sequence=c.last_sequence
              AND latest.sequence>mine.cleared
         LEFT JOIN messages newest ON newest.conversation_id=c.id AND newest.sequence=c.last_sequence
         LEFT JOIN contacts saved ON saved.owner_id=$1 AND saved.user_id=peer.id
         LEFT JOIN contacts author ON author.owner_id=$1 AND author.user_id=latest.sender_id
         LEFT JOIN contacts subject ON subject.owner_id=$1 AND subject.user_id=latest.about_id
         LEFT JOIN users founder ON founder.id=c.created_by
         LEFT JOIN contacts founder_saved ON founder_saved.owner_id=$1 AND founder_saved.user_id=c.created_by
         WHERE mine.user_id=$1 AND mine.left_at IS NULL AND ($2::uuid IS NULL OR c.id=$2)
           AND (mine.hidden_at IS NULL OR c.last_sequence>mine.hidden_at)
         ORDER BY coalesce(floor(extract(epoch FROM newest.sent_at)*1000)::bigint, floor(extract(epoch FROM c.created_at)*1000)::bigint) DESC, c.id"
    )
    .bind(user)
    .bind(id)
    .fetch_all(db)
    .await?)
}

/// Whether either has blocked the other. Only my own block is told to the client.
fn unbar(summary: &mut Value) -> bool {
    summary
        .as_object_mut()
        .and_then(|fields| fields.remove("barred"))
        == Some(Value::Bool(true))
}

/// Refuses to write where a community has ended, or in a direct chat whose other side is deleted
/// or blocked.
async fn open_to(db: &mut PgConnection, id: Uuid, user: Uuid) -> Result<(), Error> {
    let ended: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM conversations WHERE id=$1 AND ends_at<=now())",
    )
    .bind(id)
    .fetch_one(&mut *db)
    .await?;
    if ended {
        return Err(crate::circles::ENDED);
    }
    let shut: Option<bool> = sqlx::query_scalar(
        "SELECT peer.deleted_at IS NOT NULL FROM conversations c
         JOIN users peer ON peer.id=CASE WHEN c.direct_low=$2 THEN c.direct_high ELSE c.direct_low END
         WHERE c.id=$1 AND c.kind='direct'
           AND (peer.deleted_at IS NOT NULL OR blocked_between($2,peer.id))",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(db)
    .await?;
    match shut {
        None => Ok(()),
        Some(true) => Err(Error(
            StatusCode::FORBIDDEN,
            "account_deleted",
            "This account was deleted.",
        )),
        Some(false) => Err(Error(
            StatusCode::FORBIDDEN,
            "blocked",
            "You can't send messages in this chat.",
        )),
    }
}

async fn list(State(state): State<AppState>, Account(user): Account) -> Reply {
    let mut db = state.database.acquire().await?;
    let mut conversations = summaries(&mut db, user, None).await?;
    for item in &mut conversations {
        let peer = item["peer_id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok());
        let barred = unbar(item);
        item["online"] = json!(!barred && peer.is_some_and(|id| state.presence.online(id)));
    }
    Ok(Json(json!({"conversations": conversations})))
}

async fn direct(
    State(state): State<AppState>,
    Account(user): Account,
    body: Body<Direct>,
) -> Reply {
    let email = body.map_err(|_| INVALID)?.0.email.trim().to_lowercase();
    if email.is_empty() || email.chars().count() > 80 || email.contains('\0') {
        return Err(INVALID);
    }
    let mut tx = state.database.begin().await?;
    let peer: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email=$1")
        .bind(email)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error(
            StatusCode::NOT_FOUND,
            "unknown_email",
            "No account uses that email.",
        ))?;
    if peer == user {
        return Err(Error(
            StatusCode::BAD_REQUEST,
            "same_account",
            "Choose another account.",
        ));
    }
    let (id, created) = ensure_direct(&mut tx, user, peer).await?;
    // Opening a deleted chat brings it back; what was cleared stays cleared.
    sqlx::query(
        "UPDATE conversation_members SET hidden_at=NULL WHERE conversation_id=$1 AND user_id=$2",
    )
    .bind(id)
    .bind(user)
    .execute(&mut *tx)
    .await?;
    let mut summary = summaries(&mut tx, user, Some(id))
        .await?
        .pop()
        .ok_or(MISSING)?;
    unbar(&mut summary);
    tx.commit().await?;
    if created {
        Event::updated(&state, &[user, peer], id, user);
    }
    Ok(Json(summary))
}

#[derive(Deserialize)]
struct Page {
    before: Option<i64>,
    after: Option<i64>,
    limit: Option<i64>,
}

async fn history(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
    query: Result<Query<Page>, QueryRejection>,
) -> Reply {
    let id = Uuid::parse_str(&id).map_err(|_| INVALID)?;
    let Query(page) = query.map_err(|_| INVALID)?;
    let limit = page.limit.unwrap_or(30);
    if !(1..=100).contains(&limit)
        || page.before.is_some() && page.after.is_some()
        || page.before.is_some_and(|seq| seq <= 0)
        || page.after.is_some_and(|seq| seq < 0)
    {
        return Err(Error(
            StatusCode::BAD_REQUEST,
            "invalid_page",
            "Use before or after and a limit from 1 to 100.",
        ));
    }
    let mut tx = state.database.begin().await?;
    let cleared: i64 = sqlx::query_scalar(
        "SELECT cleared FROM conversation_members
         WHERE conversation_id=$1 AND user_id=$2 AND left_at IS NULL FOR SHARE",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    let forward = page.after.is_some();
    let sql = if forward {
        "SELECT * FROM messages_with_reactions WHERE conversation_id=$1 AND sequence>$2 AND sequence>$4 ORDER BY sequence LIMIT $3"
    } else {
        "SELECT * FROM messages_with_reactions WHERE conversation_id=$1 AND sequence<$2 AND sequence>$4 ORDER BY sequence DESC LIMIT $3"
    };
    let mut messages = sqlx::query_as::<_, Message>(sql)
        .bind(id)
        .bind(page.after.or(page.before).unwrap_or(i64::MAX))
        .bind(limit + 1)
        .bind(cleared)
        .fetch_all(&mut *tx)
        .await?;
    let names: std::collections::HashMap<Uuid, String> =
        sqlx::query_as("SELECT user_id,name FROM contacts WHERE owner_id=$1")
            .bind(user)
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .collect();
    tx.commit().await?;
    for message in &mut messages {
        if let Some(name) = names.get(&message.sender_id) {
            message.sender_name.clone_from(name);
        }
        if let Some(name) = message.about_id.and_then(|id| names.get(&id)) {
            message.about_name = Some(name.clone());
        }
        let quoted = message.reply_to.as_mut().filter(|q| q.is_object());
        if let Some(quoted) = quoted
            && let Some(name) = quoted["sender_id"]
                .as_str()
                .and_then(|id| Uuid::parse_str(id).ok())
                .and_then(|id| names.get(&id))
        {
            quoted["sender_name"] = json!(name);
        }
    }
    let more = messages.len() > limit as usize;
    messages.truncate(limit as usize);
    let next = messages.last().filter(|_| more).map(|m| m.sequence);
    if !forward {
        messages.reverse();
    }
    Ok(Json(json!({"messages": messages, "next_cursor": next})))
}

// Serialize sequence allocation and position changes for one conversation.
async fn lock_conversation(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    user: Uuid,
) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT c.last_sequence FROM conversations c
         JOIN conversation_members m ON m.conversation_id=c.id
         WHERE c.id=$1 AND m.user_id=$2 AND m.left_at IS NULL FOR UPDATE OF c",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(MISSING)
}

pub(crate) async fn members(db: &mut PgConnection, id: Uuid) -> Result<Vec<Uuid>, Error> {
    Ok(sqlx::query_scalar(
        "SELECT user_id FROM conversation_members WHERE conversation_id=$1 AND left_at IS NULL",
    )
    .bind(id)
    .fetch_all(db)
    .await?)
}

async fn send(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
    body: Body<SendMessage>,
) -> Result<Json<Message>, Error> {
    let id = Uuid::parse_str(&id).map_err(|_| INVALID)?;
    let Json(input) = body.map_err(|_| INVALID)?;
    if (input.text.trim().is_empty() && input.media_id.is_none())
        || input.text.chars().count() > 4000
        || input.text.contains('\0')
        || input.client_id.trim().is_empty()
        || input.client_id.chars().count() > 128
        || input.client_id.contains('\0')
    {
        return Err(Error(
            StatusCode::BAD_REQUEST,
            "invalid_message",
            "Provide a client ID and either text or one photo.",
        ));
    }
    let mut tx = state.database.begin().await?;
    if let Some(media_id) = input.media_id {
        let owned: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM media WHERE id=$1 AND owner_id=$2)")
                .bind(media_id)
                .bind(user)
                .fetch_one(&mut *tx)
                .await?;
        if !owned {
            return Err(Error(
                StatusCode::BAD_REQUEST,
                "invalid_media",
                "Upload this photo before sending it.",
            ));
        }
    }
    let sequence = lock_conversation(&mut tx, id, user).await? + 1;
    open_to(&mut tx, id, user).await?;
    if let Some(reply_to) = input.reply_to {
        let here: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE id=$1 AND conversation_id=$2 AND notice IS NULL)",
        )
        .bind(reply_to)
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        if !here {
            return Err(Error(
                StatusCode::BAD_REQUEST,
                "invalid_reply",
                "Reply to a message in this chat.",
            ));
        }
    }
    let inserted = sqlx::query(
        "INSERT INTO messages(conversation_id,sender_id,client_id,body,sequence,media_id,reply_to)
         VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT (sender_id,client_id) DO NOTHING",
    )
    .bind(id)
    .bind(user)
    .bind(&input.client_id)
    .bind(&input.text)
    .bind(sequence)
    .bind(input.media_id)
    .bind(input.reply_to)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;

    let message = sqlx::query_as::<_, Message>(
        "SELECT * FROM messages_with_reactions
         WHERE sender_id=$1 AND client_id=$2 AND conversation_id=$3 AND text=$4
           AND (media->>'id')::uuid IS NOT DISTINCT FROM $5
           AND (reply_to->>'id')::uuid IS NOT DISTINCT FROM $6",
    )
    .bind(user)
    .bind(&input.client_id)
    .bind(id)
    .bind(&input.text)
    .bind(input.media_id)
    .bind(input.reply_to)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Error(
        StatusCode::CONFLICT,
        "client_id_conflict",
        "Use a new client ID for a different message.",
    ))?;
    if !inserted {
        tx.commit().await?;
        return Ok(Json(message));
    }
    sqlx::query("UPDATE conversations SET last_sequence=$2 WHERE id=$1")
        .bind(id)
        .bind(sequence)
        .execute(&mut *tx)
        .await?;
    let recipients = members(&mut tx, id).await?;
    tx.commit().await?;
    crate::push::notify(&state, id, user, &message.text, message.media.is_some());
    Event::publish(
        &state,
        &recipients,
        id,
        user,
        "message.created",
        json!({"message":message}),
    );
    Event::updated(&state, &recipients, id, user);
    Ok(Json(message))
}

#[derive(Deserialize)]
struct Position {
    sequence: i64,
}

async fn delivered(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
    body: Body<Position>,
) -> Reply {
    advance(state, user, id, body, false).await
}

async fn read(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
    body: Body<Position>,
) -> Reply {
    advance(state, user, id, body, true).await
}

async fn advance(
    state: AppState,
    user: Uuid,
    id: String,
    body: Body<Position>,
    read: bool,
) -> Reply {
    let id = Uuid::parse_str(&id).map_err(|_| INVALID)?;
    let sequence = body.map_err(|_| INVALID)?.0.sequence;
    let mut tx = state.database.begin().await?;
    let last = lock_conversation(&mut tx, id, user).await?;
    if sequence < 0 || sequence > last {
        return Err(Error(
            StatusCode::BAD_REQUEST,
            "invalid_position",
            "Choose an existing sequence.",
        ));
    }
    let changed: Option<(i64, i64)> = sqlx::query_as(
        "UPDATE conversation_members SET delivered=greatest(delivered,$3),
            last_read=CASE WHEN $4 THEN greatest(last_read,$3) ELSE last_read END
         WHERE conversation_id=$1 AND user_id=$2 AND (delivered<$3 OR ($4 AND last_read<$3))
         RETURNING delivered,last_read",
    )
    .bind(id)
    .bind(user)
    .bind(sequence)
    .bind(read)
    .fetch_optional(&mut *tx)
    .await?;
    let (delivered, last_read) = match changed {
        Some(values) => values,
        None => {
            sqlx::query_as(
                "SELECT delivered,last_read FROM conversation_members
             WHERE conversation_id=$1 AND user_id=$2",
            )
            .bind(id)
            .bind(user)
            .fetch_one(&mut *tx)
            .await?
        }
    };
    let positions = json!({"delivered": delivered, "last_read": last_read});
    if changed.is_none() {
        tx.commit().await?;
        return Ok(Json(positions));
    }
    let recipients = members(&mut tx, id).await?;
    tx.commit().await?;
    Event::publish(
        &state,
        &recipients,
        id,
        user,
        "message.status",
        positions.clone(),
    );
    Event::updated(&state, &recipients, id, user);
    Ok(Json(positions))
}

pub async fn ensure_direct(
    tx: &mut Transaction<'_, Postgres>,
    user: Uuid,
    peer: Uuid,
) -> Result<(Uuid, bool), Error> {
    let low = user.min(peer);
    let high = user.max(peer);
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO conversations(direct_low,direct_high) VALUES ($1,$2)
         ON CONFLICT (direct_low,direct_high) DO NOTHING RETURNING id",
    )
    .bind(low)
    .bind(high)
    .fetch_optional(&mut **tx)
    .await?;
    let id = if let Some(id) = inserted {
        sqlx::query(
            "INSERT INTO conversation_members(conversation_id,user_id) VALUES ($1,$2),($1,$3)",
        )
        .bind(id)
        .bind(low)
        .bind(high)
        .execute(&mut **tx)
        .await?;
        id
    } else {
        sqlx::query_scalar("SELECT id FROM conversations WHERE direct_low=$1 AND direct_high=$2")
            .bind(low)
            .bind(high)
            .fetch_one(&mut **tx)
            .await?
    };
    Ok((id, inserted.is_some()))
}

#[derive(Deserialize)]
struct Group {
    name: String,
    member_ids: Vec<Uuid>,
    /// Hours until it ends; 0 or absent for no end.
    #[serde(default)]
    lasts_hours: i64,
}

async fn group(State(state): State<AppState>, Account(user): Account, body: Body<Group>) -> Reply {
    let Json(mut data) = body.map_err(|_| INVALID)?;
    data.member_ids.sort_unstable();
    data.member_ids.dedup();
    data.member_ids.retain(|id| *id != user);
    if !crate::social::valid_name(&data.name)
        || data.member_ids.len() > 128
        || !(0..=crate::circles::MOST_HOURS).contains(&data.lasts_hours)
    {
        return Err(INVALID);
    }
    let mut tx = state.database.begin().await?;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM contacts WHERE owner_id=$1 AND user_id=ANY($2)")
            .bind(user)
            .bind(&data.member_ids)
            .fetch_one(&mut *tx)
            .await?;
    if count != data.member_ids.len() as i64 {
        return Err(Error(
            StatusCode::FORBIDDEN,
            "contact_required",
            "Choose people from your contacts.",
        ));
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO conversations(kind,title,created_by,admin_id,ends_at)
         VALUES('group',$1,$2,$2,now()+nullif($3,0)*interval '1 hour') RETURNING id",
    )
    .bind(data.name.trim())
    .bind(user)
    .bind(data.lasts_hours as i32)
    .fetch_one(&mut *tx)
    .await?;
    data.member_ids = sqlx::query_scalar(
        "SELECT other FROM unnest($2::uuid[]) AS other WHERE NOT blocked_between($1,other)",
    )
    .bind(user)
    .bind(&data.member_ids)
    .fetch_all(&mut *tx)
    .await?;
    data.member_ids.push(user);
    sqlx::query(
        "INSERT INTO conversation_members(conversation_id,user_id) SELECT $1,unnest($2::uuid[])",
    )
    .bind(id)
    .bind(&data.member_ids)
    .execute(&mut *tx)
    .await?;
    crate::community::note(&mut tx, id, user, "created", None, None).await?;
    let summary = summaries(&mut tx, user, Some(id))
        .await?
        .pop()
        .ok_or(MISSING)?;
    tx.commit().await?;
    Event::updated(&state, &data.member_ids, id, user);
    Ok(Json(summary))
}

async fn roster(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
) -> Reply {
    let id = Uuid::parse_str(&id).map_err(|_| INVALID)?;
    let rows: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id',u.id,'name',coalesce(c.name,u.display_name),'avatar_key',u.avatar_key,
         'email',CASE WHEN u.id=$1 OR c.user_id IS NOT NULL THEN u.email END)
         FROM conversation_members mine JOIN conversation_members other USING(conversation_id)
         JOIN users u ON u.id=other.user_id LEFT JOIN contacts c ON c.owner_id=$1 AND c.user_id=u.id
         WHERE mine.user_id=$1 AND mine.conversation_id=$2 AND mine.left_at IS NULL
           AND other.left_at IS NULL ORDER BY u.display_name,u.id",
    )
    .bind(user)
    .bind(id)
    .fetch_all(&state.database)
    .await?;
    if rows.is_empty() {
        return Err(MISSING);
    }
    Ok(Json(json!({"members":rows})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reaction {
    emoji: String,
}

async fn react(
    State(state): State<AppState>,
    Account(user): Account,
    Path(ids): Path<(String, String)>,
    body: Body<Reaction>,
) -> Reply {
    let Json(input) = body.map_err(|_| INVALID)?;
    if !crate::reactions::accepts(&input.emoji) {
        return Err(Error(
            StatusCode::BAD_REQUEST,
            "invalid_emoji",
            "Choose a supported reaction.",
        ));
    }
    change_reaction(state, user, ids, Some(input.emoji)).await
}

async fn unreact(
    State(state): State<AppState>,
    Account(user): Account,
    Path(ids): Path<(String, String)>,
) -> Reply {
    change_reaction(state, user, ids, None).await
}

async fn change_reaction(
    state: AppState,
    user: Uuid,
    (conversation, message): (String, String),
    emoji: Option<String>,
) -> Reply {
    let conversation = Uuid::parse_str(&conversation).map_err(|_| INVALID)?;
    let message = Uuid::parse_str(&message).map_err(|_| INVALID)?;
    let mut tx = state.database.begin().await?;
    open_to(&mut tx, conversation, user).await?;

    // Serialize edits on this message so each response includes prior committed reactions.
    sqlx::query(
        "SELECT 1 FROM messages m
         JOIN conversation_members member ON member.conversation_id=m.conversation_id
         WHERE m.id=$1 AND m.conversation_id=$2 AND member.user_id=$3 AND member.left_at IS NULL
           AND m.notice IS NULL AND m.deleted_at IS NULL AND m.sequence>member.cleared
         FOR UPDATE OF m FOR KEY SHARE OF member",
    )
    .bind(message)
    .bind(conversation)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Error(
        StatusCode::NOT_FOUND,
        "message_missing",
        "Message unavailable.",
    ))?;

    let result = match emoji {
        Some(value) => {
            sqlx::query(
                "INSERT INTO message_reactions(message_id,user_id,emoji) VALUES($1,$2,$3)
             ON CONFLICT (message_id,user_id) DO UPDATE SET emoji=excluded.emoji
             WHERE message_reactions.emoji<>excluded.emoji",
            )
            .bind(message)
            .bind(user)
            .bind(value)
            .execute(&mut *tx)
            .await?
        }
        None => {
            sqlx::query("DELETE FROM message_reactions WHERE message_id=$1 AND user_id=$2")
                .bind(message)
                .bind(user)
                .execute(&mut *tx)
                .await?
        }
    };
    let reactions: Value =
        sqlx::query_scalar("SELECT reactions FROM messages_with_reactions WHERE id=$1")
            .bind(message)
            .fetch_one(&mut *tx)
            .await?;
    let recipients = if result.rows_affected() > 0 {
        members(&mut tx, conversation).await?
    } else {
        Vec::new()
    };
    tx.commit().await?;
    if !recipients.is_empty() {
        Event::publish(
            &state,
            &recipients,
            conversation,
            user,
            "message.reaction",
            json!({}),
        );
    }
    Ok(Json(json!({"message_id":message,"reactions":reactions})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    text: String,
}

const NOT_YOURS: Error = Error(
    StatusCode::NOT_FOUND,
    "message_missing",
    "Only your own messages can be changed.",
);

async fn edit(
    State(state): State<AppState>,
    Account(user): Account,
    Path(ids): Path<(String, String)>,
    body: Body<Edit>,
) -> Result<StatusCode, Error> {
    let id = Uuid::parse_str(&ids.0).map_err(|_| INVALID)?;
    let message = Uuid::parse_str(&ids.1).map_err(|_| INVALID)?;
    let text = body.map_err(|_| INVALID)?.0.text;
    if text.trim().is_empty() || text.chars().count() > 4000 || text.contains('\0') {
        return Err(INVALID);
    }
    let mut tx = state.database.begin().await?;
    lock_conversation(&mut tx, id, user).await?;
    open_to(&mut tx, id, user).await?;
    // A photo has no words to change.
    let found = sqlx::query(
        "UPDATE messages SET body=$4, edited_at=CASE WHEN body=$4 THEN edited_at ELSE now() END
         WHERE id=$1 AND conversation_id=$2 AND sender_id=$3 AND deleted_at IS NULL AND media_id IS NULL
           AND notice IS NULL",
    )
    .bind(message)
    .bind(id)
    .bind(user)
    .bind(&text)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if !found {
        return Err(NOT_YOURS);
    }
    let recipients = members(&mut tx, id).await?;
    tx.commit().await?;
    Event::updated(&state, &recipients, id, user);
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes my message for everyone. Its photo goes too, unless something else shows it.
async fn remove(
    State(state): State<AppState>,
    Account(user): Account,
    Path(ids): Path<(String, String)>,
) -> Result<StatusCode, Error> {
    let id = Uuid::parse_str(&ids.0).map_err(|_| INVALID)?;
    let message = Uuid::parse_str(&ids.1).map_err(|_| INVALID)?;
    let mut tx = state.database.begin().await?;
    lock_conversation(&mut tx, id, user).await?;
    let media: Option<Uuid> = sqlx::query_scalar(
        "SELECT media_id FROM messages
         WHERE id=$1 AND conversation_id=$2 AND sender_id=$3 AND notice IS NULL",
    )
    .bind(message)
    .bind(id)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(NOT_YOURS)?;
    sqlx::query(
        "UPDATE messages SET body='', media_id=NULL, deleted_at=coalesce(deleted_at, now())
         WHERE id=$1",
    )
    .bind(message)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM message_reactions WHERE message_id=$1")
        .bind(message)
        .execute(&mut *tx)
        .await?;
    if let Some(media) = media {
        sqlx::query(
            "DELETE FROM media WHERE id=$1
             AND NOT EXISTS(SELECT 1 FROM messages WHERE media_id=$1)
             AND NOT EXISTS(SELECT 1 FROM stories WHERE media_id=$1)
             AND NOT EXISTS(SELECT 1 FROM conversations WHERE photo_id=$1)
             AND NOT EXISTS(SELECT 1 FROM users WHERE avatar_key='m-'||$1::text)",
        )
        .bind(media)
        .execute(&mut *tx)
        .await?;
    }
    let recipients = members(&mut tx, id).await?;
    tx.commit().await?;
    Event::updated(&state, &recipients, id, user);
    Ok(StatusCode::NO_CONTENT)
}

/// Hides what a chat holds so far from me alone, and with `hide` takes it off my list.
async fn forget(state: AppState, user: Uuid, id: &str, hide: bool) -> Result<StatusCode, Error> {
    let id = Uuid::parse_str(id).map_err(|_| INVALID)?;
    let mut tx = state.database.begin().await?;
    let last = lock_conversation(&mut tx, id, user).await?;
    sqlx::query(
        "UPDATE conversation_members SET cleared=$3, delivered=greatest(delivered,$3),
         last_read=greatest(last_read,$3), hidden_at=CASE WHEN $4 THEN $3 ELSE hidden_at END
         WHERE conversation_id=$1 AND user_id=$2",
    )
    .bind(id)
    .bind(user)
    .bind(last)
    .bind(hide)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Event::updated(&state, &[user], id, user);
    Ok(StatusCode::NO_CONTENT)
}

async fn clear(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
) -> Result<StatusCode, Error> {
    forget(state, user, &id, false).await
}

async fn remove_chat(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
) -> Result<StatusCode, Error> {
    forget(state, user, &id, true).await
}
