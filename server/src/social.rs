use crate::{
    AppState,
    auth::{Account, Error, User},
    socket::Event,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{delete, get},
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/contacts", get(contacts).post(add))
        .route("/v1/contacts/{id}", delete(remove))
        .route("/v1/stories", get(stories))
        .route("/v1/me/story", get(mine).put(publish).delete(unpublish))
        .layer(DefaultBodyLimit::max(16384))
}

pub type Body<T> = Result<Json<T>, JsonRejection>;
pub type Reply = Result<Json<Value>, Error>;
pub const INVALID: Error = Error(
    StatusCode::BAD_REQUEST,
    "invalid_input",
    "Check the request fields.",
);
pub const MISSING: Error = Error(StatusCode::NOT_FOUND, "not_found", "No matching record.");

fn picture(key: &str) -> bool {
    matches!(key, "luffy" | "saitama" | "uzumaki" | "oggy" | "baiju")
}
fn media_avatar(key: &str) -> bool {
    key.strip_prefix("m-")
        .is_some_and(|id| Uuid::parse_str(id).is_ok())
}
pub fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.trim().chars().count() <= 40 && !name.contains('\0')
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    name: Option<String>,
    avatar_key: Option<String>,
    notifications_enabled: Option<bool>,
}

pub async fn edit(
    State(state): State<AppState>,
    Account(user): Account,
    body: Body<Profile>,
) -> Result<Json<User>, Error> {
    let Json(input) = body.map_err(|_| INVALID)?;
    if input.name.as_deref().is_some_and(|s| !valid_name(s))
        || input
            .avatar_key
            .as_deref()
            .is_some_and(|s| !picture(s) && !media_avatar(s))
        || (input.name.is_none()
            && input.avatar_key.is_none()
            && input.notifications_enabled.is_none())
    {
        return Err(INVALID);
    }
    if let Some(key) = input
        .avatar_key
        .as_deref()
        .filter(|key| key.starts_with("m-"))
    {
        let media_id = Uuid::parse_str(&key[2..]).map_err(|_| INVALID)?;
        let owned: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM media WHERE id=$1 AND owner_id=$2)")
                .bind(media_id)
                .bind(user)
                .fetch_one(&state.database)
                .await?;
        if !owned {
            return Err(INVALID);
        }
    }
    let profile=sqlx::query_as(
        "UPDATE users SET display_name=coalesce($2,display_name),avatar_key=coalesce($3,avatar_key),
         notifications_enabled=coalesce($4,notifications_enabled),updated_at=now() WHERE id=$1
         RETURNING id,email,display_name AS name,avatar_key,notifications_enabled"
    )
    .bind(user)
        .bind(input.name.as_deref().map(str::trim))
        .bind(input.avatar_key)
     .bind(input.notifications_enabled)
        .fetch_one(&state.database).await?;
    Ok(Json(profile))
}

#[derive(Deserialize)]
struct Contact {
    email: String,
    name: String,
}

async fn contacts(State(state): State<AppState>, Account(user): Account) -> Reply {
    let rows:Vec<Value>=sqlx::query_scalar(
        "SELECT jsonb_build_object('id',u.id,'name',c.name,'email',u.email,'avatar_key',u.avatar_key)
         FROM contacts c JOIN users u ON u.id=c.user_id WHERE owner_id=$1 ORDER BY lower(c.name),u.id"
    )
    .bind(user)
        .fetch_all(&state.database).await?;
    Ok(Json(json!({"contacts":rows})))
}

async fn add(State(state): State<AppState>, Account(user): Account, body: Body<Contact>) -> Reply {
    let Json(contact) = body.map_err(|_| INVALID)?;
    let email = contact.email.trim().to_lowercase();
    if !valid_name(&contact.name) || email.contains('\0') || email.chars().count() > 80 {
        return Err(INVALID);
    }
    let row=sqlx::query_scalar(
        "WITH saved AS (
           INSERT INTO contacts(owner_id,user_id,name)
           SELECT $1,id,$3 FROM users WHERE email=$2 AND id<>$1
           ON CONFLICT(owner_id,user_id) DO UPDATE SET name=excluded.name RETURNING user_id,name
         ) SELECT jsonb_build_object('id',u.id,'name',s.name,'email',u.email,'avatar_key',u.avatar_key)
           FROM saved s JOIN users u ON s.user_id=u.id"
    )
    .bind(user)
        .bind(email)
        .bind(contact.name.trim())
        .fetch_optional(&state.database).await?
    .ok_or(Error(StatusCode::NOT_FOUND,"unknown_email","No other account uses that email."))?;
    Ok(Json(row))
}

