//! Letting people into a community: by its code, which a QR picture and a link carry, or by an
//! invitation from tapping the admin's phone. A community may also end, after which it is read only.

use crate::{
    AppState,
    auth::{Account, Error},
    community::{MOST_MEMBERS, note},
    conversations::members,
    socket::Event,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use qrcode::{Color, QrCode};
use rand::{Rng, rngs::OsRng};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Postgres, Transaction};
use std::path::PathBuf;
use uuid::Uuid;

/// No `0`, `O`, `1`, `I` or `L`, which are mistaken for each other when typed.
const LETTERS: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const LENGTH: usize = 8;
/// The longest a community can be set to last: thirty days.
pub const MOST_HOURS: i64 = 720;

const NOT_ADMIN: Error = Error(
    StatusCode::FORBIDDEN,
    "not_admin",
    "Only the admin can do that.",
);
const NO_SUCH_CODE: Error = Error(
    StatusCode::NOT_FOUND,
    "unknown_code",
    "That code does not open any community.",
);
pub const ENDED: Error = Error(
    StatusCode::FORBIDDEN,
    "community_ended",
    "This community has ended.",
);
const REMOVED: Error = Error(
    StatusCode::FORBIDDEN,
    "removed",
    "The admin removed you. Ask them to add you again.",
);
const FULL: Error = Error(
    StatusCode::CONFLICT,
    "community_full",
    "This community is full.",
);
const INVALID: Error = Error(
    StatusCode::BAD_REQUEST,
    "invalid_input",
    "Check the request fields.",
);

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/conversations/{id}/invite", get(invite))
        .route("/v1/conversations/{id}/invite/reset", post(reset))
        .route("/v1/join", post(join))
        .route("/j/{code}", get(page))
        .route(APK_ROUTE, get(apk))
        .layer(DefaultBodyLimit::max(4096))
}

fn code() -> String {
    (0..LENGTH)
        .map(|_| char::from(LETTERS[OsRng.gen_range(0..LETTERS.len())]))
        .collect()
}

/// The code in what someone typed or pasted: the code itself, or a link ending in it.
fn read_code(typed: &str) -> Option<String> {
    let last = typed.trim().trim_end_matches('/').rsplit('/').next()?;
    let code: String = last
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (code.len() == LENGTH && code.bytes().all(|b| LETTERS.contains(&b))).then_some(code)
}

/// A QR picture of `text`, as an SVG path on a grid of 1000 with a quiet margin around it: the
/// app cannot set a drawing's size to suit the code.
fn picture(text: &str) -> Option<String> {
    let qr = QrCode::new(text).ok()?;
    let size = qr.width();
    let cells = qr.to_colors();
    let side = 1000 / (size + 4);
    let margin = (1000 - side * size) / 2;
    let mut path = String::new();
    for (y, row) in cells.chunks(size).enumerate() {
        let mut x = 0;
        while x < size {
            let run = row[x..].iter().take_while(|c| **c == Color::Dark).count();
            if run > 0 {
                let (left, top, wide) = (margin + x * side, margin + y * side, run * side);
                path.push_str(&format!("M{left} {top}h{wide}v{side}h-{wide}z"));
            }
            x += run.max(1);
        }
    }
    Some(path)
}

async fn shown(
    state: &AppState,
    headers: &HeaderMap,
    user: Uuid,
    id: &str,
    fresh: bool,
) -> Result<Json<Value>, Error> {
    let id = Uuid::parse_str(id).map_err(|_| INVALID)?;
    let proposed = code();
    let kept: String = sqlx::query_scalar(
        "UPDATE conversations SET invite_code=CASE WHEN $4 THEN $3 ELSE coalesce(invite_code,$3) END
         WHERE id=$1 AND kind='group' AND admin_id=$2 RETURNING invite_code",
    )
    .bind(id)
    .bind(user)
    .bind(proposed)
    .bind(fresh)
    .fetch_optional(&state.database)
    .await?
    .ok_or(NOT_ADMIN)?;
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .ok_or(INVALID)?;
    let scheme = if std::env::var_os("KUDDU_BEHIND_PROXY").is_some() {
        "https"
    } else {
        "http"
    };
    let link = format!("{scheme}://{host}/j/{kept}");
    let qr = picture(&link).ok_or(INVALID)?;
    Ok(Json(json!({"code": kept, "link": link, "qr": qr})))
}

