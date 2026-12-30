//! What a community leaves behind: its photo wall, the recap when it ends, and its deletion.
//!
//! An ended community stays for `KEPT_DAYS`, so that members can save photos and keep people.
//! Then it is deleted with its messages and every photo that nothing else shows.

use crate::{
    AppState,
    auth::{Account, Error},
    community::note,
    conversations::members,
    socket::Event,
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;

const KEPT_DAYS: i32 = 7;
/// The newest photos a wall holds.
const MOST_PHOTOS: i64 = 500;

const MISSING: Error = Error(
    StatusCode::NOT_FOUND,
    "conversation_missing",
    "Community unavailable.",
);
const NOT_ADMIN: Error = Error(
    StatusCode::FORBIDDEN,
    "not_admin",
    "Only the admin can do that.",
);

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/conversations/{id}/photos", get(photos))
        .route("/v1/conversations/{id}/recap", get(recap))
        .route("/v1/conversations/{id}/close", post(close))
}

/// The sequence up to which `user` sees nothing, if they are in the community.
async fn cleared(db: &PgPool, id: Uuid, user: Uuid) -> Result<i64, Error> {
    sqlx::query_scalar(
        "SELECT m.cleared FROM conversation_members m JOIN conversations c ON c.id=m.conversation_id
         WHERE m.conversation_id=$1 AND m.user_id=$2 AND m.left_at IS NULL AND c.kind='group'",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(db)
    .await?
    .ok_or(MISSING)
}

/// Newest first. A member sees the photos of the messages they can read.
async fn photos(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
) -> Result<Json<Value>, Error> {
    let id = Uuid::parse_str(&id).map_err(|_| MISSING)?;
    let cleared = cleared(&state.database, id, user).await?;
    let photos: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object(
           'id', m.id, 'sender_id', m.sender_id, 'sender_name', coalesce(saved.name, u.display_name), 'sender_avatar', u.avatar_key,
           'media', jsonb_build_object('id', media.id, 'width', media.width, 'height', media.height),
           'sent_at', floor(extract(epoch FROM m.sent_at)*1000)::bigint)
         FROM messages m
         JOIN media ON media.id=m.media_id
         JOIN users u ON u.id=m.sender_id
         LEFT JOIN contacts saved ON saved.owner_id=$2 AND saved.user_id=m.sender_id
         WHERE m.conversation_id=$1 AND m.sequence>$3 AND m.deleted_at IS NULL
         ORDER BY m.sequence DESC LIMIT $4",
    )
    .bind(id)
    .bind(user)
    .bind(cleared)
    .bind(MOST_PHOTOS)
    .fetch_all(&state.database)
    .await?;
    Ok(Json(json!({"photos": photos})))
}

/// The community in numbers, and the people in it that the caller could keep.
async fn recap(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
) -> Result<Json<Value>, Error> {
    let id = Uuid::parse_str(&id).map_err(|_| MISSING)?;
    cleared(&state.database, id, user).await?;
    let (messages, photos, count, days, from, to): (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT
           (SELECT count(*) FROM messages WHERE conversation_id=c.id AND notice IS NULL AND deleted_at IS NULL),
           (SELECT count(*) FROM messages WHERE conversation_id=c.id AND media_id IS NOT NULL AND deleted_at IS NULL),
           (SELECT count(*) FROM conversation_members WHERE conversation_id=c.id AND left_at IS NULL),
           greatest(1, ceil(extract(epoch FROM least(coalesce(c.ends_at, now()), now()) - c.created_at)/86400))::bigint,
           (extract(epoch FROM c.created_at)*1000)::bigint,
           (extract(epoch FROM least(coalesce(c.ends_at, now()), now()))*1000)::bigint
         FROM conversations c WHERE c.id=$1",
    )
    .bind(id)
    .fetch_one(&state.database)
    .await?;
    // Someone on either side of a block, or gone, is not offered.
    let people: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id', u.id, 'name', coalesce(saved.name, u.display_name),
           'email', u.email, 'avatar_key', u.avatar_key, 'saved', saved.user_id IS NOT NULL)
         FROM conversation_members m JOIN users u ON u.id=m.user_id
         LEFT JOIN contacts saved ON saved.owner_id=$2 AND saved.user_id=u.id
         WHERE m.conversation_id=$1 AND m.left_at IS NULL AND u.id<>$2 AND u.deleted_at IS NULL
           AND NOT blocked_between($2, u.id)
         ORDER BY m.joined_at, u.id",
    )
    .bind(id)
    .bind(user)
    .fetch_all(&state.database)
    .await?;
    Ok(Json(json!({
        "messages": messages, "photos": photos, "members": count, "days": days,
        "from": from, "to": to, "people": people
    })))
}

