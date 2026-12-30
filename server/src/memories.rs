//! Memories: what members keep of an ended community once the community is deleted.
//!
//! A memory is written when the community ends. It holds the numbers, who was there and the
//! photos, and no messages. Each member names and colours their own folder of it.

use crate::{
    AppState,
    auth::{Account, Error},
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// The colours a folder can be.
const COLOURS: i16 = 8;
const LONGEST_NAME: usize = 40;

const INVALID: Error = Error(
    StatusCode::BAD_REQUEST,
    "invalid_folder",
    "Use a name of up to 40 characters.",
);
const MISSING: Error = Error(
    StatusCode::NOT_FOUND,
    "memory_missing",
    "Memory unavailable.",
);

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/memories", get(list))
        .route("/v1/memories/{id}", get(open).patch(change).delete(remove))
}

/// Writes the memory of an ended community, once.
pub async fn keep(db: &mut PgConnection, id: Uuid) -> Result<(), sqlx::Error> {
    let new: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO memories(id,title,photo_id,started_at,ended_at,messages)
         SELECT c.id, c.title, c.photo_id, c.created_at, c.ends_at,
           (SELECT count(*) FROM messages WHERE conversation_id=c.id AND notice IS NULL AND deleted_at IS NULL)
         FROM conversations c
         WHERE c.id=$1 AND c.kind='group' AND c.ends_at<=now()
           AND EXISTS(SELECT 1 FROM conversation_members WHERE conversation_id=c.id AND left_at IS NULL)
         ON CONFLICT (id) DO NOTHING RETURNING id",
    )
    .bind(id)
    .fetch_optional(&mut *db)
    .await?;
    if new.is_none() {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO memory_members(memory_id,user_id,cleared)
         SELECT conversation_id, user_id, cleared FROM conversation_members
         WHERE conversation_id=$1 AND left_at IS NULL",
    )
    .bind(id)
    .execute(&mut *db)
    .await?;
    sqlx::query(
        "INSERT INTO memory_photos(memory_id,message_id,sender_id,sent_at,sequence,media_id)
         SELECT conversation_id, id, sender_id, sent_at, sequence, media_id FROM messages
         WHERE conversation_id=$1 AND media_id IS NOT NULL AND deleted_at IS NULL",
    )
    .bind(id)
    .execute(&mut *db)
    .await?;
    Ok(())
}

/// Deletes the photos that nothing shows any more.
pub async fn drop_unshown(db: &mut PgConnection, media: &[Uuid]) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM media WHERE id=ANY($1)
         AND NOT EXISTS(SELECT 1 FROM messages WHERE media_id=media.id)
         AND NOT EXISTS(SELECT 1 FROM stories WHERE media_id=media.id)
         AND NOT EXISTS(SELECT 1 FROM conversations WHERE photo_id=media.id)
         AND NOT EXISTS(SELECT 1 FROM users WHERE avatar_key='m-' || media.id::text)
         AND NOT EXISTS(SELECT 1 FROM memories WHERE photo_id=media.id)
         AND NOT EXISTS(SELECT 1 FROM memory_photos WHERE media_id=media.id)",
    )
    .bind(media)
    .execute(db)
    .await?;
    Ok(())
}

/// Deletes memories that are on no one's shelf, once their community is gone too. Until then they
/// stay, so that a removed one is not written again.
async fn forget(db: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = db.begin().await?;
    let gone: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM memories m
         WHERE NOT EXISTS(SELECT 1 FROM conversations WHERE id=m.id)
           AND NOT EXISTS(SELECT 1 FROM memory_members WHERE memory_id=m.id AND NOT hidden)
         FOR UPDATE",
    )
    .fetch_all(&mut *tx)
    .await?;
    if gone.is_empty() {
        return Ok(());
    }
    let media: Vec<Uuid> = sqlx::query_scalar(
        "SELECT media_id FROM memory_photos WHERE memory_id=ANY($1) AND media_id IS NOT NULL
         UNION SELECT photo_id FROM memories WHERE id=ANY($1) AND photo_id IS NOT NULL",
    )
    .bind(&gone)
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM memories WHERE id=ANY($1)")
        .bind(&gone)
        .execute(&mut *tx)
        .await?;
    drop_unshown(&mut tx, &media).await?;
    tx.commit().await
}

/// Writes any memory that is due, such as that of a community whose end date has passed.
pub async fn sweep(db: &PgPool) -> Result<(), sqlx::Error> {
    let due: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM conversations c WHERE kind='group' AND ends_at<=now()
           AND NOT EXISTS(SELECT 1 FROM memories WHERE id=c.id)",
    )
    .fetch_all(db)
    .await?;
    for id in due {
        let mut tx = db.begin().await?;
        keep(&mut tx, id).await?;
        tx.commit().await?;
    }
    forget(db).await
}

