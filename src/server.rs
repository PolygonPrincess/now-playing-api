use crate::media::{ArtworkCache, CachedArt, DetectedPlayer, TrackHistory, TrackInfo};
use axum::{
    body::Body,
    extract::{Path, Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::get,
    Json, Router,
};
use serde_json::json;
use std::convert::Infallible;
use std::path::Path as FsPath;
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio_stream::wrappers::{errors::BroadcastStreamRecvError, BroadcastStream, ReceiverStream};
use tokio_stream::StreamExt;
use tokio_util::sync::CancellationToken;
use tower_http::cors::CorsLayer;

const OVERLAY_HTML: &str = include_str!("../examples/overlay.html");
const PLAY_SVG: &str = include_str!("../examples/play.svg");
const MAX_ART_FILE_BYTES: u64 = 10 * 1024 * 1024;
pub const EVENTS_CHANNEL_CAPACITY: usize = 32;

#[derive(Clone)]
pub struct AppState {
    pub track: Arc<RwLock<TrackInfo>>,
    pub art_cache: Arc<ArtworkCache>,
    pub detected_players: Arc<RwLock<Vec<DetectedPlayer>>>,
    pub history: Arc<RwLock<TrackHistory>>,
    pub events_tx: tokio::sync::broadcast::Sender<TrackInfo>,
    pub shutdown: CancellationToken,
}

impl AppState {
    pub fn with_shutdown(&self, shutdown: CancellationToken) -> Self {
        let mut next = self.clone();
        next.shutdown = shutdown;
        next
    }
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(get_overlay))
        .route("/overlay", get(get_overlay))
        .route("/play.svg", get(get_play_svg))
        .route("/api/now-playing", get(get_now_playing))
        .route("/api/events", get(get_events))
        .route("/api/players", get(get_players))
        .route("/api/history", get(get_history))
        .route("/album-art/{hash}", get(get_album_art))
        .fallback(handle_not_found)
        .layer(middleware::from_fn(ensure_cors_wildcard))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

async fn get_overlay() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(OVERLAY_HTML))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn get_play_svg() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/svg+xml")
        .header(header::CACHE_CONTROL, "public, max-age=3600")
        .body(Body::from(PLAY_SVG))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn ensure_cors_wildcard(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    if !response
        .headers()
        .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN)
    {
        response.headers_mut().insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
    }
    response
}

async fn get_now_playing(State(state): State<AppState>) -> Response {
    let track = state
        .track
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    let mut response = Json(track).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    response
}

async fn get_players(State(state): State<AppState>) -> Response {
    let players = state
        .detected_players
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    let mut response = Json(players).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    response
}

async fn get_history(State(state): State<AppState>) -> Response {
    let entries = state
        .history
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .list();

    let mut response = Json(entries).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    response
}

async fn send_sse_track(
    tx: &tokio::sync::mpsc::Sender<Result<Event, Infallible>>,
    shutdown: &CancellationToken,
    track: &TrackInfo,
) -> bool {
    let Ok(payload) = serde_json::to_string(track) else {
        return true;
    };
    let event = Event::default().data(payload);
    tokio::select! {
        biased;
        _ = shutdown.cancelled() => false,
        res = tx.send(Ok(event)) => res.is_ok(),
    }
}

async fn get_events(State(state): State<AppState>) -> Response {
    // Subscribe before reading the snapshot so no update is missed in between.
    let broadcast_rx = state.events_tx.subscribe();
    let initial_track = state
        .track
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let shutdown = state.shutdown.clone();
    let track_lock = state.track.clone();

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(16);

    tokio::spawn(async move {
        if !send_sse_track(&tx, &shutdown, &initial_track).await {
            return;
        }

        let mut bstream = BroadcastStream::new(broadcast_rx);
        loop {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => break,
                _ = tx.closed() => break,
                item = bstream.next() => {
                    match item {
                        Some(Ok(track)) => {
                            if !send_sse_track(&tx, &shutdown, &track).await {
                                break;
                            }
                        }
                        Some(Err(BroadcastStreamRecvError::Lagged(_))) => {
                            let latest = track_lock
                                .read()
                                .unwrap_or_else(|e| e.into_inner())
                                .clone();
                            if !send_sse_track(&tx, &shutdown, &latest).await {
                                break;
                            }
                        }
                        None => break,
                    }
                }
            }
        }
    });

    let sse = Sse::new(ReceiverStream::new(rx)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    );

    let mut response = sse.into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache"),
    );
    response.headers_mut().insert(
        header::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    response
}

fn content_type_from_path(path: &FsPath) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

fn build_art_response(data: Vec<u8>, content_type: &str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "public, max-age=3600")
        .body(Body::from(data))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn not_found_json(message: &str) -> Response {
    (StatusCode::NOT_FOUND, Json(json!({ "error": message }))).into_response()
}

