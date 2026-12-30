//! What keeps people safe: blocking, reporting, and deleting one's own account.

use crate::{
    AppState,
    auth::{Account, Error},
    socket::Event,
};
use argon2::{Argon2, PasswordHash, PasswordVerifier};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{delete, post, put},
};
use serde::Deserialize;
use uuid::Uuid;

const INVALID: Error = Error(
    StatusCode::BAD_REQUEST,
    "invalid_input",
    "Check the request fields.",
);
const MISSING: Error = Error(StatusCode::NOT_FOUND, "not_found", "No matching record.");
/// Reports one person may send in a day.
const MOST_REPORTS: i64 = 30;

type Body<T> = Result<Json<T>, JsonRejection>;
type Done = Result<StatusCode, Error>;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/blocks/{user_id}", put(block).delete(unblock))
        .route("/v1/reports", post(report))
        .route("/v1/me", delete(delete_account))
        .layer(DefaultBodyLimit::max(4096))
}

async fn block(
    State(state): State<AppState>,
    Account(user): Account,
    Path(other): Path<String>,
) -> Done {
    let other = Uuid::parse_str(&other).map_err(|_| INVALID)?;
    if other == user {
        return Err(INVALID);
    }
    let known: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id=$1)")
        .bind(other)
        .fetch_one(&state.database)
        .await?;
    if !known {
        return Err(MISSING);
    }
    sqlx::query("INSERT INTO blocks(blocker_id,blocked_id) VALUES($1,$2) ON CONFLICT DO NOTHING")
        .bind(user)
        .bind(other)
        .execute(&state.database)
        .await?;
    // Only my own screens change: the other person is not told.
    Event::updated(&state, &[user], Uuid::nil(), user);
    Ok(StatusCode::NO_CONTENT)
}

async fn unblock(
    State(state): State<AppState>,
    Account(user): Account,
    Path(other): Path<String>,
) -> Done {
    let other = Uuid::parse_str(&other).map_err(|_| INVALID)?;
    sqlx::query("DELETE FROM blocks WHERE blocker_id=$1 AND blocked_id=$2")
        .bind(user)
        .bind(other)
        .execute(&state.database)
        .await?;
    Event::updated(&state, &[user], Uuid::nil(), user);
    Ok(StatusCode::NO_CONTENT)
}

/// A person, or one message of theirs.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    #[serde(default)]
    user_id: Option<Uuid>,
    #[serde(default)]
    message_id: Option<Uuid>,
    reason: String,
}

async fn report(State(state): State<AppState>, Account(user): Account, body: Body<Report>) -> Done {
    let Json(input) = body.map_err(|_| INVALID)?;
    let reason = input.reason.trim();
    if reason.is_empty() || reason.chars().count() > 500 || reason.contains('\0') {
        return Err(INVALID);
    }
    let today: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM reports WHERE reporter_id=$1 AND created_at>now()-interval '1 day'",
    )
    .bind(user)
    .fetch_one(&state.database)
    .await?;
    if today >= MOST_REPORTS {
        return Err(Error(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "You have sent many reports today. Try again tomorrow.",
        ));
    }
    let (reported, excerpt): (Uuid, Option<String>) = match input.message_id {
        // Only someone who can read a message may report it.
        Some(message) => sqlx::query_as(
            "SELECT m.sender_id, CASE WHEN m.media_id IS NULL THEN left(m.body,1000)
                    ELSE 'photo ' || m.media_id || ' ' || left(m.body,900) END
             FROM messages m JOIN conversation_members mine
               ON mine.conversation_id=m.conversation_id AND mine.user_id=$2 AND mine.left_at IS NULL
             WHERE m.id=$1 AND m.notice IS NULL AND m.sequence>mine.cleared",
        )
        .bind(message)
        .bind(user)
        .fetch_optional(&state.database)
        .await?
        .ok_or(MISSING)?,
        None => (
            sqlx::query_scalar("SELECT id FROM users WHERE id=$1")
                .bind(input.user_id.ok_or(INVALID)?)
                .fetch_optional(&state.database)
                .await?
                .ok_or(MISSING)?,
            None,
        ),
    };
    if reported == user {
        return Err(INVALID);
    }
    sqlx::query(
        "INSERT INTO reports(reporter_id,reported_id,message_id,excerpt,reason)
         VALUES($1,$2,$3,$4,$5)",
    )
    .bind(user)
    .bind(reported)
    .bind(input.message_id)
    .bind(excerpt)
    .bind(reason)
    .execute(&state.database)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The newest reports, for whoever runs the server.
