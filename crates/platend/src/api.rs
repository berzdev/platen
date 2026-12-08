//! HTTP API (see docs/api.md), events, stored files and the embedded web UI.

use crate::app::{merge_settings, Busy, ExportRequest, ScanBody, Shared};
use crate::store::{self, ColorMode, Corners, Preset};
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use futures::stream::Stream;
use serde::Deserialize;
use serde_json::{json, Value};
use std::convert::Infallible;
use std::time::Duration;

pub struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        let msg = format!("{e:#}");
        // disk and file errors are the server's fault, not the request's
        let server_side = e
            .chain()
            .any(|c| c.is::<std::io::Error>() || c.is::<serde_json::Error>());
        let code = if e.is::<Busy>() {
            StatusCode::CONFLICT
        } else if server_side {
            StatusCode::INTERNAL_SERVER_ERROR
        } else if msg.contains("not found") {
            StatusCode::NOT_FOUND
        } else if msg.contains("no scanner")
            || msg.contains("not available")
            || msg.contains("unavailable")
        {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::BAD_REQUEST
        };
        ApiError(code, msg)
    }
}

type R<T> = Result<T, ApiError>;

/// `Json` whose rejections (bad JSON, wrong content type) are `{"error": ...}` like every other
/// API error, instead of axum's plain text.
#[derive(axum::extract::FromRequest)]
#[from_request(via(Json), rejection(ApiError))]
struct JsonBody<T>(T);

impl From<axum::extract::rejection::JsonRejection> for ApiError {
    fn from(r: axum::extract::rejection::JsonRejection) -> Self {
        ApiError(r.status(), r.body_text())
    }
}

/// An optional JSON body: empty means all defaults.
fn opt_body<T: serde::de::DeserializeOwned + Default>(b: &bytes::Bytes) -> R<T> {
    if b.iter().all(|c| c.is_ascii_whitespace()) {
        return Ok(T::default());
    }
    serde_json::from_slice(b).map_err(|e| bad(&format!("invalid JSON body: {e}")))
}

fn bad(msg: &str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}

fn check_id(id: &str) -> R<()> {
    if store::valid_id(id) {
        Ok(())
    } else {
        Err(ApiError(StatusCode::NOT_FOUND, "not found".into()))
    }
}

pub fn router(app: Shared, guard: crate::guard::HostGuard) -> Router {
    Router::new()
        .route("/api/status", get(status))
        .route("/api/events", get(events))
        .route("/api/settings", put(put_settings))
        .route("/api/preview", post(preview))
        .route("/api/preview.jpg", get(preview_jpg))
        .route("/api/live.jpg", get(live_jpg))
        .route("/api/scan/cancel", post(cancel))
        .route("/api/projects", get(list_projects).post(create_project))
        .route(
            "/api/projects/{id}",
            get(get_project).patch(patch_project).delete(delete_project),
        )
        .route("/api/projects/{id}/scan", post(scan))
        .route(
            "/api/projects/{id}/items/{item}",
            patch(patch_item).delete(delete_item),
        )
        .route(
            "/api/projects/{id}/items/{item}/reprocess",
            post(reprocess_item),
        )
        .route("/api/projects/{id}/export", post(export))
        .route("/api/exports/{job}", get(export_status))
        .route("/api/exports/{job}/download", get(export_download))
        .route("/api/active", put(set_active))
        .route("/files/{id}/{kind}/{file}", get(files))
        .fallback(web)
        .with_state(app)
        .layer(axum::middleware::from_fn_with_state(
            guard,
            crate::guard::check,
        ))
}

// ---------------------------------------------------------------------------------------------

async fn status(State(app): State<Shared>) -> Json<Value> {
    Json(app.status())
}