async fn remove(
    State(state): State<AppState>,
    Account(user): Account,
    Path(id): Path<String>,
) -> Result<StatusCode, Error> {
    sqlx::query("DELETE FROM contacts WHERE owner_id=$1 AND user_id=$2")
        .bind(user)
        .bind(Uuid::parse_str(&id).map_err(|_| INVALID)?)
        .execute(&state.database)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Story {
    Picture {
        picture_key: String,
    },
    Text {
        text: String,
        tone: i32,
    },
    /// An uploaded photo, with a caption or none.
    Photo {
        media_id: Uuid,
        #[serde(default)]
        caption: String,
    },
}

/// Tells mutual contacts, who see my stories, to read them again.
async fn story_changed(state: &AppState, user: Uuid) {
    let watching: Result<Vec<Uuid>, _> = sqlx::query_scalar(
        "SELECT mine.user_id FROM contacts mine
         JOIN contacts theirs ON theirs.owner_id=mine.user_id AND theirs.user_id=mine.owner_id
         WHERE mine.owner_id=$1",
    )
    .bind(user)
    .fetch_all(&state.database)
    .await;
    // A missed event only delays the story until the next read.
    if let Ok(watching) = watching {
        Event::publish(
            state,
            &watching,
            Uuid::nil(),
            user,
            "story.changed",
            json!({}),
        );
    }
}

async fn publish(
    State(state): State<AppState>,
    Account(user): Account,
    body: Body<Story>,
) -> Reply {
    let (kind, key, text, tone, media) = match body.map_err(|_| INVALID)?.0 {
        Story::Picture { picture_key } if picture(&picture_key) => {
            ("picture", Some(picture_key), None, None, None)
        }
        Story::Photo { media_id, caption }
            if !caption.contains('\0') && caption.trim().chars().count() <= 200 =>
        {
            let owned: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM media WHERE id=$1 AND owner_id=$2)",
            )
            .bind(media_id)
            .bind(user)
            .fetch_one(&state.database)
            .await?;
            if !owned {
                return Err(INVALID);
            }
            let caption = Some(caption.trim().to_owned()).filter(|c| !c.is_empty());
            ("photo", None, caption, None, Some(media_id))
        }
        Story::Text { text, tone }
            if !text.trim().is_empty()
                && !text.contains('\0')
                && text.chars().count() <= 1000
                && (1..=3).contains(&tone) =>
        {
            ("text", None, Some(text), Some(tone), None)
        }
        _ => return Err(INVALID),
    };
    let mut tx = state.database.begin().await?;
    sqlx::query(
        "INSERT INTO stories(owner_id,kind,picture_key,body,tone,media_id) VALUES($1,$2,$3,$4,$5,$6)
         ON CONFLICT(owner_id) DO UPDATE SET kind=excluded.kind,picture_key=excluded.picture_key,
         body=excluded.body,tone=excluded.tone,media_id=excluded.media_id,created_at=excluded.created_at,expires_at=excluded.expires_at"
    )
    .bind(user)
        .bind(kind)
        .bind(key)
        .bind(text)
        .bind(tone)
        .bind(media)
        .execute(&mut *tx).await?;
    let row = sqlx::query_scalar("SELECT to_jsonb(s) FROM story_details s WHERE owner_id=$1")
        .bind(user)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    story_changed(&state, user).await;
    Ok(Json(row))
}

async fn mine(State(state): State<AppState>, Account(user): Account) -> Reply {
    let row = sqlx::query_scalar("SELECT to_jsonb(s) FROM story_details s WHERE owner_id=$1")
        .bind(user)
        .fetch_optional(&state.database)
        .await?
        .ok_or(MISSING)?;
    Ok(Json(row))
}

async fn stories(State(state): State<AppState>, Account(user): Account) -> Reply {
    let rows: Vec<Value> = sqlx::query_scalar(
        "SELECT to_jsonb(s) || jsonb_build_object('name', mine.name) FROM story_details s
         JOIN contacts mine ON mine.owner_id=$1 AND mine.user_id=s.owner_id
         JOIN contacts theirs ON theirs.owner_id=s.owner_id AND theirs.user_id=$1
         WHERE NOT blocked_between($1,s.owner_id)
         ORDER BY s.created_at DESC,s.owner_id",
    )
    .bind(user)
    .fetch_all(&state.database)
    .await?;
    Ok(Json(json!({"stories":rows})))
}

async fn unpublish(
    State(state): State<AppState>,
    Account(user): Account,
) -> Result<StatusCode, Error> {
    sqlx::query("DELETE FROM stories WHERE owner_id=$1")
        .bind(user)
        .execute(&state.database)
        .await?;
    story_changed(&state, user).await;
    Ok(StatusCode::NO_CONTENT)
}
