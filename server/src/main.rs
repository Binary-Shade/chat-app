mod auth;
mod circles;
mod community;
mod connect;
mod conversations;
mod keepsakes;
mod media;
mod memories;
mod push;
mod reactions;
mod safety;
mod social;
mod socket;
use axum::{Json, Router, http::StatusCode, routing::get};
use axum::{
    extract::{MatchedPath, Request, State},
    middleware::{self, Next},
    response::Response,
};
use serde::Serialize;
use serde_json::json;
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;

#[derive(Clone)]
struct AppState {
    database: PgPool,
    nearby: connect::Nearby,
    presence: socket::Presence,
    events: tokio::sync::broadcast::Sender<socket::Event>,
    workers: std::sync::Arc<tokio::sync::Semaphore>,
    dummy: std::sync::Arc<String>,
    push: push::Push,
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if let Err(error) = dotenvy::from_path(".env") {
        if !error.not_found() {
            return Err(error.into());
        }
    }
    let database_url =
        std::env::var("DATABASE_URL").map_err(|_| "DATABASE_URL must be set, see .env.example")?;
    let database = PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(5))
        .connect_lazy(&database_url)?;

    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => {}
        [command] if command == "migrate" => {
            sqlx::migrate!("./migrations").run(&database).await?;
            println!("Kuddu Chat migrations applied");
            return Ok(());
        }
        [command] if command == "reports" => {
            safety::print_reports(&database).await?;
            return Ok(());
        }
        _ => return Err("usage: kuddu-server [migrate|reports]".into()),
    }
    let address: SocketAddr = std::env::var("KUDDU_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8787".to_owned())
        .parse()?;
    // Behind our own HTTPS proxy (deploy/) the server is reachable only through it.
    let proxied = std::env::var_os("KUDDU_BEHIND_PROXY").is_some();
    if !proxied && !address.ip().is_loopback() && address.ip().to_string() != "192.168.1.2" {
        return Err("KUDDU_BIND requires loopback or 192.168.1.2".into());
    }

    let state = AppState {
        database,
        nearby: Default::default(),
        presence: Default::default(),
        push: push::Push::from_env()?,
        events: tokio::sync::broadcast::channel(256).0,
        workers: std::sync::Arc::new(tokio::sync::Semaphore::new(4)),
        dummy: std::sync::Arc::new(
            auth::hash_password("unused").map_err(|_| "Argon2 unavailable")?,
        ),
    };
    keepsakes::keep_purging(state.clone());
    let app = Router::new()
        .merge(auth::routes())
        .merge(circles::routes())
        .merge(conversations::routes())
        .merge(keepsakes::routes())
        .merge(media::routes())
        .merge(memories::routes())
        .merge(push::routes())
        .merge(reactions::routes())
        .merge(safety::routes())
        .merge(socket::routes())
        .merge(social::routes())
        .merge(connect::routes())
        .route("/health", get(health))
        .route("/ready", get(ready))
        .layer(middleware::from_fn(log_request))
        .with_state(state);
    let listener = TcpListener::bind(address).await?;
    println!("Kuddu Chat API listening on {}", listener.local_addr()?);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok" })
}

async fn log_request(request: Request, next: Next) -> Response {
    let start = Instant::now();
    let method = request.method().clone();
    let route = request.extensions().get::<MatchedPath>().cloned();
    let response = next.run(request).await;
    println!(
        "{}",
        json!({
            "method": method.as_str(),
            "route": route.as_ref().map(MatchedPath::as_str),
            "status": response.status().as_u16(),
            "elapsed_ms": start.elapsed().as_millis()
        })
    );
    response
}

async fn ready(State(state): State<AppState>) -> Response {
    use axum::response::IntoResponse;
    let check = sqlx::query("SELECT 1").execute(&state.database);
    match tokio::time::timeout(Duration::from_secs(2), check).await {
        Ok(Ok(_)) => Json(HealthResponse { status: "ready" }).into_response(),
        _ => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "database_unavailable",
                "message": "Database unavailable. Retry shortly."
            })),
        )
            .into_response(),
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install termination handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