async fn events(
    State(app): State<Shared>,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let mut rx = app.events.subscribe();
    let first = app.status();
    let preview = app.latest_preview_event();
    let stream = async_stream(move |tx| async move {
        let _ = tx
            .send(SseEvent::default().event("status").data(first.to_string()))
            .await;
        // the latest preview with its regions, so a reloaded page can show them
        if let Some(p) = preview {
            let _ = tx
                .send(SseEvent::default().event("preview").data(p.to_string()))
                .await;
        }
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if tx
                        .send(SseEvent::default().event(ev.name).data(ev.data.to_string()))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    // the client missed events: end the stream, it reconnects and reloads
                    tracing::debug!("sse client lagged by {n} events, closing");
                    return;
                }
                Err(_) => return,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

/// Tiny helper: turn a producer task into a Stream without extra dependencies.
fn async_stream<F, Fut>(f: F) -> impl Stream<Item = Result<SseEvent, Infallible>>
where
    F: FnOnce(tokio::sync::mpsc::Sender<SseEvent>) -> Fut,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    tokio::spawn(f(tx));
    futures::StreamExt::map(tokio_stream::wrappers::ReceiverStream::new(rx), Ok)
}

async fn put_settings(State(app): State<Shared>, JsonBody(b): JsonBody<Value>) -> R<Json<Value>> {
    {
        let mut s = app.settings.lock().unwrap();
        merge_settings(&mut s, &b)?;
    }
    app.save_settings()?;
    app.emit_status();
    Ok(Json(app.status()))
}

fn jpeg_response(b: bytes::Bytes) -> Response {
    (
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        b,
    )
        .into_response()
}

// ---------------------------------------------------------------------------------------------
// scanning

#[derive(Deserialize, Default)]
struct PreviewReq {
    dpi: Option<u32>,
}

async fn preview(State(app): State<Shared>, body: bytes::Bytes) -> R<(StatusCode, Json<Value>)> {
    let b: PreviewReq = opt_body(&body)?;
    let job = app.start_preview(b.dpi)?;
    Ok((StatusCode::ACCEPTED, Json(json!(job))))
}

async fn preview_jpg(State(app): State<Shared>) -> R<Response> {
    app.preview_jpeg()
        .map(jpeg_response)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no preview yet".into()))
}

async fn live_jpg(State(app): State<Shared>) -> R<Response> {
    app.live_jpeg()
        .map(jpeg_response)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no scan running".into()))
}

async fn cancel(State(app): State<Shared>) -> StatusCode {
    app.cancel_scan();
    StatusCode::NO_CONTENT
}

async fn scan(
    State(app): State<Shared>,
    Path(id): Path<String>,
    body: bytes::Bytes,
) -> R<(StatusCode, Json<Value>)> {
    check_id(&id)?;
    let b: ScanBody = opt_body(&body)?;
    let job = app.start_scan(&id, b)?;
    Ok((StatusCode::ACCEPTED, Json(json!(job))))
}

// ---------------------------------------------------------------------------------------------
// projects

async fn list_projects(State(app): State<Shared>) -> Json<Value> {
    Json(json!(app
        .store
        .list()
        .iter()
        .map(|p| p.view_list())
        .collect::<Vec<_>>()))
}

#[derive(Deserialize, Default)]
struct CreateProject {
    name: Option<String>,
    preset: Option<Preset>,
}

async fn create_project(
    State(app): State<Shared>,
    body: bytes::Bytes,
) -> R<(StatusCode, Json<Value>)> {
    let b: CreateProject = opt_body(&body)?;
    let name = b
        .name
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Untitled".into());
    if name.chars().count() > 200 {
        return Err(bad("name too long"));
    }
    let p = app.store.create(name, b.preset.unwrap_or(Preset::Photos))?;
    app.emit("project", p.view_list());
    app.set_active(Some(p.id.clone()))?;
    Ok((StatusCode::CREATED, Json(json!(p.view_full()))))
}

fn project_not_found() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, "project not found".into())
}

async fn get_project(State(app): State<Shared>, Path(id): Path<String>) -> R<Json<Value>> {
    check_id(&id)?;
    let p = app.store.get(&id).ok_or_else(project_not_found)?;
    Ok(Json(json!(p.view_full())))
}

#[derive(Deserialize)]
struct PatchProject {
    name: Option<String>,
    preset: Option<Preset>,
    order: Option<Vec<String>>,
}

async fn patch_project(
    State(app): State<Shared>,
    Path(id): Path<String>,
    JsonBody(b): JsonBody<PatchProject>,
) -> R<Json<Value>> {
    check_id(&id)?;
    let (p, _) = app.store.update(&id, |p| {
        if let Some(n) = &b.name {
            let n = n.trim();
            if n.is_empty() || n.chars().count() > 200 {
                anyhow::bail!("name must be 1 to 200 characters");
            }
            p.name = n.to_string();
        }
        if let Some(pr) = b.preset {
            // only affects new scans
            p.preset = pr;
        }
        if let Some(order) = &b.order {
            let mut ids: Vec<&String> = order.iter().collect();
            ids.sort();
            ids.dedup();
            if ids.len() != order.len() || order.len() != p.items.len() {
                anyhow::bail!("order must contain every item exactly once");
            }
            let mut items = Vec::with_capacity(p.items.len());
            for oid in order {
                let it = p
                    .items
                    .iter()
                    .find(|x| &x.id == oid)
                    .ok_or_else(|| anyhow::anyhow!("unknown item {oid}"))?;
                items.push(it.clone());
            }
            p.items = items;
        }
        Ok(())
    })?;
    app.emit("project", p.view_list());
    Ok(Json(json!(p.view_full())))
}