/// Ends the community now. Its admin can still give it a new end while it is kept.
async fn close(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
) -> Result<StatusCode, Error> {
    let id = Uuid::parse_str(&id).map_err(|_| MISSING)?;
    let mut tx = state.database.begin().await?;
    let (admin, ended): (Option<Uuid>, bool) = sqlx::query_as(
        "SELECT c.admin_id, coalesce(c.ends_at<=now(), false) FROM conversations c
         JOIN conversation_members m ON m.conversation_id=c.id
         WHERE c.id=$1 AND c.kind='group' AND m.user_id=$2 AND m.left_at IS NULL FOR UPDATE OF c",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(MISSING)?;
    if admin != Some(user) {
        return Err(NOT_ADMIN);
    }
    if ended {
        return Ok(StatusCode::NO_CONTENT);
    }
    sqlx::query("UPDATE conversations SET ends_at=now() WHERE id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    note(&mut tx, id, user, "closed", None, None).await?;
    let recipients = members(&mut tx, id).await?;
    tx.commit().await?;
    Event::updated(&state, &recipients, id, user);
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes every community that ended more than `KEPT_DAYS` ago, and tells who was in it.
async fn purge(state: &AppState) -> Result<(), sqlx::Error> {
    let due: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM conversations
         WHERE kind='group' AND ends_at < now() - make_interval(days => $1)",
    )
    .bind(KEPT_DAYS)
    .fetch_all(&state.database)
    .await?;
    for id in due {
        let mut tx = state.database.begin().await?;
        // Checked again under the lock: the admin may just have given it a new end.
        let still: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM conversations
             WHERE id=$1 AND ends_at < now() - make_interval(days => $2) FOR UPDATE",
        )
        .bind(id)
        .bind(KEPT_DAYS)
        .fetch_optional(&mut *tx)
        .await?;
        if still.is_none() {
            continue;
        }
        let recipients: Vec<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM conversation_members WHERE conversation_id=$1 AND left_at IS NULL",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
        let media: Vec<Uuid> = sqlx::query_scalar(
            "SELECT media_id FROM messages WHERE conversation_id=$1 AND media_id IS NOT NULL
             UNION SELECT photo_id FROM conversations WHERE id=$1 AND photo_id IS NOT NULL",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM conversations WHERE id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        // A photo that another chat, story, community or profile still shows stays.
        sqlx::query(
            "DELETE FROM media WHERE id=ANY($1)
             AND NOT EXISTS(SELECT 1 FROM messages WHERE media_id=media.id)
             AND NOT EXISTS(SELECT 1 FROM stories WHERE media_id=media.id)
             AND NOT EXISTS(SELECT 1 FROM conversations WHERE photo_id=media.id)
             AND NOT EXISTS(SELECT 1 FROM users WHERE avatar_key='m-' || media.id::text)",
        )
        .bind(&media)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Event::updated(state, &recipients, id, Uuid::nil());
    }
    Ok(())
}

/// Purges at start and every ten minutes after.
pub fn keep_purging(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(600));
        loop {
            every.tick().await;
            if let Err(error) = purge(&state).await {
                eprintln!("could not delete ended communities: {error}");
            }
        }
    });
}