async fn serve_art_file(path: &FsPath, max_bytes: u64) -> Response {
    let Ok(meta) = tokio::fs::metadata(path).await else {
        return not_found_json("Album art not found");
    };
    if !meta.is_file() || meta.len() == 0 || meta.len() > max_bytes {
        return not_found_json("Album art not found");
    }

    let Ok(bytes) = tokio::fs::read(path).await else {
        return not_found_json("Album art not found");
    };
    if bytes.is_empty() || (bytes.len() as u64) > max_bytes {
        return not_found_json("Album art not found");
    }

    let Some(mime) = sniff_image_mime(&bytes).or_else(|| content_type_from_path(path)) else {
        return not_found_json("Album art not found");
    };
    build_art_response(bytes, mime)
}

async fn get_album_art(
    Path(hash): Path<String>,
    State(state): State<AppState>,
) -> Response {
    let Some(cached) = state.art_cache.get(&hash) else {
        return not_found_json("Album art not found");
    };

    match cached {
        CachedArt::FilePath(path) => serve_art_file(&path, MAX_ART_FILE_BYTES).await,
        CachedArt::Bytes { data, content_type } => build_art_response(data, &content_type),
    }
}

async fn handle_not_found() -> Response {
    not_found_json("Not Found")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request as HttpRequest;
    use http_body_util::BodyExt;
    use std::io::Write;
    use tower::ServiceExt;

    fn test_state() -> AppState {
        let (events_tx, _) = tokio::sync::broadcast::channel(EVENTS_CHANNEL_CAPACITY);
        AppState {
            track: Arc::new(RwLock::new(TrackInfo::stopped(1000))),
            art_cache: Arc::new(ArtworkCache::new()),
            detected_players: Arc::new(RwLock::new(Vec::new())),
            history: Arc::new(RwLock::new(TrackHistory::new())),
            events_tx,
            shutdown: CancellationToken::new(),
        }
    }

    #[tokio::test]
    async fn now_playing_returns_expected_json_and_headers() {
        let app = build_router(test_state());

        for with_origin in [false, true] {
            let mut builder = HttpRequest::builder().uri("/api/now-playing");
            if with_origin {
                builder = builder.header(header::ORIGIN, "http://localhost");
            }
            let req = builder.body(Body::empty()).unwrap();
            let resp = app.clone().oneshot(req).await.unwrap();

            assert_eq!(resp.status(), StatusCode::OK);
            assert_eq!(
                resp.headers().get(header::CONTENT_TYPE).unwrap(),
                "application/json"
            );
            assert_eq!(
                resp.headers().get(header::CACHE_CONTROL).unwrap(),
                "no-store"
            );
            let acao_values: Vec<_> = resp
                .headers()
                .get_all(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .iter()
                .collect();
            assert_eq!(acao_values.len(), 1);
            assert_eq!(acao_values[0], "*");

            let body = resp.into_body().collect().await.unwrap().to_bytes();
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["status"], "Stopped");
            assert_eq!(json["artist"], "No music playing");
            assert_eq!(json["updateInterval"], 1000);
        }
    }

    #[tokio::test]
    async fn album_art_serves_cached_file_and_bytes_and_404s_when_missing() {
        let state = test_state();

        let dir = tempfile::tempdir().unwrap();
        let png_path = dir.path().join("cover.png");
        let mut f = std::fs::File::create(&png_path).unwrap();
        f.write_all(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2])
            .unwrap();

        let file_url = state.art_cache.insert_file(png_path);
        let bytes_url = state
            .art_cache
            .insert_bytes(vec![0xFF, 0xD8, 0xFF, 0xE0], "image/jpeg".to_string());

        let app = build_router(state);

        // 1. FilePath hit
        let resp = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri(&file_url)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers().get(header::CONTENT_TYPE).unwrap(), "image/png");
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=3600"
        );

        // 2. Bytes hit
        let resp = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri(&bytes_url)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/jpeg"
        );
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], &[0xFF, 0xD8, 0xFF, 0xE0]);

        // 3. Cache miss -> 404 JSON
        let resp = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/album-art/doesnotexist")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json, json!({"error": "Album art not found"}));
    }

    #[tokio::test]
    async fn unknown_route_returns_404_json() {
        let app = build_router(test_state());
        let resp = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/does-not-exist")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json, json!({"error": "Not Found"}));
    }

    #[tokio::test]
    async fn overlay_and_play_svg_routes_serve_embedded_assets() {
        let app = build_router(test_state());

        for uri in ["/", "/overlay"] {
            let resp = app
                .clone()
                .oneshot(HttpRequest::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            assert_eq!(
                resp.headers().get(header::CONTENT_TYPE).unwrap(),
                "text/html; charset=utf-8"
            );
            let body = resp.into_body().collect().await.unwrap().to_bytes();
            let text = std::str::from_utf8(&body).unwrap();
            assert!(text.contains("<!DOCTYPE html>"));
        }

        let resp = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/play.svg")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/svg+xml"
        );
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        let text = std::str::from_utf8(&body).unwrap();
        assert!(text.contains("<svg"));
    }

    #[tokio::test]
    async fn album_art_magic_byte_sniffing_overrides_wrong_extension() {
        let state = test_state();
        let dir = tempfile::tempdir().unwrap();
        let misnamed_path = dir.path().join("cover.png");
        std::fs::write(&misnamed_path, &[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10]).unwrap();

        let url = state.art_cache.insert_file(misnamed_path);
        let app = build_router(state);

        let resp = app
            .oneshot(HttpRequest::builder().uri(&url).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/jpeg"
        );
    }

    #[tokio::test]
    async fn album_art_oversized_file_returns_404() {
        let state = test_state();
        let dir = tempfile::tempdir().unwrap();
        let huge_path = dir.path().join("huge.png");
        let file = std::fs::File::create(&huge_path).unwrap();
        file.set_len(MAX_ART_FILE_BYTES + 1).unwrap();

        let url = state.art_cache.insert_file(huge_path.clone());
        let app = build_router(state);

        let resp = app
            .oneshot(HttpRequest::builder().uri(&url).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // Also test serve_art_file with a small custom limit.
        let small_path = dir.path().join("small.png");
        std::fs::write(&small_path, &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]).unwrap();
        let limit_resp = serve_art_file(&small_path, 4).await;
        assert_eq!(limit_resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn players_and_history_endpoints_return_expected_json_and_headers() {
        let state = test_state();
        {
            let mut players = state.detected_players.write().unwrap();
            players.push(DetectedPlayer {
                name: "spotify".into(),
                id: "org.mpris.MediaPlayer2.spotify".into(),
                status: "Playing".into(),
                is_browser: false,
                ignored: false,
                allowed: true,
                active: true,
            });
        }
        {
            let mut history = state.history.write().unwrap();
            history.record(&TrackInfo {
                artist: "Daft Punk".into(),
                title: "Voyager".into(),
                album: "Discovery".into(),
                status: "Playing".into(),
                position: 12.0,
                length: 227.0,
                progress: 5.2,
                art_url: "/album-art/abc".into(),
                update_interval: 1000,
                timestamp: 1700000000,
                player: "spotify".into(),
            });
        }

        let app = build_router(state);

        let players_resp = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/players")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(players_resp.status(), StatusCode::OK);
        assert_eq!(
            players_resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert_eq!(
            players_resp
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .unwrap(),
            "*"
        );
        let players_body = players_resp.into_body().collect().await.unwrap().to_bytes();
        let players_json: serde_json::Value = serde_json::from_slice(&players_body).unwrap();
        assert_eq!(players_json[0]["name"], "spotify");
        assert_eq!(players_json[0]["allowed"], true);
        assert_eq!(players_json[0]["active"], true);

        let history_resp = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/history")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(history_resp.status(), StatusCode::OK);
        assert_eq!(
            history_resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        assert_eq!(
            history_resp
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .unwrap(),
            "*"
        );
        let history_body = history_resp.into_body().collect().await.unwrap().to_bytes();
        let history_json: serde_json::Value = serde_json::from_slice(&history_body).unwrap();
        assert_eq!(history_json[0]["title"], "Voyager");
        assert_eq!(history_json[0]["playedAt"], 1700000000);
    }

    #[tokio::test]
    async fn events_sse_emits_initial_snapshot_live_updates_and_closes_on_shutdown() {
        let state = test_state();
        let events_tx = state.events_tx.clone();
        let shutdown = state.shutdown.clone();
        let app = build_router(state);

        let resp = app
            .oneshot(
                HttpRequest::builder()
                    .uri("/api/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/event-stream"));
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-cache"
        );
        assert_eq!(
            resp.headers().get("x-accel-buffering").unwrap(),
            "no"
        );
        assert_eq!(
            resp.headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .unwrap(),
            "*"
        );

        let mut body = resp.into_body();
        let first_frame = tokio::time::timeout(Duration::from_secs(2), body.frame())
            .await
            .expect("initial SSE frame timed out")
            .unwrap()
            .unwrap();
        let first_bytes = first_frame.into_data().unwrap();
        let first_text = std::str::from_utf8(&first_bytes).unwrap();
        assert!(first_text.contains("No music playing"));

        let live_track = TrackInfo {
            artist: "Justice".into(),
            title: "Genesis".into(),
            album: "Cross".into(),
            status: "Playing".into(),
            position: 5.0,
            length: 234.0,
            progress: 2.1,
            art_url: String::new(),
            update_interval: 1000,
            timestamp: 1700000050,
            player: "cider".into(),
        };
        events_tx.send(live_track).unwrap();

        let second_frame = tokio::time::timeout(Duration::from_secs(2), body.frame())
            .await
            .expect("live SSE frame timed out")
            .unwrap()
            .unwrap();
        let second_bytes = second_frame.into_data().unwrap();
        let second_text = std::str::from_utf8(&second_bytes).unwrap();
        assert!(second_text.contains("Genesis"));

        // Cancelling shutdown token must terminate the SSE stream immediately.
        shutdown.cancel();
        let eof = tokio::time::timeout(Duration::from_secs(2), body.frame())
            .await
            .expect("SSE stream did not close on shutdown");
        assert!(eof.is_none());
    }
}
