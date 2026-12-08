//! Application core: preview/scan jobs, item processing, buttons, exports, events.

use crate::geometry;
use crate::image::{encode_jpeg, write_png};
use crate::scanner::{Cancelled, Progress, ScanRequest, ScanResult, Scanner, ScannerEvent};
use crate::store::{self, ColorMode, Corners, Item, ItemKind, ItemState, Preset, Project, Store};
use crate::worker::{Capabilities, Detection, ProcessJob, Region, RegionKind, Worker};
use anyhow::{anyhow, bail, Context, Result};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, Mutex as AsyncMutex};

// ---------------------------------------------------------------------------------------------
// settings

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct PresetDefaults {
    pub dpi: u32,
    pub color: ColorMode,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Presets {
    pub document: PresetDefaults,
    pub photos: PresetDefaults,
    pub raw: PresetDefaults,
}

impl Default for Presets {
    fn default() -> Self {
        Presets {
            document: PresetDefaults {
                dpi: 300,
                color: ColorMode::Color,
            },
            photos: PresetDefaults {
                dpi: 600,
                color: ColorMode::Color,
            },
            raw: PresetDefaults {
                dpi: 300,
                color: ColorMode::Color,
            },
        }
    }
}

impl Presets {
    pub fn get(&self, p: Preset) -> PresetDefaults {
        match p {
            Preset::Document => self.document,
            Preset::Photos => self.photos,
            Preset::Raw => self.raw,
        }
    }
    fn get_mut(&mut self, p: Preset) -> &mut PresetDefaults {
        match p {
            Preset::Document => &mut self.document,
            Preset::Photos => &mut self.photos,
            Preset::Raw => &mut self.raw,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ButtonAction {
    Document,
    Photos,
    Raw,
    Preview,
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub orientation: u16,
    pub auto_preview: bool,
    pub presets: Presets,
    pub buttons: BTreeMap<String, ButtonAction>,
    /// project that receives hardware-button scans (persisted, reported in status)
    pub active_project: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            orientation: 180,
            auto_preview: true,
            presets: Presets::default(),
            buttons: BTreeMap::from([
                ("1".to_string(), ButtonAction::Document),
                ("2".to_string(), ButtonAction::Photos),
            ]),
            active_project: None,
        }
    }
}

pub fn settings_view(s: &Settings) -> Value {
    json!({
        "orientation": s.orientation,
        "auto_preview": s.auto_preview,
        "presets": s.presets,
        "buttons": s.buttons,
    })
}

/// Apply a partial settings object (PUT /api/settings). Nested objects merge.
pub fn merge_settings(s: &mut Settings, b: &Value) -> Result<()> {
    let obj = b
        .as_object()
        .ok_or_else(|| anyhow!("settings must be an object"))?;
    let mut n = s.clone();
    for (k, v) in obj {
        match k.as_str() {
            "orientation" => {
                n.orientation = match v.as_u64() {
                    Some(0) => 0,
                    Some(180) => 180,
                    _ => bail!("orientation must be 0 or 180"),
                }
            }
            "auto_preview" => {
                n.auto_preview = v
                    .as_bool()
                    .ok_or_else(|| anyhow!("auto_preview must be a boolean"))?
            }
            "presets" => {
                let m = v
                    .as_object()
                    .ok_or_else(|| anyhow!("presets must be an object"))?;
                for (name, pv) in m {
                    let preset: Preset = serde_json::from_value(json!(name))
                        .map_err(|_| anyhow!("unknown preset {name}"))?;
                    let d = n.presets.get_mut(preset);
                    let po = pv
                        .as_object()
                        .ok_or_else(|| anyhow!("preset {name} must be an object"))?;
                    if let Some(dpi) = po.get("dpi") {
                        d.dpi = dpi
                            .as_u64()
                            .filter(|d| (25..=9600).contains(d))
                            .ok_or_else(|| anyhow!("dpi must be a number from 25 to 9600"))?
                            as u32;
                    }
                    if let Some(c) = po.get("color") {
                        d.color = serde_json::from_value(c.clone())
                            .map_err(|_| anyhow!("color must be color, gray, bw or original"))?;
                    }
                }
            }
            "buttons" => {
                let m = v
                    .as_object()
                    .ok_or_else(|| anyhow!("buttons must be an object"))?;
                for (name, av) in m {
                    if !name.parse::<u32>().is_ok_and(|x| (1..=32).contains(&x)) {
                        bail!("button names are numbers from 1 to 32");
                    }
                    let a: ButtonAction = serde_json::from_value(av.clone()).map_err(|_| {
                        anyhow!("button action must be document, photos, raw, preview or none")
                    })?;
                    n.buttons.insert(name.clone(), a);
                }
            }
            _ => bail!("unknown setting {k}"),
        }
    }
    *s = n;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// jobs

/// A server-sent event: name + JSON payload.
#[derive(Debug, Clone)]
pub struct Event {
    pub name: &'static str,
    pub data: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanJob {
    pub job: String,
    pub kind: &'static str,
    pub project: Option<String>,
    pub state: &'static str,
    pub progress: f32,
    pub dpi: u32,
    pub area: [f64; 4],
    pub live: Option<String>,
    pub shot: Option<String>,
    pub error: Option<String>,
}

impl ScanJob {
    fn running(&self) -> bool {
        matches!(self.state, "scanning" | "processing")
    }
}

/// The scanner is busy with another job (HTTP 409).
#[derive(Debug)]
pub struct Busy;

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("scanner busy")
    }
}

impl std::error::Error for Busy {}

/// The latest analysed preview.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewInfo {
    pub version: u64,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub regions: Vec<Region>,
    pub layout: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ScanBody {
    pub preset: Option<Preset>,
    pub dpi: Option<u32>,
    pub color: Option<ColorMode>,
    pub regions: Option<Vec<Region>>,
    pub area: Option<[f64; 4]>,
}

/// A validated scan request.
#[derive(Debug, Clone)]
struct ScanPlan {
    project: String,
    preset: Preset,
    dpi: u32,
    color: ColorMode,
    /// explicit item color (None = preset default at processing time)
    item_color: Option<ColorMode>,
    area: [f64; 4],
    /// photos: one item per region (bed fractions)
    photos: Vec<Corners>,
    /// discard the scan when the worker finds nothing on it (hardware buttons)
    skip_if_empty: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportJob {
    pub job: String,
    pub project: String,
    pub state: &'static str,
    pub progress: f32,
    pub download: Option<String>,
    pub error: Option<String>,
    #[serde(skip)]
    pub file: Option<PathBuf>,
    #[serde(skip)]
    pub filename: String,
    #[serde(skip)]
    pub finished: Option<Instant>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExportRequest {
    pub format: String,
    #[serde(default)]
    pub ocr: bool,
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub items: Option<Vec<String>>,
    #[serde(default)]
    pub raw: bool,
}

/// Finished exports are kept this long for download, then deleted (they can be huge).
const EXPORT_TTL: Duration = Duration::from_secs(6 * 3600);

/// Local UTC offset, determined at startup (it cannot be queried safely once threads run).
pub static LOCAL_OFFSET: std::sync::OnceLock<time::UtcOffset> = std::sync::OnceLock::new();

pub fn now_local() -> time::OffsetDateTime {
    time::OffsetDateTime::now_utc().to_offset(*LOCAL_OFFSET.get().unwrap_or(&time::UtcOffset::UTC))
}

pub struct App {
    pub store: Store,
    pub scanner: Scanner,
    pub worker: Worker,
    pub caps: Mutex<Capabilities>,
    pub settings: Mutex<Settings>,
    pub events: broadcast::Sender<Event>,
    pub exports: Mutex<HashMap<String, ExportJob>>,
    /// the current (or last) scan job
    job: Mutex<Option<ScanJob>>,
    /// growing image of the running scan (version, JPEG)
    live: Mutex<Option<(u64, Bytes)>>,
    /// latest preview: info + JPEG
    preview: Mutex<Option<(PreviewInfo, Bytes)>>,
    /// serialises writes of settings.json
    settings_write: Mutex<()>,
    /// serialises "create a project when there is none"
    active_lock: Mutex<()>,
    /// per item: latest requested processing run, and a lock so runs of one item never overlap
    runs: Mutex<HashMap<String, ItemRuns>>,
}

pub type Shared = Arc<App>;

type ItemRuns = (u64, Arc<AsyncMutex<()>>);

fn millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl App {
    pub fn new(store: Store, scanner: Scanner, worker: Worker) -> Shared {
        let settings: Settings = std::fs::read(store.root.join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // exports of an earlier run are unreachable (jobs live in memory): delete them
        if let Ok(rd) = std::fs::read_dir(store.root.join("exports")) {
            for e in rd.flatten() {
                std::fs::remove_file(e.path()).ok();
            }
        }
        let preview = (|| {
            let info: PreviewInfo =
                serde_json::from_slice(&std::fs::read(store.root.join("preview.json")).ok()?)
                    .ok()?;
            let jpeg = std::fs::read(store.root.join("preview.jpg")).ok()?;
            Some((info, Bytes::from(jpeg)))
        })();
        let (events, _) = broadcast::channel(256);
        Arc::new(App {
            store,
            scanner,
            worker,
            caps: Mutex::new(Capabilities::default()),
            settings: Mutex::new(settings),
            events,
            exports: Mutex::new(HashMap::new()),
            job: Mutex::new(None),
            live: Mutex::new(None),
            preview: Mutex::new(preview),
            settings_write: Mutex::new(()),
            active_lock: Mutex::new(()),
            runs: Mutex::new(HashMap::new()),
        })
    }

    pub fn emit(&self, name: &'static str, data: impl Serialize) {
        let data = serde_json::to_value(data).unwrap_or(Value::Null);
        let _ = self.events.send(Event { name, data });
    }

    pub fn error(&self, msg: impl std::fmt::Display) {
        tracing::warn!("{msg}");
        self.emit("error", json!({ "message": msg.to_string() }));
    }

    fn busy(&self) -> bool {
        self.job
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|j| j.running())
    }

    pub fn status(&self) -> Value {
        let info = self.scanner.info.borrow().clone();
        let caps = self.caps.lock().unwrap().clone();
        let settings = self.settings.lock().unwrap().clone();
        let job = self.job.lock().unwrap().clone().filter(|j| j.running());
        let active = settings
            .active_project
            .clone()
            .filter(|id| self.store.get(id).is_some());
        let mut scanner = serde_json::to_value(&info).unwrap_or(Value::Null);
        scanner["busy"] = json!(info.busy || job.is_some());
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "scanner": scanner,
            "worker": caps,
            "active_project": active,
            "storage": self.store.storage(),
            "settings": settings_view(&settings),
            "job": job,
        })
    }

    pub fn emit_status(&self) {
        self.emit("status", self.status());
    }

    pub fn save_settings(&self) -> Result<()> {
        let _w = self.settings_write.lock().unwrap();
        let s = self.settings.lock().unwrap().clone();
        store::write_atomic(
            &self.store.root.join("settings.json"),
            &serde_json::to_vec_pretty(&s)?,
        )
    }

    pub fn active_project(&self) -> Option<String> {
        let id = self.settings.lock().unwrap().active_project.clone()?;
        self.store.get(&id).map(|_| id)
    }

    pub fn set_active(&self, id: Option<String>) -> Result<()> {
        if let Some(id) = &id {
            if self.store.get(id).is_none() {
                bail!("project not found");
            }
        }
        self.settings.lock().unwrap().active_project = id;
        self.save_settings()?;
        self.emit_status();
        Ok(())
    }

    /// Active project, creating one when there is none (so the buttons always work).
    pub fn ensure_active(&self, preset: Preset) -> Result<String> {
        let _one = self.active_lock.lock().unwrap();
        if let Some(id) = self.active_project() {
            return Ok(id);
        }
        let name = now_local()
            .format(time::macros::format_description!(
                "Scan [year]-[month]-[day] [hour]:[minute]"
            ))
            .unwrap_or_else(|_| "Scan".into());
        let p = self.store.create(name, preset)?;
        self.emit("project", p.view_list());
        self.set_active(Some(p.id.clone()))?;
        Ok(p.id)
    }

    // -----------------------------------------------------------------------------------------
    // jobs

    /// Claim the scanner for a new job, or fail with [`Busy`].
    fn begin_job(
        &self,
        kind: &'static str,
        project: Option<String>,
        dpi: u32,
        area: [f64; 4],
    ) -> Result<ScanJob> {
        if !self.scanner.info.borrow().connected {
            let msg = self.scanner.info.borrow().message.clone();
            bail!("no scanner connected ({})", msg.unwrap_or_default());
        }
        let j = {
            let mut cur = self.job.lock().unwrap();
            if cur.as_ref().is_some_and(|j| j.running()) {
                return Err(Busy.into());
            }
            let j = ScanJob {
                job: store::new_id(),
                kind,
                project,
                state: "scanning",
                progress: 0.0,
                dpi,
                area,
                live: None,
                shot: None,
                error: None,
            };
            *cur = Some(j.clone());
            j
        };
        *self.live.lock().unwrap() = None;
        self.emit("job", &j);
        self.emit_status();
        Ok(j)
    }

    fn update_job(&self, id: &str, f: impl FnOnce(&mut ScanJob)) {
        let mut cur = self.job.lock().unwrap();
        if let Some(j) = cur.as_mut().filter(|j| j.job == id) {
            f(j);
            // sent under the lock: progress (scanner thread) and state changes (async tasks)
            // must reach clients in the order they happened
            self.emit("job", &*j);
        }
    }

    /// Progress of the scanning phase; late reports after the job moved on are dropped.
    fn job_progress(&self, id: &str, fraction: f32, live: Option<Bytes>) {
        let mut cur = self.job.lock().unwrap();
        if let Some(j) = cur
            .as_mut()
            .filter(|j| j.job == id && j.state == "scanning")
        {
            j.progress = fraction;
            if let Some(jpeg) = live {
                let v = millis();
                *self.live.lock().unwrap() = Some((v, jpeg));
                j.live = Some(format!("/api/live.jpg?v={v}"));
            }
            self.emit("job", &*j);
        }
    }

    fn end_job(&self, id: &str, r: &Result<()>) {
        self.update_job(id, |j| match r {
            Ok(()) => {
                j.state = "done";
                j.progress = 1.0;
            }
            Err(e) if e.is::<Cancelled>() => j.state = "cancelled",
            Err(e) => {
                j.state = "error";
                j.error = Some(format!("{e:#}"));
            }
        });
        // after the state change: late progress reports can no longer bring it back
        *self.live.lock().unwrap() = None;
        match r {
            Err(e) if e.is::<Cancelled>() => tracing::info!(job = id, "scan cancelled"),
            Err(e) => self.error(format!("Scan failed: {e:#}")),
            Ok(()) => {}
        }
        self.emit_status();
    }

    pub fn cancel_scan(&self) {
        if self.busy() {
            tracing::info!("cancel requested");
            self.scanner.cancel();
        }
    }

    pub fn live_jpeg(&self) -> Option<Bytes> {
        self.live.lock().unwrap().as_ref().map(|l| l.1.clone())
    }

    pub fn preview_jpeg(&self) -> Option<Bytes> {
        self.preview.lock().unwrap().as_ref().map(|p| p.1.clone())
    }

    fn preview_regions(&self) -> Vec<Region> {
        self.preview
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| p.0.regions.clone())
            .unwrap_or_default()
    }

    /// Run the scanner for a job, publishing progress and the live image.
    async fn scan_for(
        self: &Arc<Self>,
        job: &str,
        dpi: u32,
        area: [f64; 4],
        gray: bool,
    ) -> Result<ScanResult> {
        let app = self.clone();
        let jid = job.to_string();
        let progress = Box::new(move |p: Progress| app.job_progress(&jid, p.fraction, p.live));
        let r = self
            .scanner
            .scan(ScanRequest {
                dpi,
                area,
                gray,
                progress,
            })
            .await?;
        self.update_job(job, |j| {
            j.state = "processing";
            j.progress = 1.0;
            // A preview is scanned at a higher dpi and scaled down: keep the requested dpi.
            if j.kind != "preview" {
                j.dpi = r.dpi;
            }
            // The device rounds to its own units; keep the area inside the bed.
            j.area = r.area.map(|v| v.clamp(0.0, 1.0));
        });
        Ok(r)
    }

    // -----------------------------------------------------------------------------------------
    // preview

    pub fn start_preview(self: &Arc<Self>, dpi: Option<u32>) -> Result<ScanJob> {
        let dpi = dpi.unwrap_or(75);
        if !(25..=600).contains(&dpi) {
            bail!("preview dpi must be between 25 and 600");
        }
        let job = self.begin_job("preview", None, dpi, [0.0, 0.0, 1.0, 1.0])?;
        let app = self.clone();
        let j = job.clone();
        tokio::spawn(async move {
            let r = app.run_preview(&j.job, dpi).await.map(|_| ());
            app.end_job(&j.job, &r);
        });
        Ok(job)
    }

    async fn run_preview(self: &Arc<Self>, job: &str, dpi: u32) -> Result<PreviewInfo> {
        let scan_dpi = preview_scan_dpi(&self.scanner.info.borrow().resolutions, dpi);
        let mut r = self
            .scan_for(job, scan_dpi, [0.0, 0.0, 1.0, 1.0], false)
            .await?;
        let factor = r.dpi / dpi.max(1);
        if factor > 1 && r.dpi % dpi == 0 {
            r.image = downscale(&r.image, factor);
            r.dpi /= factor;
            self.update_job(job, |j| j.dpi = dpi);
        }
        let root = self.store.root.clone();
        let png = root.join("preview.png");
        let (width, height, rdpi) = (r.image.width, r.image.height, r.dpi);
        let jpeg = {
            let png = png.clone();
            let root = root.clone();
            tokio::task::spawn_blocking(move || -> Result<Bytes> {
                write_png(&png, &r.image, r.dpi)?;
                let jpeg = encode_jpeg(
                    r.image.width,
                    r.image.height,
                    r.image.channels,
                    &r.image.data,
                    85,
                )?;
                store::write_atomic(&root.join("preview.jpg"), &jpeg)?;
                Ok(Bytes::from(jpeg))
            })
            .await??
        };
        let detection = match self.worker.detect(&png, rdpi).await {
            Ok(d) => d,
            Err(e) => {
                self.error(format!("Detection failed: {e:#}"));
                Detection {
                    regions: vec![],
                    layout: "empty".into(),
                }
            }
        };
        let info = PreviewInfo {
            version: millis(),
            width,
            height,
            dpi: rdpi,
            regions: detection.regions,
            layout: detection.layout,
        };
        store::write_atomic(&root.join("preview.json"), &serde_json::to_vec(&info)?)?;
        *self.preview.lock().unwrap() = Some((info.clone(), jpeg));
        self.emit("preview", self.preview_event(&info));
        Ok(info)
    }

    fn preview_event(&self, info: &PreviewInfo) -> Value {
        json!({
            "image": format!("/api/preview.jpg?v={}", info.version),
            "width": info.width,
            "height": info.height,
            "dpi": info.dpi,
            "orientation": self.settings.lock().unwrap().orientation,
            "regions": info.regions,
            "layout": info.layout,
        })
    }

    /// The `preview` event of the latest preview (for clients that connect later).
    pub fn latest_preview_event(&self) -> Option<Value> {
        let info = self.preview.lock().unwrap().as_ref().map(|p| p.0.clone())?;
        Some(self.preview_event(&info))
    }

    // -----------------------------------------------------------------------------------------
    // scan

    fn plan_scan(&self, project: &str, b: ScanBody) -> Result<ScanPlan> {
        let proj = self
            .store
            .get(project)
            .ok_or_else(|| anyhow!("project not found"))?;
        let preset = b.preset.unwrap_or(proj.preset);
        let (defaults, orientation) = {
            let s = self.settings.lock().unwrap();
            (s.presets.get(preset), s.orientation)
        };
        let dpi = b.dpi.unwrap_or(defaults.dpi);
        if !(25..=9600).contains(&dpi) {
            bail!("dpi must be between 25 and 9600");
        }
        let color = b.color.unwrap_or(defaults.color);
        if let Some(a) = &b.area {
            if !geometry::valid_area(a) {
                bail!("area must be [x0, y0, x1, y1] with 0 <= x0 < x1 <= 1 and 0 <= y0 < y1 <= 1");
            }
        }
        if let Some(rs) = &b.regions {
            if rs.iter().any(|r| !geometry::valid_corners(&r.corners)) {
                bail!("region corners must be fractions 0..1");
            }
        }
        let bed = self.scanner.info.borrow().bed_mm;
        let full = [0.0, 0.0, 1.0, 1.0];
        let margin = |cs: &[Corners]| {
            geometry::bbox_with_margin(cs.iter(), bed, geometry::PHOTO_MARGIN_MM).unwrap_or(full)
        };
        let (area, photos) = match preset {
            Preset::Photos => {
                let regions = match b.regions {
                    Some(r) => r,
                    None => self
                        .preview_regions()
                        .into_iter()
                        .filter(|r| r.kind == RegionKind::Photo)
                        .collect(),
                };
                if regions.is_empty() {
                    bail!("no photos to scan: run a preview or draw the photos' regions");
                }
                let mut cs: Vec<Corners> = regions
                    .iter()
                    .map(|r| geometry::normalize_corners(r.corners, orientation))
                    .collect();
                cs.sort_by_key(|c| geometry::reading_key(c, orientation));
                (margin(&cs), cs)
            }
            Preset::Document => {
                let doc_region = |rs: &[Region]| {
                    rs.iter()
                        .find(|r| r.kind == RegionKind::Document)
                        .map(|r| r.corners)
                };
                let area = match (&b.area, &b.regions) {
                    (Some(a), _) => *a,
                    (None, Some(rs)) => doc_region(rs).map(|c| margin(&[c])).unwrap_or(full),
                    (None, None) => doc_region(&self.preview_regions())
                        .map(|c| margin(&[c]))
                        .unwrap_or(full),
                };
                (area, vec![])
            }
            Preset::Raw => (b.area.unwrap_or(full), vec![]),
        };
        Ok(ScanPlan {
            project: project.to_string(),
            preset,
            dpi,
            color,
            item_color: b.color,
            area,
            photos,
            skip_if_empty: false,
        })
    }

    pub fn start_scan(self: &Arc<Self>, project: &str, b: ScanBody) -> Result<ScanJob> {
        self.start_planned(self.plan_scan(project, b)?)
    }

    fn start_planned(self: &Arc<Self>, plan: ScanPlan) -> Result<ScanJob> {
        let project = plan.project.clone();
        let job = self.begin_job("scan", Some(project), plan.dpi, plan.area)?;
        let app = self.clone();
        let j = job.clone();
        tokio::spawn(async move {
            let r = app.run_scan(&j.job, plan).await;
            app.end_job(&j.job, &r);
        });
        Ok(job)
    }

    async fn run_scan(self: &Arc<Self>, job: &str, plan: ScanPlan) -> Result<()> {
        let r = self
            .scan_for(job, plan.dpi, plan.area, plan.color.scan_gray())
            .await?;
        let r = if plan.skip_if_empty {
            self.discard_if_empty(r).await?
        } else {
            r
        };
        let shot = store::new_id();
        let dir = self.store.project_dir(&plan.project);
        let raw = dir.join("raw").join(format!("{shot}.png"));
        let (dpi, area) = (r.dpi, r.area);
        let t0 = Instant::now();
        tokio::task::spawn_blocking(move || write_png(&raw, &r.image, r.dpi))
            .await?
            .context("save raw scan")?;
        tracing::info!(shot, ms = t0.elapsed().as_millis() as u64, "raw scan saved");
        let bed = self.scanner.info.borrow().bed_mm;
        let new_item = |kind: ItemKind, corners: Option<Corners>, warnings: Vec<String>| Item {
            id: store::new_id(),
            shot: shot.clone(),
            kind,
            created: store::now(),
            state: ItemState::Processing,
            error: None,
            corners,
            rotation: 0,
            color: plan.item_color,
            dpi,
            width: 0,
            height: 0,
            warnings,
            rev: 0,
            file: None,
            shot_dpi: dpi,
            detected_corners: None,
        };
        let items: Vec<Item> = match plan.preset {
            Preset::Photos => plan
                .photos
                .iter()
                .map(|c| {
                    let warnings = if geometry::touches_edge(c, bed) {
                        vec!["cut".to_string()]
                    } else {
                        vec![]
                    };
                    new_item(ItemKind::Photo, Some(geometry::to_shot(c, area)), warnings)
                })
                .collect(),
            Preset::Document => vec![new_item(ItemKind::Document, None, vec![])],
            Preset::Raw => vec![new_item(ItemKind::Raw, None, vec![])],
        };
        let added = self.store.update(&plan.project, |p| {
            let index = p.items.len();
            p.items.extend(items.iter().cloned());
            Ok(index)
        });
        let (proj, index) = match added {
            Ok(v) => v,
            Err(e) => {
                // project deleted while scanning
                std::fs::remove_file(dir.join("raw").join(format!("{shot}.png"))).ok();
                return Err(e);
            }
        };
        for (k, it) in items.iter().enumerate() {
            self.emit(
                "item",
                json!({ "project": plan.project, "item": it.view(&plan.project), "index": index + k }),
            );
        }
        self.emit("project", proj.view_list());
        self.update_job(job, |j| j.shot = Some(shot.clone()));
        for it in items {
            self.spawn_process(plan.project.clone(), it.id);
        }
        Ok(())
    }

    /// Run `detect` on a small copy of a scan; fail when the glass was empty.
    async fn discard_if_empty(&self, r: ScanResult) -> Result<ScanResult> {
        if !self.worker_available().await {
            return Ok(r);
        }
        let check = self.store.root.join("check.png");
        let path = check.clone();
        let (r, small_dpi) = tokio::task::spawn_blocking(move || -> Result<(ScanResult, u32)> {
            let f = (r.dpi / 75).max(1);
            let small = downscale(&r.image, f);
            let small_dpi = (r.dpi / f).max(1);
            write_png(&path, &small, small_dpi)?;
            Ok((r, small_dpi))
        })
        .await??;
        let d = self.worker.detect(&check, small_dpi).await;
        std::fs::remove_file(&check).ok();
        match d {
            Ok(d) if d.layout == "empty" => {
                bail!("nothing on the glass: scan discarded")
            }
            Ok(_) => Ok(r),
            Err(e) => {
                tracing::warn!("empty check failed, keeping the scan: {e:#}");
                Ok(r)
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // buttons

    pub fn on_button(self: &Arc<Self>, n: u32) {
        let action = self
            .settings
            .lock()
            .unwrap()
            .buttons
            .get(&n.to_string())
            .copied()
            .unwrap_or(ButtonAction::None);
        // always reported, also for "none": the UI learns buttons from these events
        self.emit("button", json!({ "button": n, "action": action }));
        let preset = match action {
            ButtonAction::None => return,
            ButtonAction::Preview => {
                if let Err(e) = self.start_preview(None) {
                    self.button_error(n, e);
                }
                return;
            }
            ButtonAction::Document => Preset::Document,
            ButtonAction::Photos => Preset::Photos,
            ButtonAction::Raw => Preset::Raw,
        };
        if self.busy() {
            self.error(format!("Scanner busy: button {n} ignored"));
            return;
        }
        let app = self.clone();
        tokio::spawn(async move {
            if let Err(e) = app.button_scan(preset).await {
                app.button_error(n, e);
            }
        });
    }

    fn button_error(&self, n: u32, e: anyhow::Error) {
        if e.is::<Busy>() {
            self.error(format!("Scanner busy: button {n} ignored"));
        } else {
            self.error(format!("Button {n}: {e:#}"));
        }
    }

    async fn button_scan(self: &Arc<Self>, preset: Preset) -> Result<()> {
        let project = self.ensure_active(preset)?;
        let full = [0.0, 0.0, 1.0, 1.0];
        let body = match preset {
            // what lies on the glass now is unknown: preview first, then scan the photos found
            Preset::Photos => {
                let job = self.begin_job("preview", None, 75, full)?;
                let (res, info) = match self.run_preview(&job.job, 75).await {
                    Ok(i) => (Ok(()), Some(i)),
                    Err(e) => (Err(e), None),
                };
                self.end_job(&job.job, &res);
                // a failure was reported by end_job
                let Some(info) = info else { return Ok(()) };
                let regions: Vec<Region> = info
                    .regions
                    .into_iter()
                    .filter(|r| r.kind == RegionKind::Photo)
                    .collect();
                if regions.is_empty() {
                    bail!("no photos found on the glass");
                }
                ScanBody {
                    preset: Some(preset),
                    regions: Some(regions),
                    ..Default::default()
                }
            }
            // the worker crops the paper from the whole bed
            _ => ScanBody {
                preset: Some(preset),
                area: Some(full),
                ..Default::default()
            },
        };
        let mut plan = self.plan_scan(&project, body)?;
        plan.skip_if_empty = true;
        self.start_planned(plan)?;
        Ok(())
    }

    // -----------------------------------------------------------------------------------------
    // items

    fn remove_item_files(&self, project: &str, item: &Item, proj_after: &Project) {
        let dir = self.store.project_dir(project);
        if let Some(f) = &item.file {
            std::fs::remove_file(dir.join("items").join(f)).ok();
        }
        std::fs::remove_file(dir.join("thumbs").join(format!("{}.jpg", item.id))).ok();
        if !proj_after.items.iter().any(|p| p.shot == item.shot) {
            std::fs::remove_file(dir.join("raw").join(format!("{}.png", item.shot))).ok();
        }
    }

    pub fn delete_item(&self, project: &str, item: &str) -> Result<()> {
        let (proj, removed) = self.store.update(project, |p| {
            let i = p
                .items
                .iter()
                .position(|x| x.id == item)
                .ok_or_else(|| anyhow!("item not found"))?;
            Ok(p.items.remove(i))
        })?;
        self.runs.lock().unwrap().remove(item);
        self.remove_item_files(project, &removed, &proj);
        self.emit("item_deleted", json!({ "project": project, "item": item }));
        self.emit("project", proj.view_list());
        Ok(())
    }

    /// Run the worker for an item in the background.
    pub fn spawn_process(self: &Arc<Self>, project: String, item: String) {
        let app = self.clone();
        let (run, lock) = {
            let mut runs = self.runs.lock().unwrap();
            let e = runs.entry(item.clone()).or_default();
            e.0 += 1;
            (e.0, e.1.clone())
        };
        tokio::spawn(async move {
            // runs of one item never overlap, and a run that was superseded while it waited
            // is skipped: rotating 90° then 180° quickly must end with the 180° result
            let _one = lock.lock().await;
            if !app.is_latest_run(&item, run) {
                return;
            }
            if let Err(e) = app.process(&project, &item).await {
                if !app.is_latest_run(&item, run) {
                    return;
                }
                let msg = format!("{e:#}");
                tracing::warn!(project, item, "processing failed: {msg}");
                if let Ok((proj, _)) = app.store.update(&project, |p| {
                    let it = p.item_mut(&item)?;
                    it.state = ItemState::Error;
                    it.error = Some(msg.clone());
                    Ok(())
                }) {
                    if let Some(it) = proj.items.iter().find(|p| p.id == item) {
                        app.emit(
                            "item_updated",
                            json!({ "project": project, "item": it.view(&project) }),
                        );
                    }
                }
            }
        });
    }

    fn is_latest_run(&self, item: &str, run: u64) -> bool {
        self.runs.lock().unwrap().get(item).map(|e| e.0) == Some(run)
    }

    /// Worker capabilities, re-checked when it was unavailable (it may have been installed).
    async fn worker_available(&self) -> bool {
        if self.caps.lock().unwrap().available {
            return true;
        }
        let caps = self.worker.capabilities().await;
        let ok = caps.available;
        if ok {
            *self.caps.lock().unwrap() = caps;
            self.emit_status();
        }
        ok
    }

    async fn process(&self, project: &str, item_id: &str) -> Result<()> {
        let (proj, item) = self.store.update(project, |p| {
            let it = p.item_mut(item_id)?;
            it.state = ItemState::Processing;
            it.error = None;
            Ok(it.clone())
        })?;
        if let Some(it) = proj.items.iter().find(|p| p.id == item_id) {
            self.emit(
                "item_updated",
                json!({ "project": project, "item": it.view(project) }),
            );
        }
        if !self.worker_available().await {
            bail!("worker unavailable");
        }
        let color = item.color.unwrap_or_else(|| {
            self.settings
                .lock()
                .unwrap()
                .presets
                .get(item.kind.preset())
                .color
        });
        let dir = self.store.project_dir(project);
        let raw = dir.join("raw").join(format!("{}.png", item.shot));
        let work = dir.join("items").join(format!(".work-{}", store::new_id()));
        std::fs::create_dir_all(&work)?;
        let result = self
            .worker
            .process(ProcessJob {
                input: &raw,
                output_dir: &work,
                name: &item.id,
                kind: item.kind,
                corners: item.corners,
                color,
                rotation: item.rotation,
                dpi: item.shot_dpi,
            })
            .await;
        let out = match result {
            Ok(o) => o,
            Err(e) => {
                std::fs::remove_dir_all(&work).ok();
                return Err(e);
            }
        };
        let ext = match out.image.extension().and_then(|e| e.to_str()) {
            Some("png") => "png",
            _ => "jpg",
        };
        let file = format!("{}.{ext}", item.id);
        let still_there = self
            .store
            .get(project)
            .is_some_and(|p| p.items.iter().any(|x| x.id == item_id));
        if !still_there {
            // deleted while it was processed: drop the result
            std::fs::remove_dir_all(&work).ok();
            return Ok(());
        }
        let item_path = dir.join("items").join(&file);
        let thumb_path = dir.join("thumbs").join(format!("{}.jpg", item.id));
        let moved = std::fs::rename(&out.image, &item_path)
            .context("move result")
            .and_then(|_| std::fs::rename(&out.thumb, &thumb_path).context("move thumbnail"));
        std::fs::remove_dir_all(&work).ok();
        moved?;

        let updated = self.store.update(project, |p| {
            let it = p.item_mut(item_id)?;
            // daemon warnings (from the scan geometry) stay; worker warnings are replaced
            let mut warnings: Vec<String> = it
                .warnings
                .iter()
                .filter(|w| w.as_str() == "cut")
                .cloned()
                .collect();
            for w in &out.warnings {
                if !warnings.contains(w) {
                    warnings.push(w.clone());
                }
            }
            it.warnings = warnings;
            let old = it.file.replace(file.clone());
            it.state = ItemState::Ready;
            it.error = None;
            it.width = out.width;
            it.height = out.height;
            it.dpi = out.dpi.unwrap_or(it.shot_dpi);
            it.detected_corners = if it.corners.is_none() {
                out.corners
            } else {
                None
            };
            it.rev += 1;
            Ok(old)
        });
        let (proj, old_file) = match updated {
            Ok(v) => v,
            Err(e) => {
                std::fs::remove_file(&item_path).ok();
                std::fs::remove_file(&thumb_path).ok();
                return Err(e);
            }
        };
        if let Some(old) = old_file.filter(|o| o != &file) {
            std::fs::remove_file(dir.join("items").join(old)).ok();
        }
        if let Some(it) = proj.items.iter().find(|p| p.id == item_id) {
            self.emit(
                "item_updated",
                json!({ "project": project, "item": it.view(project) }),
            );
        }
        self.emit("project", proj.view_list());
        Ok(())
    }

    // -----------------------------------------------------------------------------------------
    // export

    pub fn start_export(self: &Arc<Self>, project: &str, req: ExportRequest) -> Result<String> {
        let mut proj = self
            .store
            .get(project)
            .ok_or_else(|| anyhow!("project not found"))?;
        if let Some(sel) = &req.items {
            for id in sel {
                if !proj.items.iter().any(|i| &i.id == id) {
                    bail!("item {id} not found in the project");
                }
            }
            proj.items.retain(|i| sel.contains(&i.id));
        }
        if proj.items.is_empty() {
            bail!("nothing to export");
        }
        if proj.items.iter().any(|p| p.state != ItemState::Ready) {
            bail!("some items are still processing or failed");
        }
        if req.format != "pdf" && req.format != "zip" {
            bail!("unknown export format (use pdf or zip)");
        }
        if req.format == "pdf" && req.ocr {
            let caps = self.caps.lock().unwrap();
            if !caps.ocr {
                bail!("OCR is not available (install ocrmypdf and tesseract)");
            }
            if let Some(l) = req
                .languages
                .iter()
                .find(|l| !caps.ocr_languages.contains(l))
            {
                bail!("OCR language '{l}' is not installed");
            }
        }
        self.prune_exports();
        let job = store::new_id();
        let ext = if req.format == "pdf" { "pdf" } else { "zip" };
        let filename = format!("{}.{ext}", safe_name(&proj.name));
        let j = ExportJob {
            job: job.clone(),
            project: project.into(),
            state: "running",
            progress: 0.0,
            download: None,
            error: None,
            file: None,
            filename,
            finished: None,
        };
        self.exports.lock().unwrap().insert(job.clone(), j.clone());
        self.emit("export", &j);
        let app = self.clone();
        let jid = job.clone();
        tokio::spawn(async move {
            let res = app.run_export(&jid, &proj, &req).await;
            let mut exports = app.exports.lock().unwrap();
            if let Some(j) = exports.get_mut(&jid) {
                match res {
                    Ok(file) => {
                        j.state = "done";
                        j.progress = 1.0;
                        j.file = Some(file);
                        j.download = Some(format!("/api/exports/{jid}/download"));
                    }
                    Err(e) => {
                        j.state = "error";
                        j.error = Some(format!("{e:#}"));
                        for ext in ["pdf", "zip", "pages.json", "pdf.ocr.tmp.pdf"] {
                            let f = app.store.root.join("exports").join(format!("{jid}.{ext}"));
                            std::fs::remove_file(f).ok();
                        }
                    }
                }
                j.finished = Some(Instant::now());
                let _ = app.events.send(Event {
                    name: "export",
                    data: serde_json::to_value(&*j).unwrap_or(Value::Null),
                });
            }
        });
        Ok(job)
    }

    /// Forget finished exports older than [`EXPORT_TTL`] and delete their files.
    fn prune_exports(&self) {
        self.exports.lock().unwrap().retain(|_, j| {
            let keep = j.finished.is_none_or(|t| t.elapsed() < EXPORT_TTL);
            if !keep {
                if let Some(f) = &j.file {
                    std::fs::remove_file(f).ok();
                }
            }
            keep
        });
    }

    fn export_progress(&self, job: &str, p: f32) {
        let mut ex = self.exports.lock().unwrap();
        if let Some(j) = ex.get_mut(job) {
            j.progress = p.clamp(0.0, 0.99);
            let _ = self.events.send(Event {
                name: "export",
                data: serde_json::to_value(&*j).unwrap_or(Value::Null),
            });
        }
    }

    async fn run_export(
        self: &Arc<Self>,
        job: &str,
        proj: &Project,
        req: &ExportRequest,
    ) -> Result<PathBuf> {
        let dir = self.store.root.join("exports");
        std::fs::create_dir_all(&dir)?;
        let pdir = self.store.project_dir(&proj.id);
        if req.format == "pdf" {
            let files: Vec<PathBuf> = proj
                .items
                .iter()
                .filter_map(|p| p.file.as_ref().map(|f| pdir.join("items").join(f)))
                .collect();
            let out = dir.join(format!("{job}.pdf"));
            let langs = req.ocr.then(|| req.languages.clone());
            self.worker
                .export_pdf(&files, &out, &proj.name, langs.as_deref(), |p| {
                    self.export_progress(job, p)
                })
                .await?;
            Ok(out)
        } else {
            let out = dir.join(format!("{job}.zip"));
            let proj = proj.clone();
            let include_raw = req.raw;
            let out2 = out.clone();
            let job_id = job.to_string();
            let app = self.clone();
            tokio::task::spawn_blocking(move || {
                write_zip(&out2, &proj, &pdir, include_raw, |p| {
                    app.export_progress(&job_id, p)
                })
            })
            .await??;
            Ok(out)
        }
    }
}

/// Resolution to scan a preview at. Low resolutions are not always fastest: the LiDE 400
/// needs 16.5 s for the bed at 75 dpi but 9.5 s at 150 dpi (its sensor works at >= 300 dpi
/// and the motor runs slowly for 75). So scan at 150 dpi and scale down.
pub fn preview_scan_dpi(supported: &[u32], dpi: u32) -> u32 {
    if dpi < 150 && 150 % dpi == 0 && supported.contains(&150) {
        150
    } else {
        dpi
    }
}

/// Box-filter downscale by an integer factor.
pub fn downscale(img: &crate::image::RawImage, f: u32) -> crate::image::RawImage {
    let mut lv = crate::image::LiveView::new(img.width, img.channels, img.width / f);
    lv.update(&img.data, img.height as usize);
    lv.into_image()
}

/// A file name made from a project name.
pub fn safe_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .to_string();
    if s.is_empty() {
        "platen".into()
    } else {
        s
    }
}

fn write_zip(
    out: &std::path::Path,
    proj: &Project,
    pdir: &std::path::Path,
    include_raw: bool,
    progress: impl Fn(f32),
) -> Result<()> {
    use std::io::Write;
    let f = std::fs::File::create(out)?;
    let mut z = zip::ZipWriter::new(f);
    let now = now_local();
    let mtime = zip::DateTime::from_date_and_time(
        now.year() as u16,
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
    )
    .unwrap_or_default();
    // images are already compressed: store them
    let stored = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .last_modified_time(mtime)
        .large_file(true);
    let deflate = zip::write::SimpleFileOptions::default().last_modified_time(mtime);
    let total = proj.items.len().max(1) as f32;
    let mut entries = Vec::new();
    for (i, p) in proj.items.iter().enumerate() {
        let Some(file) = &p.file else { continue };
        let ext = file.rsplit('.').next().unwrap_or("jpg");
        let name = format!("{:04}.{ext}", i + 1);
        z.start_file(&name, stored)?;
        std::io::copy(
            &mut std::fs::File::open(pdir.join("items").join(file))?,
            &mut z,
        )?;
        entries.push(json!({
            "file": name, "id": p.id, "kind": p.kind, "shot": p.shot, "rotation": p.rotation,
            "dpi": p.dpi, "width": p.width, "height": p.height, "corners": p.corners,
            "raw": include_raw.then(|| format!("raw/{}.png", p.shot)),
        }));
        progress((i + 1) as f32 / total * if include_raw { 0.5 } else { 1.0 });
    }
    if include_raw {
        // raw PNGs are already deflated: store them
        let mut seen = std::collections::HashSet::new();
        for (i, p) in proj.items.iter().enumerate() {
            if seen.insert(p.shot.clone()) {
                z.start_file(format!("raw/{}.png", p.shot), stored)?;
                std::io::copy(
                    &mut std::fs::File::open(pdir.join("raw").join(format!("{}.png", p.shot)))?,
                    &mut z,
                )?;
            }
            progress(0.5 + (i + 1) as f32 / total * 0.5);
        }
    }
    z.start_file("platen.json", deflate)?;
    let manifest = json!({
        "format": "platen-project/1",
        "name": proj.name, "created": proj.created, "preset": proj.preset,
        "generator": format!("platen {}", env!("CARGO_PKG_VERSION")),
        "items": entries,
    });
    z.write_all(&serde_json::to_vec_pretty(&manifest)?)?;
    z.finish()?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// background tasks

/// Hardware buttons -> actions.
pub fn spawn_buttons(app: Shared) {
    tokio::spawn(async move {
        let mut rx = app.scanner.events.subscribe();
        loop {
            match rx.recv().await {
                Ok(ScannerEvent::Button(n)) => app.on_button(n),
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return,
            }
        }
    });
}

/// Forward scanner info changes (connect, disconnect) as status events.
pub fn spawn_status(app: Shared) {
    tokio::spawn(async move {
        let mut info = app.scanner.info.clone();
        while info.changed().await.is_ok() {
            app.emit_status();
        }
    });
}

/// Retry items that were interrupted by a restart.
pub fn resume_interrupted(app: &Shared) {
    for p in app.store.list() {
        // half-finished worker output of a crash
        if let Ok(rd) = std::fs::read_dir(app.store.project_dir(&p.id).join("items")) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with(".work-") {
                    std::fs::remove_dir_all(e.path()).ok();
                }
            }
        }
        // leftovers of an interrupted raw write
        if let Ok(rd) = std::fs::read_dir(app.store.project_dir(&p.id).join("raw")) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().ends_with(".tmp") {
                    std::fs::remove_file(e.path()).ok();
                }
            }
        }
        for it in &p.items {
            if it.state == ItemState::Error && it.error.as_deref() == Some("interrupted") {
                app.spawn_process(p.id.clone(), it.id.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_merge() {
        let mut s = Settings::default();
        merge_settings(
            &mut s,
            &json!({"orientation": 0, "presets": {"photos": {"dpi": 1200}}, "buttons": {"3": "none"}}),
        )
        .unwrap();
        assert_eq!(s.orientation, 0);
        assert_eq!(s.presets.photos.dpi, 1200);
        assert_eq!(s.presets.photos.color, ColorMode::Color);
        assert_eq!(s.buttons["1"], ButtonAction::Document);
        assert_eq!(s.buttons["3"], ButtonAction::None);
        // invalid input changes nothing
        let before = s.clone();
        assert!(merge_settings(&mut s, &json!({"orientation": 90})).is_err());
        assert!(merge_settings(
            &mut s,
            &json!({"auto_preview": false, "buttons": {"x": "raw"}})
        )
        .is_err());
        assert!(
            merge_settings(&mut s, &json!({"presets": {"photos": {"color": "sepia"}}})).is_err()
        );
        assert!(merge_settings(&mut s, &json!({"bogus": 1})).is_err());
        assert_eq!(s.auto_preview, before.auto_preview);
        let v = settings_view(&s);
        assert_eq!(v["presets"]["document"]["color"], "color");
        assert!(v.get("active_project").is_none());
    }

    #[test]
    fn preview_resolution() {
        let lide = [75, 150, 300, 600];
        assert_eq!(preview_scan_dpi(&lide, 75), 150);
        assert_eq!(preview_scan_dpi(&lide, 150), 150);
        assert_eq!(preview_scan_dpi(&[75, 300], 75), 75);
        assert_eq!(preview_scan_dpi(&lide, 100), 100);
        let img = crate::image::RawImage {
            width: 1276,
            height: 1754,
            channels: 3,
            data: vec![7; 1276 * 1754 * 3],
        };
        let d = downscale(&img, 2);
        assert_eq!((d.width, d.height), (638, 877));
        assert_eq!(d.data.len(), 638 * 877 * 3);
    }

    #[test]
    fn names() {
        assert_eq!(safe_name("Urlaub 1998/99"), "Urlaub 1998_99");
        assert_eq!(safe_name("  "), "platen");
    }
}
