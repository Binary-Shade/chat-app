use crate::{
    AppState,
    auth::{Account, Error},
};
use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    extract::{Path, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, Limits};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const MAX_BYTES: usize = 15_000_000;
const INVALID: Error = Error(
    StatusCode::UNSUPPORTED_MEDIA_TYPE,
    "unsupported_image",
    "Choose a JPEG, PNG or WebP image.",
);
const FAILED: Error = Error(
    StatusCode::SERVICE_UNAVAILABLE,
    "unavailable",
    "Photo processing failed. Try again.",
);

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/media",
            post(upload).layer(middleware::from_fn(limit_body)),
        )
        .route("/v1/media/{id}", get(download))
}

async fn limit_body(request: Request, next: Next) -> Response {
    let (parts, body) = request.into_parts();
    let bytes = match to_bytes(body, MAX_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return Error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                "Choose a photo under 15 MB.",
            )
            .into_response();
        }
    };
    next.run(Request::from_parts(parts, Body::from(bytes)))
        .await
}

async fn upload(
    State(state): State<AppState>,
    Account(owner): Account,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<axum::Json<Value>, Error> {
    if bytes.len() > MAX_BYTES {
        return Err(Error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "Choose a photo under 15 MB.",
        ));
    }
    let format = match headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
    {
        Some("image/jpeg") => ImageFormat::Jpeg,
        Some("image/png") => ImageFormat::Png,
        Some("image/webp") => ImageFormat::WebP,
        _ => return Err(INVALID),
    };
    let hash = Sha256::digest(&bytes).to_vec();
    let input = bytes.to_vec();
    let (width, height, data) = tokio::task::spawn_blocking(move || -> Result<_, Error> {
        let mut limits = Limits::default();
        limits.max_image_width = Some(30_000);
        limits.max_image_height = Some(30_000);
        limits.max_alloc = Some(256 * 1024 * 1024);
        let mut reader = image::ImageReader::with_format(std::io::Cursor::new(input), format);
        reader.limits(limits);
        let mut decoder = reader.into_decoder().map_err(|_| INVALID)?;
        let orientation = decoder.orientation().map_err(|_| INVALID)?;
        let mut picture = DynamicImage::from_decoder(decoder).map_err(|_| INVALID)?;
        picture.apply_orientation(orientation);
        if picture.width() == 0 || picture.height() == 0 {
            return Err(INVALID);
        }
        let picture = picture
            .resize(1600, 1600, image::imageops::FilterType::Lanczos3)
            .to_rgb8();
        let (width, height) = picture.dimensions();
        let mut data = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 85)
            .write_image(
                picture.as_raw(),
                width,
                height,
                image::ExtendedColorType::Rgb8,
            )
            .map_err(|_| FAILED)?;
        Ok((width as i32, height as i32, data))
    })
    .await
    .map_err(|_| FAILED)??;

    let stored = sqlx::query_as::<_, (Uuid, i32, i32)>(
        "INSERT INTO media(id,owner_id,width,height,sha256,byte_length,data)
         VALUES($1,$2,$3,$4,$5,$6,$7)
         ON CONFLICT(owner_id,sha256) DO UPDATE SET sha256=excluded.sha256
         RETURNING id,width,height",
    )
    .bind(Uuid::new_v4())
    .bind(owner)
    .bind(width)
    .bind(height)
    .bind(hash)
    .bind(data.len() as i32)
    .bind(data)
    .fetch_one(&state.database)
    .await
    .map_err(|_| FAILED)?;
    Ok(axum::Json(
        json!({"id": stored.0, "width": stored.1, "height": stored.2}),
    ))
}

async fn download(
    State(state): State<AppState>,
    Path(raw): Path<String>,
) -> Result<Response, Error> {
    let id = Uuid::parse_str(&raw)
        .map_err(|_| Error(StatusCode::NOT_FOUND, "not_found", "Photo unavailable."))?;
    let (data, tag): (Vec<u8>, String) =
        sqlx::query_as("SELECT data, id::text FROM media WHERE id=$1")
            .bind(id)
            .fetch_optional(&state.database)
            .await
            .map_err(|_| FAILED)?
            .ok_or(Error(
                StatusCode::NOT_FOUND,
                "not_found",
                "Photo unavailable.",
            ))?;
    let mut response = data.into_response();
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    response.headers_mut().insert(
        header::ETAG,
        HeaderValue::from_str(&format!("\"{tag}\"")).map_err(|_| FAILED)?,
    );
    Ok(response)
}