pub async fn print_reports(database: &sqlx::PgPool) -> Result<(), sqlx::Error> {
    let rows: Vec<(String, String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT to_char(r.created_at,'YYYY-MM-DD HH24:MI'), a.email, b.email, r.reason, r.excerpt
         FROM reports r JOIN users a ON a.id=r.reporter_id JOIN users b ON b.id=r.reported_id
         ORDER BY r.created_at DESC LIMIT 100",
    )
    .fetch_all(database)
    .await?;
    if rows.is_empty() {
        println!("No reports");
    }
    for (when, reporter, reported, reason, excerpt) in rows {
        println!("{when}  {reporter} reported {reported}\n  why: {reason:?}");
        if let Some(excerpt) = excerpt {
            println!("  said: {excerpt:?}");
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    password: String,
}

/// Erases what the account holds. What others said stays, and shows whom it answered as deleted.
async fn delete_account(
    State(state): State<AppState>,
    Account(user): Account,
    body: Body<Confirmation>,
) -> Done {
    let password = body.map_err(|_| INVALID)?.0.password;
    crate::auth::attempt(&state, &format!("delete:{user}"), 5).await?;
    let stored: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id=$1")
        .bind(user)
        .fetch_one(&state.database)
        .await?;
    let right = tokio::task::spawn_blocking(move || {
        PasswordHash::new(&stored).is_ok_and(|hash| {
            Argon2::default()
                .verify_password(password.as_bytes(), &hash)
                .is_ok()
        })
    })
    .await
    .unwrap_or(false);
    if !right {
        return Err(Error(
            StatusCode::FORBIDDEN,
            "wrong_password",
            "That password is not right.",
        ));
    }

    let mut tx = state.database.begin().await?;
    let communities: Vec<Uuid> = sqlx::query_scalar(
        "SELECT c.id FROM conversations c JOIN conversation_members m ON m.conversation_id=c.id
         WHERE c.kind='group' AND m.user_id=$1 AND m.left_at IS NULL ORDER BY c.id",
    )
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    for community in communities {
        crate::community::depart(&mut tx, community, user).await?;
    }
    for statement in [
        "UPDATE messages SET body='', media_id=NULL, deleted_at=coalesce(deleted_at,now())
         WHERE sender_id=$1 AND notice IS NULL",
        "DELETE FROM message_reactions WHERE user_id=$1",
        "DELETE FROM stories WHERE owner_id=$1",
        "DELETE FROM memory_members WHERE user_id=$1",
        "DELETE FROM contacts WHERE owner_id=$1 OR user_id=$1",
        "DELETE FROM connect_requests WHERE sender_id=$1 OR receiver_id=$1",
        "DELETE FROM blocks WHERE blocker_id=$1 OR blocked_id=$1",
        "UPDATE conversations SET photo_id=NULL
         WHERE photo_id IN (SELECT id FROM media WHERE owner_id=$1)",
        "DELETE FROM media WHERE owner_id=$1",
        // Push tokens and socket tickets hang from the sessions.
        "DELETE FROM sessions WHERE user_id=$1",
        "UPDATE users SET email='deleted-' || id || '@deleted.invalid', display_name='Deleted account',
         avatar_key=NULL, password_hash='!', notifications_enabled=false, deleted_at=now()
         WHERE id=$1",
    ] {
        sqlx::query(statement).bind(user).execute(&mut *tx).await?;
    }
    let partners: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT other.user_id FROM conversation_members mine
         JOIN conversation_members other USING(conversation_id)
         WHERE mine.user_id=$1 AND other.user_id<>$1 AND other.left_at IS NULL",
    )
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    state.nearby.close(&state, user);
    Event::updated(&state, &partners, Uuid::nil(), user);
    Ok(StatusCode::NO_CONTENT)
}
