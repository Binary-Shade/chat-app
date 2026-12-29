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
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, Postgres, Transaction};
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/conversations", get(list))
        .route("/v1/conversations/group", post(group))
        .route("/v1/conversations/{id}/members", get(roster))
        .route("/v1/conversations/direct", post(direct))
        .route("/v1/conversations/{id}/messages", get(history).post(send))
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
}

async fn summaries(
    db: &mut PgConnection,
    user: Uuid,
    id: Option<Uuid>,
) -> Result<Vec<Value>, Error> {
    Ok(sqlx::query_scalar(
        "SELECT jsonb_build_object(
            'id', c.id, 'kind', c.kind, 'title', coalesce(c.title, peer.display_name),
            'avatar_key', peer.avatar_key, 'peer_id', peer.id, 'peer_email',peer.email,
            'last_sequence', c.last_sequence, 'last_message', to_jsonb(latest),
            'delivered', mine.delivered, 'last_read', mine.last_read,
            'member_count', (SELECT count(*) FROM conversation_members WHERE conversation_id=c.id),
            'unread_count', (SELECT count(*) FROM messages
                WHERE conversation_id=c.id AND sequence>mine.last_read AND sender_id<>$1)
         )
         FROM conversation_members mine
         JOIN conversations c ON c.id=mine.conversation_id
         LEFT JOIN users peer ON peer.id=CASE WHEN c.direct_low=$1 THEN c.direct_high ELSE c.direct_low END
         LEFT JOIN message_details latest ON latest.conversation_id=c.id AND latest.sequence=c.last_sequence
         WHERE mine.user_id=$1 AND ($2::uuid IS NULL OR c.id=$2)
         ORDER BY coalesce(latest.sent_at, floor(extract(epoch FROM c.created_at)*1000)::bigint) DESC, c.id"
    )
    .bind(user)
    .bind(id)
    .fetch_all(db)
    .await?)
}

async fn list(State(state): State<AppState>, Account(user): Account) -> Reply {
    let mut db = state.database.acquire().await?;
    let mut conversations = summaries(&mut db, user, None).await?;
    for item in &mut conversations {
        let peer = item["peer_id"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok());
        item["online"] = json!(peer.is_some_and(|id| state.presence.online(id)));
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
    let summary = summaries(&mut tx, user, Some(id))
        .await?
        .pop()
        .ok_or(MISSING)?;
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
    sqlx::query(
        "SELECT 1 FROM conversation_members WHERE conversation_id=$1 AND user_id=$2 FOR SHARE",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    let forward = page.after.is_some();
    let sql = if forward {
        "SELECT * FROM messages_with_reactions WHERE conversation_id=$1 AND sequence>$2 ORDER BY sequence LIMIT $3"
    } else {
        "SELECT * FROM messages_with_reactions WHERE conversation_id=$1 AND sequence<$2 ORDER BY sequence DESC LIMIT $3"
    };
    let mut messages = sqlx::query_as::<_, Message>(sql)
        .bind(id)
        .bind(page.after.or(page.before).unwrap_or(i64::MAX))
        .bind(limit + 1)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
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
         WHERE c.id=$1 AND m.user_id=$2 FOR UPDATE OF c",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(MISSING)
}

async fn members(db: &mut PgConnection, id: Uuid) -> Result<Vec<Uuid>, Error> {
    Ok(
        sqlx::query_scalar("SELECT user_id FROM conversation_members WHERE conversation_id=$1")
            .bind(id)
            .fetch_all(db)
            .await?,
    )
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
    let inserted = sqlx::query(
        "INSERT INTO messages(conversation_id,sender_id,client_id,body,sequence,media_id)
         VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT (sender_id,client_id) DO NOTHING",
    )
    .bind(id)
    .bind(user)
    .bind(&input.client_id)
    .bind(&input.text)
    .bind(sequence)
    .bind(input.media_id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;

    let message = sqlx::query_as::<_, Message>(
        "SELECT * FROM messages_with_reactions
         WHERE sender_id=$1 AND client_id=$2 AND conversation_id=$3 AND text=$4
           AND (media->>'id')::uuid IS NOT DISTINCT FROM $5",
    )
    .bind(user)
    .bind(&input.client_id)
    .bind(id)
    .bind(&input.text)
    .bind(input.media_id)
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
}

async fn group(State(state): State<AppState>, Account(user): Account, body: Body<Group>) -> Reply {
    let Json(mut data) = body.map_err(|_| INVALID)?;
    data.member_ids.sort_unstable();
    data.member_ids.dedup();
    data.member_ids.retain(|id| *id != user);
    if !crate::social::valid_name(&data.name) || !(1..=128).contains(&data.member_ids.len()) {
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
    let id: Uuid =
        sqlx::query_scalar("INSERT INTO conversations(kind,title) VALUES('group',$1) RETURNING id")
            .bind(data.name.trim())
            .fetch_one(&mut *tx)
            .await?;
    data.member_ids.push(user);
    sqlx::query(
        "INSERT INTO conversation_members(conversation_id,user_id) SELECT $1,unnest($2::uuid[])",
    )
    .bind(id)
    .bind(&data.member_ids)
    .execute(&mut *tx)
    .await?;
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
        "SELECT jsonb_build_object('id',u.id,'name',u.display_name,'avatar_key',u.avatar_key,
         'email',CASE WHEN u.id=$1 OR c.user_id IS NOT NULL THEN u.email END)
         FROM conversation_members mine JOIN conversation_members other USING(conversation_id)
         JOIN users u ON u.id=other.user_id LEFT JOIN contacts c ON c.owner_id=$1 AND c.user_id=u.id
         WHERE mine.user_id=$1 AND mine.conversation_id=$2 ORDER BY u.display_name,u.id",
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

    // Serialize edits on this message so each response includes prior committed reactions.
    sqlx::query(
        "SELECT 1 FROM messages m
         JOIN conversation_members member ON member.conversation_id=m.conversation_id
         WHERE m.id=$1 AND m.conversation_id=$2 AND member.user_id=$3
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