async fn delete_project(State(app): State<Shared>, Path(id): Path<String>) -> R<StatusCode> {
    check_id(&id)?;
    {
        let (app, id) = (app.clone(), id.clone());
        // deleting hundreds of scans takes a moment: keep it off the async threads
        tokio::task::spawn_blocking(move || app.store.delete(&id))
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))??;
    }
    app.emit("project_deleted", json!({ "id": id }));
    if app.settings.lock().unwrap().active_project.as_deref() == Some(id.as_str()) {
        app.set_active(None)?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct SetActive {
    project: Option<String>,
}

async fn set_active(State(app): State<Shared>, JsonBody(b): JsonBody<SetActive>) -> R<Json<Value>> {
    if let Some(id) = &b.project {
        check_id(id)?;
    }
    app.set_active(b.project)?;
    Ok(Json(app.status()))
}

// ---------------------------------------------------------------------------------------------
// items

#[derive(Deserialize)]
struct PatchItem {
    rotation: Option<u16>,
    #[serde(default, deserialize_with = "double_option")]
    corners: Option<Option<Corners>>,
    #[serde(default, deserialize_with = "double_option")]
    color: Option<Option<ColorMode>>,
}

/// Distinguish "field missing" (None) from "field: null" (Some(None)).
fn double_option<'de, T, D>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

async fn patch_item(
    State(app): State<Shared>,
    Path((id, item)): Path<(String, String)>,
    JsonBody(b): JsonBody<PatchItem>,
) -> R<Json<Value>> {
    check_id(&id)?;
    check_id(&item)?;
    if let Some(r) = b.rotation {
        if ![0, 90, 180, 270].contains(&r) {
            return Err(bad("rotation must be 0, 90, 180 or 270"));
        }
    }
    if let Some(Some(c)) = &b.corners {
        if !crate::geometry::valid_corners(c) {
            return Err(bad("corners must be fractions 0..1"));
        }
    }
    let orientation = app.settings.lock().unwrap().orientation;
    let (p, _) = app.store.update(&id, |p| {
        let it = p.item_mut(&item)?;
        if let Some(r) = b.rotation {
            it.rotation = r;
        }
        if let Some(c) = b.corners {
            it.corners = c.map(|c| crate::geometry::normalize_corners(c, orientation));
        }
        if let Some(c) = b.color {
            it.color = c;
        }
        it.state = store::ItemState::Processing;
        Ok(())
    })?;
    app.spawn_process(id.clone(), item.clone());
    let it = p
        .items
        .iter()
        .find(|x| x.id == item)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "item not found".into()))?;
    Ok(Json(json!(it.view(&id))))
}

async fn delete_item(
    State(app): State<Shared>,
    Path((id, item)): Path<(String, String)>,
) -> R<StatusCode> {
    check_id(&id)?;
    check_id(&item)?;
    app.delete_item(&id, &item)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reprocess_item(
    State(app): State<Shared>,
    Path((id, item)): Path<(String, String)>,
) -> R<Json<Value>> {
    check_id(&id)?;
    check_id(&item)?;
    let p = app.store.get(&id).ok_or_else(project_not_found)?;
    let it = p
        .items
        .iter()
        .find(|x| x.id == item)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "item not found".into()))?;
    app.spawn_process(id.clone(), item.clone());
    let mut v = it.view(&id);
    v.state = store::ItemState::Processing;
    Ok(Json(json!(v)))
}

// ---------------------------------------------------------------------------------------------
// export

async fn export(
    State(app): State<Shared>,
    Path(id): Path<String>,
    JsonBody(b): JsonBody<ExportRequest>,
) -> R<(StatusCode, Json<Value>)> {
    check_id(&id)?;
    let job = app.start_export(&id, b)?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "job": job }))))
}

async fn export_status(State(app): State<Shared>, Path(job): Path<String>) -> R<Json<Value>> {
    let ex = app.exports.lock().unwrap();
    let j = ex
        .get(&job)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "export not found".into()))?;
    Ok(Json(json!(j)))
}

