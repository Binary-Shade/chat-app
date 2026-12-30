//! Running a community: its details, who is in it, and its admin.
//!
//! Every change locks the conversation, so two of them cannot cross, and leaves a notice in the chat.

use crate::{
    AppState,
    auth::{Account, Error},
    conversations::members,
    socket::Event,
};
use axum::{
    Json,
    extract::{Path, State, rejection::JsonRejection},
    http::StatusCode,
};
use serde::Deserialize;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

/// The admin and everyone they can add.
pub(crate) const MOST_MEMBERS: i64 = 129;

const MISSING: Error = Error(
    StatusCode::NOT_FOUND,
    "conversation_missing",
    "Community unavailable.",
);
const INVALID: Error = Error(
    StatusCode::BAD_REQUEST,
    "invalid_input",
    "Check the request fields.",
);
const NOT_ADMIN: Error = Error(
    StatusCode::FORBIDDEN,
    "not_admin",
    "Only the admin can do that.",
);
const NOT_A_MEMBER: Error = Error(
    StatusCode::NOT_FOUND,
    "not_a_member",
    "They are not in this community.",
);

type Body<T> = Result<Json<T>, JsonRejection>;
type Done = Result<StatusCode, Error>;

#[derive(sqlx::FromRow)]
struct Community {
    title: String,
    about: String,
    photo_id: Option<Uuid>,
    admin_id: Option<Uuid>,
    last_sequence: i64,
    ended: bool,
}

fn parse(id: &str) -> Result<Uuid, Error> {
    Uuid::parse_str(id).map_err(|_| INVALID)
}

