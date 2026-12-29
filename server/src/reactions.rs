//! The reactions on offer: the pictures in `reactions/`, read on every request so that a new
//! one needs no restart. `list.json` there names and orders them; other PNG files follow.
use crate::{AppState, auth::Error};
use axum::{
    Json, Router,
    extract::Path,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, time::UNIX_EPOCH};

const MISSING: Error = Error(StatusCode::NOT_FOUND, "not_found", "No such reaction.");
/// The most the app holds.
const MOST: usize = 64;

#[derive(Deserialize)]
struct Choice {
    emoji: String,
    #[serde(default)]
    file: Option<String>,
    #[serde(default = "offered")]
    offered: bool,
}

fn offered() -> bool {
    true
}

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("reactions")
}

/// A name usable in a URL and short enough to store.
fn plain(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn catalog() -> Vec<Choice> {
    let mut choices: Vec<Choice> = std::fs::read(folder().join("list.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut added: Vec<String> = std::fs::read_dir(folder())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|file| file.strip_suffix(".png").is_some_and(plain))
        .filter(|file| {
            !choices
                .iter()
                .any(|c| c.file.as_deref() == Some(file.as_str()))
        })
        .collect();
    added.sort();
    choices.extend(added.into_iter().map(|file| Choice {
        emoji: file.trim_end_matches(".png").to_owned(),
        file: Some(file),
        offered: true,
    }));
    choices.truncate(MOST);
    choices
}

/// Whether a message may take this reaction.
pub fn accepts(emoji: &str) -> bool {
    catalog().iter().any(|c| c.emoji == emoji)
}

/// The URL changes with the file, so a phone may keep a picture for good.
fn url(file: &str) -> Option<String> {
    let changed = std::fs::metadata(folder().join(file))
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(format!("/v1/reactions/{file}?v={changed}"))
}

async fn list() -> Json<Value> {
    let reactions: Vec<Value> = catalog()
        .into_iter()
        .map(|c| {
            let url = c.file.as_deref().and_then(url);
            json!({"emoji": c.emoji, "offered": c.offered && url.is_some(), "url": url})
        })
        .collect();
    Json(json!({ "reactions": reactions }))
}

async fn picture(Path(name): Path<String>) -> Result<Response, Error> {
    // Only a catalog entry is read, so the name cannot reach outside the folder.
    let file = catalog()
        .into_iter()
        .filter_map(|c| c.file)
        .find(|file| *file == name)
        .ok_or(MISSING)?;
    let bytes = std::fs::read(folder().join(file)).map_err(|_| MISSING)?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        bytes,
    )
        .into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/reactions", get(list))
        .route("/v1/reactions/{name}", get(picture))
}