async fn export_download(State(app): State<Shared>, Path(job): Path<String>) -> R<Response> {
    let (file, name) = {
        let ex = app.exports.lock().unwrap();
        let j = ex
            .get(&job)
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "export not found".into()))?;
        (
            j.file.clone().ok_or_else(|| bad("export not finished"))?,
            j.filename.clone(),
        )
    };
    let f = tokio::fs::File::open(&file)
        .await
        .map_err(|e| ApiError(StatusCode::NOT_FOUND, e.to_string()))?;
    let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
    let mime = mime_guess::from_path(&name).first_or_octet_stream();
    Response::builder()
        .header(header::CONTENT_TYPE, mime.as_ref())
        .header(header::CONTENT_LENGTH, len)
        .header(header::CONTENT_DISPOSITION, content_disposition(&name))
        .body(Body::from_stream(tokio_util::io::ReaderStream::new(f)))
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

fn percent(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// files & web UI

#[derive(Deserialize, Default)]
struct FileQuery {
    download: Option<String>,
}

fn content_disposition(name: &str) -> String {
    let ascii: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || ".-_ ".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "attachment; filename=\"{ascii}\"; filename*=UTF-8''{}",
        percent(name)
    )
}

async fn files(
    State(app): State<Shared>,
    Path((id, kind, file)): Path<(String, String, String)>,
    Query(q): Query<FileQuery>,
    headers: HeaderMap,
) -> R<Response> {
    let nf = || ApiError(StatusCode::NOT_FOUND, "not found".into());
    check_id(&id)?;
    if !["raw", "items", "thumbs"].contains(&kind.as_str()) {
        return Err(nf());
    }
    let (stem, ext) = file.rsplit_once('.').ok_or_else(nf)?;
    if !store::valid_id(stem) || !["jpg", "png"].contains(&ext) {
        return Err(nf());
    }
    let path = app.store.project_dir(&id).join(&kind).join(&file);
    let meta = tokio::fs::metadata(&path).await.map_err(|_| nf())?;
    let etag = format!(
        "\"{:x}-{:x}\"",
        meta.len(),
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    let download = q.download.as_deref().is_some_and(|v| v != "0");
    if !download
        && headers
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            == Some(etag.as_str())
    {
        return Ok(StatusCode::NOT_MODIFIED.into_response());
    }
    let f = tokio::fs::File::open(&path).await.map_err(|_| nf())?;
    let mut r = Response::builder()
        .header(
            header::CONTENT_TYPE,
            if ext == "png" {
                "image/png"
            } else {
                "image/jpeg"
            },
        )
        .header(header::CONTENT_LENGTH, meta.len())
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, "private, max-age=0, must-revalidate");
    if download {
        r = r.header(
            header::CONTENT_DISPOSITION,
            download_name(&app, &id, &kind, stem, ext),
        );
    }
    r.body(Body::from_stream(tokio_util::io::ReaderStream::new(f)))
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

/// "Urlaub 1998 - 003.jpg" for items, "Urlaub 1998 - scan <shot>.png" for raw shots.
fn download_name(app: &Shared, project: &str, kind: &str, stem: &str, ext: &str) -> String {
    let Some(p) = app.store.get(project) else {
        return content_disposition(&format!("{stem}.{ext}"));
    };
    let base = crate::app::safe_name(&p.name);
    let name = match kind {
        "raw" => format!("{base} - scan {stem}.{ext}"),
        _ => match p.items.iter().position(|i| i.id == stem) {
            Some(i) if kind == "thumbs" => format!("{base} - {:03} thumb.{ext}", i + 1),
            Some(i) => format!("{base} - {:03}.{ext}", i + 1),
            None => format!("{base} - {stem}.{ext}"),
        },
    };
    content_disposition(&name)
}

#[derive(rust_embed::RustEmbed)]
#[folder = "../../web/dist"]
struct WebAssets;

async fn web(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return ApiError(StatusCode::NOT_FOUND, "unknown endpoint".into()).into_response();
    }
    let (file, asset) = match WebAssets::get(path).filter(|_| !path.is_empty()) {
        Some(a) => (path, a),
        None => match WebAssets::get("index.html") {
            Some(a) => ("index.html", a), // SPA fallback
            None => return (StatusCode::NOT_FOUND, "web UI missing").into_response(),
        },
    };
    let mime = asset.metadata.mimetype().to_string();
    // hashed assets are immutable; index.html must always revalidate
    let cache = if file.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let mut r = Response::new(Body::from(asset.data.into_owned()));
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&mime)
            .unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    r
}