/// The community, held until the change is done. `user` must be in it.
async fn locked(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    user: Uuid,
) -> Result<Community, Error> {
    sqlx::query_as(
        "SELECT c.title,c.about,c.photo_id,c.admin_id,c.last_sequence,
           coalesce(c.ends_at<=now(),false) AS ended FROM conversations c
         JOIN conversation_members m ON m.conversation_id=c.id
         WHERE c.id=$1 AND c.kind='group' AND m.user_id=$2 AND m.left_at IS NULL FOR UPDATE OF c",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(MISSING)
}

fn admin(community: &Community, user: Uuid) -> Result<(), Error> {
    if community.admin_id == Some(user) {
        Ok(())
    } else {
        Err(NOT_ADMIN)
    }
}

/// Adds a line to the chat. `detail` is the new name for a `name` notice, and otherwise unused.
pub(crate) async fn note(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    actor: Uuid,
    notice: &str,
    about: Option<Uuid>,
    detail: Option<&str>,
) -> Result<(), Error> {
    let sequence: i64 = sqlx::query_scalar(
        "UPDATE conversations SET last_sequence=last_sequence+1 WHERE id=$1 RETURNING last_sequence",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO messages(conversation_id,sender_id,client_id,body,sequence,notice,about_id)
         VALUES($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(id)
    .bind(actor)
    .bind(format!("notice-{}", Uuid::new_v4()))
    .bind(detail.unwrap_or(notice))
    .bind(sequence)
    .bind(notice)
    .bind(about)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Commits and tells the members, and anyone who has just stopped being one.
async fn finish(
    state: &AppState,
    mut tx: Transaction<'_, Postgres>,
    id: Uuid,
    actor: Uuid,
    gone: Option<Uuid>,
) -> Done {
    let mut recipients = members(&mut tx, id).await?;
    recipients.extend(gone);
    tx.commit().await?;
    Event::updated(state, &recipients, id, actor);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Change {
    name: Option<String>,
    about: Option<String>,
    photo_id: Option<Uuid>,
    /// How long from now until it ends; 0 takes the end date away.
    lasts_hours: Option<i64>,
}

pub(crate) async fn edit(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
    body: Body<Change>,
) -> Done {
    let id = parse(&id)?;
    let Json(change) = body.map_err(|_| INVALID)?;
    let name = change.name.as_deref().map(str::trim);
    let about = change.about.as_deref().map(str::trim);
    let lasts = change.lasts_hours;
    if name.is_none() && about.is_none() && change.photo_id.is_none() && lasts.is_none()
        || lasts.is_some_and(|hours| !(0..=crate::circles::MOST_HOURS).contains(&hours))
        || name.is_some_and(|name| !crate::social::valid_name(name))
        || about.is_some_and(|about| about.chars().count() > 200 || about.contains('\0'))
    {
        return Err(INVALID);
    }
    let mut tx = state.database.begin().await?;
    let community = locked(&mut tx, id, user).await?;
    admin(&community, user)?;
    if let Some(photo) = change.photo_id {
        let owned: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM media WHERE id=$1 AND owner_id=$2)")
                .bind(photo)
                .bind(user)
                .fetch_one(&mut *tx)
                .await?;
        if !owned {
            return Err(INVALID);
        }
    }
    let name = name.filter(|name| *name != community.title);
    let about = about.filter(|about| *about != community.about);
    let photo = change
        .photo_id
        .filter(|photo| Some(*photo) != community.photo_id);
    sqlx::query(
        "UPDATE conversations SET title=coalesce($2,title),about=coalesce($3,about),
         photo_id=coalesce($4,photo_id) WHERE id=$1",
    )
    .bind(id)
    .bind(name)
    .bind(about)
    .bind(photo)
    .execute(&mut *tx)
    .await?;
    if let Some(hours) = lasts {
        sqlx::query(
            "UPDATE conversations SET ends_at=now()+nullif($2,0)*interval '1 hour' WHERE id=$1",
        )
        .bind(id)
        .bind(hours as i32)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM memories WHERE id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        note(&mut tx, id, user, "ends", None, None).await?;
    }
    if let Some(name) = name {
        note(&mut tx, id, user, "name", None, Some(name)).await?;
    }
    if about.is_some() {
        note(&mut tx, id, user, "about", None, None).await?;
    }
    if photo.is_some() {
        note(&mut tx, id, user, "photo", None, None).await?;
    }
    finish(&state, tx, id, user, None).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Added {
    member_ids: Vec<Uuid>,
}

/// Adds people from the admin's contacts. They see what is said from then on.
pub(crate) async fn add(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
    body: Body<Added>,
) -> Done {
    let id = parse(&id)?;
    let mut ids = body.map_err(|_| INVALID)?.0.member_ids;
    ids.sort_unstable();
    ids.dedup();
    ids.retain(|other| *other != user);
    if !(1..MOST_MEMBERS as usize).contains(&ids.len()) {
        return Err(INVALID);
    }
    let mut tx = state.database.begin().await?;
    let community = locked(&mut tx, id, user).await?;
    admin(&community, user)?;
    if community.ended {
        return Err(crate::circles::ENDED);
    }
    let contacts: i64 =
        sqlx::query_scalar("SELECT count(*) FROM contacts WHERE owner_id=$1 AND user_id=ANY($2)")
            .bind(user)
            .bind(&ids)
            .fetch_one(&mut *tx)
            .await?;
    if contacts != ids.len() as i64 {
        return Err(Error(
            StatusCode::FORBIDDEN,
            "contact_required",
            "Choose people from your contacts.",
        ));
    }
    // Someone on either side of a block is left out, without saying so.
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT other FROM unnest($2::uuid[]) AS other WHERE NOT blocked_between($1,other)",
    )
    .bind(user)
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    for other in ids {
        let joined = sqlx::query(
            "INSERT INTO conversation_members(conversation_id,user_id,delivered,last_read,cleared)
             VALUES($1,$2,$3,$3,$3)
             ON CONFLICT(conversation_id,user_id) DO UPDATE SET left_at=NULL,removed=false,joined_at=now(),
               delivered=$3,last_read=$3,cleared=$3,hidden_at=NULL
             WHERE conversation_members.left_at IS NOT NULL",
        )
        .bind(id)
        .bind(other)
        .bind(community.last_sequence)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if joined == 1 {
            note(&mut tx, id, user, "added", Some(other), None).await?;
        }
    }
    if members(&mut tx, id).await?.len() as i64 > MOST_MEMBERS {
        return Err(Error(
            StatusCode::CONFLICT,
            "community_full",
            "This community is full.",
        ));
    }
    finish(&state, tx, id, user, None).await
}

/// Leaves, or as admin removes someone else. An admin who leaves passes the role on, and a
/// community nobody is left in is deleted.
pub(crate) async fn remove(
    State(state): State<AppState>,
    Account(user): Account,
    Path((id, target)): Path<(String, String)>,
) -> Done {
    let id = parse(&id)?;
    let target = parse(&target)?;
    let mut tx = state.database.begin().await?;
    let community = locked(&mut tx, id, user).await?;
    if target != user {
        admin(&community, user)?;
    }
    if take_out(&mut tx, id, community.admin_id, user, target).await? {
        tx.commit().await?;
        Event::updated(&state, &[target], id, user);
        return Ok(StatusCode::NO_CONTENT);
    }
    finish(&state, tx, id, user, Some(target)).await
}

/// Leaves on behalf of an account being deleted.
pub(crate) async fn depart(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    user: Uuid,
) -> Result<(), Error> {
    let community = locked(tx, id, user).await?;
    take_out(tx, id, community.admin_id, user, user).await?;
    Ok(())
}

/// Takes `target` out of a community `actor` holds. True when that left nobody and deleted it.
async fn take_out(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    admin_id: Option<Uuid>,
    actor: Uuid,
    target: Uuid,
) -> Result<bool, Error> {
    let gone = sqlx::query(
        "UPDATE conversation_members SET left_at=now(), removed=$3
         WHERE conversation_id=$1 AND user_id=$2 AND left_at IS NULL",
    )
    .bind(id)
    .bind(target)
    .bind(target != actor)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if gone == 0 {
        return Err(NOT_A_MEMBER);
    }
    let heir: Option<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM conversation_members WHERE conversation_id=$1 AND left_at IS NULL
         ORDER BY joined_at,user_id LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(heir) = heir else {
        sqlx::query("DELETE FROM conversations WHERE id=$1")
            .bind(id)
            .execute(&mut **tx)
            .await?;
        return Ok(true);
    };
    if target == actor {
        note(tx, id, actor, "left", None, None).await?;
    } else {
        note(tx, id, actor, "removed", Some(target), None).await?;
    }
    if admin_id == Some(target) {
        sqlx::query("UPDATE conversations SET admin_id=$2 WHERE id=$1")
            .bind(id)
            .bind(heir)
            .execute(&mut **tx)
            .await?;
        note(tx, id, actor, "admin", Some(heir), None).await?;
    }
    Ok(false)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Heir {
    user_id: Uuid,
}

pub(crate) async fn hand_over(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
    body: Body<Heir>,
) -> Done {
    let id = parse(&id)?;
    let heir = body.map_err(|_| INVALID)?.0.user_id;
    let mut tx = state.database.begin().await?;
    let community = locked(&mut tx, id, user).await?;
    admin(&community, user)?;
    if heir == user || !members(&mut tx, id).await?.contains(&heir) {
        return Err(NOT_A_MEMBER);
    }
    sqlx::query("UPDATE conversations SET admin_id=$2 WHERE id=$1")
        .bind(id)
        .bind(heir)
        .execute(&mut *tx)
        .await?;
    note(&mut tx, id, user, "admin", Some(heir), None).await?;
    finish(&state, tx, id, user, None).await
}
