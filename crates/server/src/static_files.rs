//! Serves `frontend/dist` with the SPA fallback `index.ts` gives every non-`/api` path (any
//! path a static file doesn't match gets `index.html`, so client-side routes work on reload).
//!
//! Debug builds read the folder straight off disk, which is friendlier for `cargo run` while
//! iterating on the frontend. Release builds can embed it into the binary instead with
//! `rust-embed` behind the `embed-frontend` feature — it isn't a default feature because Cargo
//! has no "default only in release" switch, so a packaged build must opt in explicitly:
//! `cargo build --release -p osrs-planner --features embed-frontend`. This is documented rather
//! than silently always-on, so a plain `cargo build --release` still produces a binary that
//! works from a built checkout (serving `frontend/dist` from disk, same as debug).

use std::path::{Path, PathBuf};
use tower_http::services::{ServeDir, ServeFile};

#[cfg(feature = "embed-frontend")]
use axum::extract::Request;
#[cfg(feature = "embed-frontend")]
use axum::http::{StatusCode, header};
#[cfg(feature = "embed-frontend")]
use axum::response::{IntoResponse, Response};

/// `frontend/dist`'s folder at dev time, resolved the same way
/// `planner_core::config::default_backend_root` resolves the repo root: fixed at compile time
/// from this crate's own `CARGO_MANIFEST_DIR`, two levels up into `frontend/dist`.
/// `PLANNER_FRONTEND_DIST` overrides it.
pub fn dist_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("PLANNER_FRONTEND_DIST") {
        return PathBuf::from(dir);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../frontend/dist")
}

/// A `tower::Service` that serves `dist` from disk, falling back to `dist/index.html` for any
/// path it doesn't have a file for (the SPA fallback). Takes the folder explicitly (rather than
/// resolving it itself) so tests can point it at a fixture folder.
///
/// Deliberately `.fallback(...)`, not `.not_found_service(...)`: the latter forces the response
/// status to 404 (it's meant for a "nicer 404 page" body), which would make every client-side
/// route reload as a 404. `index.ts`'s catch-all route answers client routes with a plain 200
/// and `index.html`, so `.fallback` (status as `ServeFile` returns it, i.e. 200) is the match.
#[cfg_attr(feature = "embed-frontend", allow(dead_code))]
pub fn disk_service(dist: PathBuf) -> ServeDir<ServeFile> {
    let index = dist.join("index.html");
    ServeDir::new(dist).fallback(ServeFile::new(index))
}

#[cfg(feature = "embed-frontend")]
mod embedded {
    use rust_embed::Embed;

    #[derive(Embed)]
    #[folder = "$CARGO_MANIFEST_DIR/../../frontend/dist"]
    pub struct Assets;
}

/// The embedded equivalent of [`disk_service`]: looks the path up in the binary's embedded
/// assets, falling back to `index.html` for the SPA.
#[cfg(feature = "embed-frontend")]
pub async fn serve_embedded(req: Request) -> Response {
    use embedded::Assets;

    let path = req.uri().path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };

    match Assets::get(path).or_else(|| Assets::get("index.html")) {
        Some(file) => (
            [(header::CONTENT_TYPE, guess_mime(path))],
            file.data.into_owned(),
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "Not Found").into_response(),
    }
}

#[cfg(feature = "embed-frontend")]
fn guess_mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