async fn invite(
    State(state): State<AppState>,
    Account(user): Account,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, Error> {
    shown(&state, &headers, user, &id, false).await
}

/// A new code, so that the old one opens nothing.
async fn reset(
    State(state): State<AppState>,
    Account(user): Account,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, Error> {
    shown(&state, &headers, user, &id, true).await
}

/// Puts someone who asked to be in, or agreed to, into the community. False if they already were.
/// `invited` is set when the admin is there to let them in, which undoes an earlier removal.
pub async fn admit(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    user: Uuid,
    invited: bool,
) -> Result<bool, Error> {
    let (last_sequence, ended, admin): (i64, bool, Option<Uuid>) = sqlx::query_as(
        "SELECT last_sequence, coalesce(ends_at<=now(),false), admin_id
         FROM conversations WHERE id=$1 AND kind='group' FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(NO_SUCH_CODE)?;
    let before: Option<(bool, bool)> = sqlx::query_as(
        "SELECT left_at IS NULL, removed FROM conversation_members
         WHERE conversation_id=$1 AND user_id=$2",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut **tx)
    .await?;
    if matches!(before, Some((true, _))) {
        return Ok(false);
    }
    if ended {
        return Err(ENDED);
    }
    if !invited && matches!(before, Some((_, true))) {
        return Err(REMOVED);
    }
    // A block between the two is answered as a code that opens nothing.
    let barred: bool = sqlx::query_scalar("SELECT coalesce(blocked_between($1,$2),false)")
        .bind(user)
        .bind(admin)
        .fetch_one(&mut **tx)
        .await?;
    if barred {
        return Err(NO_SUCH_CODE);
    }
    sqlx::query(
        "INSERT INTO conversation_members(conversation_id,user_id,delivered,last_read,cleared)
         VALUES($1,$2,$3,$3,$3)
         ON CONFLICT(conversation_id,user_id) DO UPDATE SET left_at=NULL,removed=false,
           joined_at=now(),delivered=$3,last_read=$3,cleared=$3,hidden_at=NULL",
    )
    .bind(id)
    .bind(user)
    .bind(last_sequence)
    .execute(&mut **tx)
    .await?;
    note(tx, id, user, "joined", None, None).await?;
    if members(tx, id).await?.len() as i64 > MOST_MEMBERS {
        return Err(FULL);
    }
    Ok(true)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Code {
    code: String,
}

async fn join(
    State(state): State<AppState>,
    Account(user): Account,
    body: Result<Json<Code>, JsonRejection>,
) -> Result<Json<Value>, Error> {
    let typed = body.map_err(|_| INVALID)?.0.code;
    crate::auth::attempt(&state, &format!("join:{user}"), 10).await?;
    let code = read_code(&typed).ok_or(NO_SUCH_CODE)?;
    let mut tx = state.database.begin().await?;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM conversations WHERE invite_code=$1")
        .bind(code)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(NO_SUCH_CODE)?;
    let joined = admit(&mut tx, id, user, false).await?;
    let recipients = members(&mut tx, id).await?;
    tx.commit().await?;
    if joined {
        Event::updated(&state, &recipients, id, user);
    }
    Ok(Json(json!({ "conversation_id": id })))
}

const APK_ROUTE: &str = "/get/kuddu-chat.apk";

/// The Android app that this server offers to people who were invited, if `KUDDU_APK` names one.
fn apk_file() -> Option<PathBuf> {
    std::env::var_os("KUDDU_APK")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

/// `code` has been through [`read_code`], so it is safe to put in the page.
fn invitation(code: &str, offers_app: bool) -> String {
    let get = if offers_app {
        format!(
            "<a class=get href='{APK_ROUTE}' download>Get the app for Android</a>\
             <p class=note>Just installed it? Come back here and tap <b>Open in Kuddu Chat</b>.</p>"
        )
    } else {
        "<p class=note>Don't have it yet? Ask the person who invited you for the app.</p>"
            .to_owned()
    };
    format!(
        "<!doctype html><html lang=en><meta charset=utf-8>\
         <meta name=viewport content='width=device-width,initial-scale=1'>\
         <meta name=color-scheme content='light dark'><title>Join on Kuddu Chat</title>\
         <style>body{{font:16px/1.5 system-ui,sans-serif;text-align:center;margin:0;padding:64px 24px}}\
         main{{max-width:340px;margin:auto}}h1{{font-size:28px;margin:0 0 4px}}\
         a{{display:block;padding:14px;margin-top:14px;border-radius:28px;font-weight:600;text-decoration:none}}\
         .open{{margin-top:32px;background:CanvasText;color:Canvas}}\
         .get{{border:1.5px solid CanvasText;color:CanvasText}}\
         .note{{font-size:14px;opacity:.65}}\
         .code{{font-size:26px;font-weight:700;letter-spacing:6px;margin:0;user-select:all}}</style>\
         <main><h1>You're invited</h1><p>Join a community on Kuddu Chat.</p>\
         <a class=open href='kuddu://join/{code}'>Open in Kuddu Chat</a>{get}\
         <p class=note style='margin-top:40px'>Invite code</p><p class=code>{code}</p></main></html>"
    )
}

/// What a phone's camera opens from the QR picture. It names no community.
async fn page(Path(typed): Path<String>) -> Response {
    let Some(code) = read_code(&typed) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    Html(invitation(&code, apk_file().is_some())).into_response()
}

async fn apk() -> Response {
    let Some(path) = apk_file() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match tokio::task::spawn_blocking(move || std::fs::read(path)).await {
        Ok(Ok(bytes)) => (
            [
                (
                    header::CONTENT_TYPE,
                    "application/vnd.android.package-archive",
                ),
                (
                    header::CONTENT_DISPOSITION,
                    "attachment; filename=\"kuddu-chat.apk\"",
                ),
            ],
            bytes,
        )
            .into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_code_or_a_link() {
        let code = Some("ABCD2345".to_owned());
        assert_eq!(read_code("ABCD2345"), code);
        assert_eq!(read_code(" abcd-2345 "), code);
        assert_eq!(read_code("https://chat.example.com/j/ABCD2345/"), code);
        assert_eq!(read_code("ABCD234"), None);
        assert_eq!(read_code("ABCD234O"), None);
    }

    #[test]
    fn an_invitation_opens_the_app_and_offers_it_when_there_is_one() {
        let with = invitation("ABCD2345", true);
        assert!(with.contains("href='kuddu://join/ABCD2345'"));
        assert!(with.contains(APK_ROUTE));
        assert!(!invitation("ABCD2345", false).contains(APK_ROUTE));
    }

    #[test]
    fn a_picture_fits_its_grid() {
        let path = picture("http://192.168.1.2:8787/j/ABCD2345").unwrap();
        // It starts inside the margin, and stays small enough to send.
        let corner = path[1..].split(' ').next().unwrap();
        assert!(corner.parse::<usize>().unwrap() >= 40 && path.len() < 30_000);
    }
}