/// The caller's shelf, the latest to end first.
async fn list(State(state): State<AppState>, Account(user): Account) -> Result<Json<Value>, Error> {
    // A community that has just reached its end date is on the shelf at once.
    sweep(&state.database).await?;
    let memories: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object(
           'id', m.id, 'title', coalesce(mine.label, m.title), 'colour', mine.colour, 'photo', m.photo_id,
           'from', floor(extract(epoch FROM m.started_at)*1000)::bigint,
           'to', floor(extract(epoch FROM m.ended_at)*1000)::bigint,
           'members', (SELECT count(*) FROM memory_members WHERE memory_id=m.id),
           'photos', (SELECT count(*) FROM memory_photos WHERE memory_id=m.id AND sequence>mine.cleared),
           'cover', (SELECT coalesce(jsonb_agg(media_id ORDER BY sequence), '[]'::jsonb) FROM (
              SELECT media_id, sequence FROM memory_photos
              WHERE memory_id=m.id AND media_id IS NOT NULL AND sequence>mine.cleared
              ORDER BY sequence DESC LIMIT 3) shown),
           'open', EXISTS(SELECT 1 FROM conversations WHERE id=m.id))
         FROM memories m
         JOIN memory_members mine ON mine.memory_id=m.id AND mine.user_id=$1 AND NOT mine.hidden
         ORDER BY m.ended_at DESC, m.id LIMIT 200",
    )
    .bind(user)
    .fetch_all(&state.database)
    .await?;
    Ok(Json(json!({"memories": memories})))
}

/// One memory, with what its recap is told from.
async fn open(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
) -> Result<Json<Value>, Error> {
    let id = Uuid::parse_str(&id).map_err(|_| MISSING)?;
    let cleared: i64 = sqlx::query_scalar(
        "SELECT cleared FROM memory_members WHERE memory_id=$1 AND user_id=$2 AND NOT hidden",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&state.database)
    .await?
    .ok_or(MISSING)?;
    let mut memory: Value = sqlx::query_scalar(
        "SELECT jsonb_build_object(
           'id', id, 'title', title, 'photo', photo_id, 'messages', messages,
           'from', floor(extract(epoch FROM started_at)*1000)::bigint,
           'to', floor(extract(epoch FROM ended_at)*1000)::bigint,
           'days', greatest(1, ceil(extract(epoch FROM ended_at - started_at)/86400))::bigint,
           'members', (SELECT count(*) FROM memory_members WHERE memory_id=memories.id),
           'open', EXISTS(SELECT 1 FROM conversations WHERE id=memories.id))
         FROM memories WHERE id=$1",
    )
    .bind(id)
    .fetch_one(&state.database)
    .await?;
    // Someone on either side of a block, or gone, is not offered.
    let people: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id', u.id, 'name', coalesce(saved.name, u.display_name),
           'email', u.email, 'avatar_key', u.avatar_key, 'saved', saved.user_id IS NOT NULL)
         FROM memory_members m JOIN users u ON u.id=m.user_id
         LEFT JOIN contacts saved ON saved.owner_id=$2 AND saved.user_id=u.id
         WHERE m.memory_id=$1 AND u.id<>$2 AND u.deleted_at IS NULL AND NOT blocked_between($2, u.id)
         ORDER BY saved.name IS NULL, coalesce(saved.name, u.display_name), u.id",
    )
    .bind(id)
    .bind(user)
    .fetch_all(&state.database)
    .await?;
    let shots: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object(
           'id', p.message_id, 'sender_id', p.sender_id,
           'sender_name', coalesce(saved.name, u.display_name), 'sender_avatar', u.avatar_key,
           'media', CASE WHEN media.id IS NULL THEN NULL
             ELSE jsonb_build_object('id', media.id, 'width', media.width, 'height', media.height) END,
           'sent_at', floor(extract(epoch FROM p.sent_at)*1000)::bigint)
         FROM memory_photos p
         JOIN users u ON u.id=p.sender_id
         LEFT JOIN media ON media.id=p.media_id
         LEFT JOIN contacts saved ON saved.owner_id=$2 AND saved.user_id=p.sender_id
         WHERE p.memory_id=$1 AND p.sequence>$3
         ORDER BY p.sequence DESC LIMIT 500",
    )
    .bind(id)
    .bind(user)
    .bind(cleared)
    .fetch_all(&state.database)
    .await?;
    memory["people"] = people.into();
    memory["shots"] = shots.into();
    Ok(Json(memory))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Folder {
    /// Empty to go back to the community's name.
    name: Option<String>,
    colour: Option<i16>,
}

/// Names or colours the caller's folder. No one else's changes.
async fn change(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
    Json(input): Json<Folder>,
) -> Result<StatusCode, Error> {
    let id = Uuid::parse_str(&id).map_err(|_| MISSING)?;
    let name = input.name.as_deref().map(str::trim);
    if name.is_some_and(|n| n.chars().count() > LONGEST_NAME)
        || input.colour.is_some_and(|c| !(0..COLOURS).contains(&c))
    {
        return Err(INVALID);
    }
    let changed = sqlx::query(
        "UPDATE memory_members SET
           label=CASE WHEN $3::text IS NULL THEN label ELSE nullif($3, '') END,
           colour=coalesce($4, colour)
         WHERE memory_id=$1 AND user_id=$2 AND NOT hidden",
    )
    .bind(id)
    .bind(user)
    .bind(name)
    .bind(input.colour)
    .execute(&state.database)
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(MISSING);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Takes a memory off the caller's shelf. Everyone else keeps theirs.
async fn remove(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
) -> Result<StatusCode, Error> {
    let id = Uuid::parse_str(&id).map_err(|_| MISSING)?;
    let hidden =
        sqlx::query("UPDATE memory_members SET hidden=true WHERE memory_id=$1 AND user_id=$2")
            .bind(id)
            .bind(user)
            .execute(&state.database)
            .await?
            .rows_affected();
    if hidden == 0 {
        return Err(MISSING);
    }
    forget(&state.database).await?;
    Ok(StatusCode::NO_CONTENT)
}
