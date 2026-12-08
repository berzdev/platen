//! The scanner thread: owns SANE (which is not thread-safe) and the open device.
//!
//! * Commands arrive over a channel ([`Cmd::Scan`]); a scan reports progress and a growing,
//!   downscaled live JPEG through a callback and replies with the whole image.
//! * Cancel is an [`AtomicBool`] checked between `sane_read` calls (then `sane_cancel`).
//! * While idle it polls the hardware buttons (~every 300 ms) and, while disconnected, looks
//!   for the scanner again every 5 s (`sane_exit` + `sane_init` refresh the device list).

use crate::image::{convert_line, LiveView, RawImage};
use crate::sane::{self, Constraint, Device, DeviceEntry, Read, Sane, SaneError, ValueType};
use anyhow::{anyhow, bail, Result};
use bytes::Bytes;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, oneshot, watch};

const RETRY: Duration = Duration::from_secs(5);
const RETRY_NO_SANE: Duration = Duration::from_secs(30);
const BUTTON_POLL: Duration = Duration::from_millis(300);
/// Largest image we buffer (RGB 8 bit): 1 GiB ≈ A4 at ~1700 dpi.
const MAX_IMAGE_BYTES: u64 = 1 << 30;
/// Live view width limit (docs/api.md)
const LIVE_WIDTH: u32 = 1200;

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct ScannerInfo {
    pub connected: bool,
    pub busy: bool,
    pub id: Option<String>,
    pub vendor: Option<String>,
    pub model: Option<String>,
    pub kind: Option<String>,
    pub resolutions: Vec<u32>,
    pub modes: Vec<String>,
    pub bed_mm: [f64; 2],
    pub buttons: u32,
    /// names of the buttons, if known for the model ("1" -> "PDF")
    pub button_labels: BTreeMap<String, String>,
    /// why there is no scanner (SANE missing, nothing found), for the UI
    pub message: Option<String>,
    pub sane_version: Option<String>,
}

#[derive(Debug, Clone)]
pub enum ScannerEvent {
    /// A hardware button, numbered as in settings (`"1"`, `"2"`, …).
    Button(u32),
}

pub struct Progress {
    /// 0..1 of the scanning phase
    pub fraction: f32,
    /// a new live JPEG, when one was made
    pub live: Option<Bytes>,
}

pub struct ScanRequest {
    pub dpi: u32,
    /// fractions of the bed: x0, y0, x1, y1
    pub area: [f64; 4],
    pub gray: bool,
    pub progress: Box<dyn FnMut(Progress) + Send>,
}

pub struct ScanResult {
    pub image: RawImage,
    pub dpi: u32,
    /// what was actually scanned, fractions of the bed
    pub area: [f64; 4],
}

/// The scan was cancelled by the user.
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}

pub enum Cmd {
    Scan(ScanRequest, oneshot::Sender<Result<ScanResult>>),
}

#[derive(Clone)]
pub struct Scanner {
    pub info: watch::Receiver<ScannerInfo>,
    pub events: broadcast::Sender<ScannerEvent>,
    cmd: mpsc::Sender<Cmd>,
    cancel: Arc<AtomicBool>,
}

impl Scanner {
    pub async fn scan(&self, req: ScanRequest) -> Result<ScanResult> {
        self.cancel.store(false, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.cmd
            .send(Cmd::Scan(req, tx))
            .map_err(|_| anyhow!("scanner thread gone"))?;
        rx.await.map_err(|_| anyhow!("scanner thread gone"))?
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

pub fn start(pinned: Option<String>) -> Scanner {
    let (info_tx, info) = watch::channel(ScannerInfo {
        message: Some("looking for a scanner".into()),
        ..Default::default()
    });
    let (events, _) = broadcast::channel(16);
    let (cmd, cmd_rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let s = Scanner {
        info,
        events: events.clone(),
        cmd,
        cancel: cancel.clone(),
    };
    std::thread::Builder::new()
        .name("scanner".into())
        .spawn(move || {
            Thread {
                pinned,
                info: info_tx,
                events,
                cancel,
                sane: None,
                dev: None,
            }
            .run(cmd_rx)
        })
        .expect("spawn scanner thread");
    s
}

// ---------------------------------------------------------------------------------------------

/// What we learned about the open device.
struct Open {
    dev: Device,
    entry: DeviceEntry,
    color_mode: Option<String>,
    gray_mode: Option<String>,
    resolutions: Vec<u32>,
    /// bed origin and size in mm (from the tl/br ranges)
    origin: [f64; 2],
    bed: [f64; 2],
    buttons: Buttons,
}

/// How a backend reports hardware buttons.
#[derive(Default)]
struct Buttons {
    /// (button number, option name) of `button-N` options
    options: Vec<(u32, String)>,
    /// pixma: `button-update` must be pressed to poll; values latch until the handle is reopened
    update: bool,
    /// pixma: `target` tells which physical button it was
    target: bool,
    /// model table: target value -> (button number, label)
    target_map: &'static [(i32, u32, &'static str)],
    last: Vec<i32>,
    polls: u64,
    last_log: Option<Instant>,
}

/// Canon CanoScan LiDE 400 (pixma): `target` per physical button (sane-backends pixma_mp150.c:
/// 01 copy, 02 auto scan, 03 send, 05 PDF (start), 06 PDF finish; the backend sets `button-2`
/// only for 06). Numbered left to right as on the device.
const LIDE400: &[(i32, u32, &str)] = &[
    (5, 1, "PDF"),
    (2, 2, "AUTO SCAN"),
    (1, 3, "COPY"),
    (3, 4, "SEND"),
    (6, 5, "FINISH"),
];
/// LiDE 300: same as the 400 without the finish button (03 is `button-2`).
const LIDE300: &[(i32, u32, &str)] = &[
    (5, 1, "PDF"),
    (2, 2, "AUTO SCAN"),
    (1, 3, "COPY"),
    (3, 4, "SEND"),
];

impl Buttons {
    fn detect(dev: &Device, entry: &DeviceEntry) -> Buttons {
        let mut options: Vec<(u32, String)> = dev
            .options
            .iter()
            .filter(|o| matches!(o.kind, ValueType::Int | ValueType::Bool) && o.size <= 4)
            .filter_map(|o| {
                let n: u32 = o.name.strip_prefix("button-")?.parse().ok()?;
                (1..=32).contains(&n).then(|| (n, o.name.clone()))
            })
            .collect();
        options.sort();
        let update = dev
            .option("button-update")
            .is_some_and(|o| o.kind == ValueType::Button);
        let target = dev.option("target").is_some();
        let pixma = entry.name.starts_with("pixma:");
        let target_map: &'static [(i32, u32, &'static str)] =
            if pixma && target && entry.model.contains("LiDE 400") {
                LIDE400
            } else if pixma && target && entry.model.contains("LiDE 300") {
                LIDE300
            } else {
                &[]
            };
        Buttons {
            last: vec![0; options.len()],
            options,
            update,
            target,
            target_map,
            ..Default::default()
        }
    }

    fn count(&self) -> u32 {
        if !self.target_map.is_empty() {
            self.target_map.len() as u32
        } else {
            self.options.iter().map(|o| o.0).max().unwrap_or(0)
        }
    }

    fn labels(&self) -> BTreeMap<String, String> {
        self.target_map
            .iter()
            .map(|(_, n, l)| (n.to_string(), l.to_string()))
            .collect()
    }

    /// Which button number a press of `button-N` with this `target` value means.
    fn number(&self, option_number: u32, target: i32) -> u32 {
        // the low nibble is the button (pixma keeps it in the event's target byte)
        let t = target & 0x0f;
        if let Some((_, n, _)) = self.target_map.iter().find(|(v, _, _)| *v == t) {
            return *n;
        }
        option_number
    }
}

struct Thread {
    pinned: Option<String>,
    info: watch::Sender<ScannerInfo>,
    events: broadcast::Sender<ScannerEvent>,
    cancel: Arc<AtomicBool>,
    sane: Option<Sane>,
    dev: Option<Open>,
}

impl Thread {
    fn run(mut self, rx: mpsc::Receiver<Cmd>) {
        let mut next_try = Instant::now();
        loop {
            let timeout = match &self.dev {
                Some(o) if !o.buttons.options.is_empty() => BUTTON_POLL,
                Some(_) => Duration::from_secs(3600),
                None => next_try.saturating_duration_since(Instant::now()),
            };
            match rx.recv_timeout(timeout) {
                Ok(Cmd::Scan(req, reply)) => {
                    if self.dev.is_none() {
                        next_try = self.connect();
                    }
                    let r = self.scan(req);
                    let _ = reply.send(r);
                }
                Err(RecvTimeoutError::Timeout) => {
                    if self.dev.is_none() {
                        if Instant::now() >= next_try {
                            next_try = self.connect();
                        }
                    } else {
                        self.poll_buttons();
                        if self.dev.is_none() {
                            next_try = Instant::now() + RETRY;
                        }
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        self.dev = None;
        if let Some(s) = &mut self.sane {
            s.exit();
        }
    }

    fn set_info(&self, f: impl FnOnce(&mut ScannerInfo)) {
        self.info.send_if_modified(|i| {
            let old = i.clone();
            f(i);
            *i != old
        });
    }

    fn disconnected(&mut self, why: String) {
        if let Some(o) = self.dev.take() {
            tracing::warn!(device = o.entry.name, "scanner lost: {why}");
        }
        let version = self.sane.as_ref().map(|s| s.version.clone());
        self.info.send_replace(ScannerInfo {
            message: Some(why),
            sane_version: version,
            ..Default::default()
        });
    }

    /// Look for the scanner. Returns when to try again.
    fn connect(&mut self) -> Instant {
        if self.sane.is_none() {
            match Sane::load() {
                Ok(s) => self.sane = Some(s),
                Err(e) => {
                    let msg = format!("SANE is not installed (libsane.so.1 not found: {e})");
                    if self.info.borrow().message.as_deref() != Some(msg.as_str()) {
                        tracing::warn!("{msg}");
                    }
                    self.set_info(|i| i.message = Some(msg));
                    return Instant::now() + RETRY_NO_SANE;
                }
            }
        }
        let t0 = Instant::now();
        let r = self.try_open();
        match r {
            Ok(Some(o)) => {
                tracing::info!(
                    device = o.entry.name,
                    model = o.entry.model,
                    resolutions = ?o.resolutions,
                    bed_mm = ?o.bed,
                    buttons = o.buttons.count(),
                    ms = t0.elapsed().as_millis() as u64,
                    "scanner connected"
                );
                let info = ScannerInfo {
                    connected: true,
                    busy: false,
                    id: Some(o.entry.name.clone()),
                    vendor: Some(o.entry.vendor.clone()),
                    model: Some(o.entry.model.clone()),
                    kind: Some(o.entry.kind.clone()),
                    resolutions: o.resolutions.clone(),
                    modes: [("color", &o.color_mode), ("gray", &o.gray_mode)]
                        .iter()
                        .filter(|(_, m)| m.is_some())
                        .map(|(n, _)| n.to_string())
                        .collect(),
                    bed_mm: [round1(o.bed[0]), round1(o.bed[1])],
                    buttons: o.buttons.count(),
                    button_labels: o.buttons.labels(),
                    message: None,
                    sane_version: self.sane.as_ref().map(|s| s.version.clone()),
                };
                self.dev = Some(o);
                self.info.send_replace(info);
            }
            Ok(None) => {
                let msg = match &self.pinned {
                    Some(p) => format!("scanner {p} not found"),
                    None => "no scanner found".to_string(),
                };
                tracing::debug!(ms = t0.elapsed().as_millis() as u64, "{msg}");
                let version = self.sane.as_ref().map(|s| s.version.clone());
                self.set_info(|i| {
                    i.message = Some(msg);
                    i.sane_version = version;
                });
            }
            Err(e) => {
                tracing::debug!("opening the scanner failed: {e:#}");
                self.set_info(|i| i.message = Some(format!("{e:#}")));
            }
        }
        Instant::now() + RETRY
    }

    fn try_open(&mut self) -> Result<Option<Open>> {
        let sane = self
            .sane
            .as_mut()
            .ok_or_else(|| anyhow!("SANE not loaded"))?;
        // a fresh init refreshes the device list (hotplug)
        sane.exit();
        sane.init()?;
        let list = sane.devices()?;
        tracing::debug!(devices = ?list.iter().map(|d| &d.name).collect::<Vec<_>>(), "SANE devices");
        let Some(entry) = sane::choose_device(&list, self.pinned.as_deref()).cloned() else {
            return Ok(None);
        };
        let dev = sane.open(&entry.name)?;
        log_options(&dev);
        Ok(Some(describe(dev, entry)?))
    }

    fn scan(&mut self, mut req: ScanRequest) -> Result<ScanResult> {
        self.info.send_modify(|i| i.busy = true);
        let mut r = self.scan_once(&mut req);
        if let Err(e) = &r {
            if let Some(se) = e.downcast_ref::<SaneError>() {
                // the handle may be stale (scanner unplugged and replugged while idle: pixma's
                // button polling does not notice). Reopen; when it failed before any image
                // data, try once more.
                let before_data = !se.message.starts_with("sane_read");
                self.disconnected(format!("{se}"));
                self.connect();
                if before_data && self.dev.is_some() {
                    tracing::info!("retrying the scan after reopening the scanner");
                    r = self.scan_once(&mut req);
                }
            }
        }
        self.info.send_modify(|i| i.busy = false);
        // button values latched during the scan are not presses
        if let Some(o) = self.dev.as_mut() {
            o.buttons.last.iter_mut().for_each(|v| *v = -1);
        }
        r
    }

    fn scan_once(&mut self, req: &mut ScanRequest) -> Result<ScanResult> {
        let Some(o) = self.dev.as_mut() else {
            let msg = self.info.borrow().message.clone();
            bail!("no scanner connected ({})", msg.unwrap_or_default());
        };
        do_scan(o, req, &self.cancel)
    }

    fn poll_buttons(&mut self) {
        let Some(o) = self.dev.as_mut() else { return };
        let t0 = Instant::now();
        let b = &mut o.buttons;
        let res = (|| -> Result<(Vec<i32>, i32, i32), SaneError> {
            if b.update {
                o.dev.press("button-update")?;
            }
            let mut vals = Vec::with_capacity(b.options.len());
            for (_, name) in &b.options {
                vals.push(o.dev.get_number(name)? as i32);
            }
            let target = if b.target {
                o.dev.get_number("target").unwrap_or(0.0) as i32
            } else {
                0
            };
            let original = if b.target {
                o.dev.get_number("original").unwrap_or(0.0) as i32
            } else {
                0
            };
            Ok((vals, target, original))
        })();
        let (vals, target, original) = match res {
            Ok(v) => v,
            Err(e) => {
                if e.is_fatal() {
                    self.disconnected(format!("{e}"));
                } else {
                    tracing::debug!("button poll: {e}");
                }
                return;
            }
        };
        b.polls += 1;
        let changed = vals != b.last;
        if changed
            || b.last_log
                .is_none_or(|t| t.elapsed() > Duration::from_secs(10))
        {
            b.last_log = Some(Instant::now());
            tracing::debug!(
                polls = b.polls,
                ms = t0.elapsed().as_millis() as u64,
                values = ?b.options.iter().map(|o| o.1.as_str()).zip(vals.iter()).collect::<Vec<_>>(),
                target,
                original,
                "button poll"
            );
        }
        let mut pressed = Vec::new();
        let mut latched = false;
        for (k, (&v, &old)) in vals.iter().zip(b.last.iter()).enumerate() {
            if v != 0 && old == 0 {
                pressed.push(b.number(b.options[k].0, target));
            } else if v != 0 && old == -1 {
                // first poll after a scan: a value latched during the scan is not a new press
                latched = true;
            }
        }
        b.last = vals;
        if pressed.is_empty() {
            if latched && b.update {
                self.reopen();
            }
            return;
        }
        for n in &pressed {
            tracing::info!(button = n, target, original, "hardware button pressed");
            let _ = self.events.send(ScannerEvent::Button(*n));
        }
        if b.update {
            // pixma latches button values (and `target`) until the handle is reopened
            self.reopen();
        }
    }

    fn reopen(&mut self) {
        let Some(o) = self.dev.take() else { return };
        let Open {
            dev,
            entry,
            buttons,
            ..
        } = o;
        drop(dev);
        let t0 = Instant::now();
        let r = self
            .sane
            .as_ref()
            .ok_or_else(|| anyhow!("SANE not loaded"))
            .and_then(|s| Ok(s.open(&entry.name)?))
            .and_then(|d| describe(d, entry.clone()));
        match r {
            Ok(mut o) => {
                tracing::debug!(ms = t0.elapsed().as_millis() as u64, "scanner reopened");
                o.buttons.polls = buttons.polls;
                o.buttons.last = vec![0; o.buttons.options.len()];
                self.dev = Some(o);
            }
            Err(e) => self.disconnected(format!("reopen failed: {e:#}")),
        }
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn log_options(dev: &Device) {
    for o in &dev.options {
        if o.kind == ValueType::Group {
            continue;
        }
        let value = match o.kind {
            ValueType::String if o.readable() && o.active() => dev.get_string(&o.name).ok(),
            ValueType::Int | ValueType::Fixed | ValueType::Bool
                if o.readable() && o.active() && o.size <= 4 =>
            {
                dev.get_number(&o.name).ok().map(|v| v.to_string())
            }
            _ => None,
        };
        tracing::debug!(
            option = o.name,
            title = o.title,
            kind = ?o.kind,
            unit = o.unit,
            cap = format!("{:#x}", o.cap),
            constraint = ?o.constraint,
            value = value.as_deref().unwrap_or("-"),
            "SANE option"
        );
    }
}

/// Standard resolutions offered when a backend only gives a range.
const STANDARD_DPI: &[u32] = &[50, 75, 100, 150, 200, 300, 400, 600, 1200, 2400, 4800, 9600];

fn describe(dev: Device, entry: DeviceEntry) -> Result<Open> {
    let resolutions = match dev.option("resolution").map(|o| &o.constraint) {
        Some(Constraint::WordList(v)) => {
            let mut r: Vec<u32> = v.iter().filter(|x| **x >= 1.0).map(|x| *x as u32).collect();
            r.sort();
            r.dedup();
            r
        }
        Some(Constraint::Range { min, max, .. }) => STANDARD_DPI
            .iter()
            .copied()
            .filter(|d| (*d as f64) >= *min && (*d as f64) <= *max)
            .collect(),
        _ => vec![],
    };
    let modes = match dev.option("mode").map(|o| &o.constraint) {
        Some(Constraint::StringList(l)) => l.clone(),
        _ => vec![],
    };
    let pick = |names: &[&str]| {
        modes
            .iter()
            .find(|m| names.iter().any(|n| m.eq_ignore_ascii_case(n)))
            .cloned()
    };
    let color_mode = pick(&["Color", "Colour", "RGB", "24bit Color"]);
    let gray_mode = pick(&["Gray", "Grey", "Grayscale", "8bit Gray"]);
    let range = |name: &str| match dev.option(name).map(|o| &o.constraint) {
        Some(Constraint::Range { min, max, .. }) => Some((*min, *max)),
        _ => None,
    };
    let (x0, x1) = range("br-x").ok_or_else(|| anyhow!("scanner has no scan area options"))?;
    let (y0, y1) = range("br-y").ok_or_else(|| anyhow!("scanner has no scan area options"))?;
    let origin = [
        range("tl-x").map(|r| r.0).unwrap_or(x0),
        range("tl-y").map(|r| r.0).unwrap_or(y0),
    ];
    let bed = [x1 - origin[0], y1 - origin[1]];
    if bed[0] <= 1.0 || bed[1] <= 1.0 {
        bail!("scanner reports an empty scan area");
    }
    let buttons = Buttons::detect(&dev, &entry);
    Ok(Open {
        dev,
        entry,
        color_mode,
        gray_mode,
        resolutions,
        origin,
        bed,
        buttons,
    })
}

/// The supported resolution nearest to `want` (ties: the higher one).
pub fn nearest_dpi(list: &[u32], want: u32) -> u32 {
    list.iter()
        .copied()
        .min_by_key(|&d| ((d as i64 - want as i64).abs(), std::cmp::Reverse(d)))
        .unwrap_or(want)
}

fn do_scan(o: &mut Open, req: &mut ScanRequest, cancel: &AtomicBool) -> Result<ScanResult> {
    let t0 = Instant::now();
    // mode first: some backends reset resolution and area when the mode changes
    let mode = if req.gray {
        o.gray_mode.clone().or(o.color_mode.clone())
    } else {
        o.color_mode.clone()
    };
    if let Some(m) = &mode {
        o.dev.set_string("mode", m)?;
    }
    let dpi = nearest_dpi(&o.resolutions, req.dpi);
    let dpi = o.dev.set_number("resolution", dpi as f64)?.0.round() as u32;
    // area in mm; set the top-left to the origin first so br is never left of tl
    let [ax0, ay0, ax1, ay1] = req.area;
    let mm = |f: f64, axis: usize| o.origin[axis] + f.clamp(0.0, 1.0) * o.bed[axis];
    let _ = o.dev.set_number("tl-x", o.origin[0]);
    let _ = o.dev.set_number("tl-y", o.origin[1]);
    let (brx, _) = o.dev.set_number("br-x", mm(ax1, 0))?;
    let (bry, _) = o.dev.set_number("br-y", mm(ay1, 1))?;
    let (tlx, _) = o.dev.set_number("tl-x", mm(ax0, 0))?;
    let (tly, _) = o.dev.set_number("tl-y", mm(ay0, 1))?;
    let est = o.dev.parameters()?;
    let est_bytes = est.pixels_per_line.max(0) as u64 * est.lines.max(0) as u64 * 3;
    if est_bytes > MAX_IMAGE_BYTES {
        bail!(
            "scan too large ({}×{} px): use a lower resolution or a smaller area",
            est.pixels_per_line,
            est.lines
        );
    }
    tracing::info!(
        dpi,
        mode = mode.as_deref().unwrap_or("-"),
        area_mm = ?[tlx, tly, brx, bry],
        est_px = ?[est.pixels_per_line, est.lines],
        "scan starting"
    );
    if cancel.load(Ordering::SeqCst) {
        return Err(Cancelled.into());
    }
    let r = read_frames(o, req, cancel);
    o.dev.cancel();
    let image = r?;
    let w_mm = image.width as f64 / dpi as f64 * 25.4;
    let h_mm = image.height as f64 / dpi as f64 * 25.4;
    let fx = |v: f64| (v - o.origin[0]) / o.bed[0];
    let fy = |v: f64| (v - o.origin[1]) / o.bed[1];
    let area = [fx(tlx), fy(tly), fx(tlx + w_mm), fy(tly + h_mm)];
    tracing::info!(
        width = image.width,
        height = image.height,
        channels = image.channels,
        secs = format!("{:.1}", t0.elapsed().as_secs_f32()),
        "scan done"
    );
    Ok(ScanResult { image, dpi, area })
}

fn read_frames(o: &mut Open, req: &mut ScanRequest, cancel: &AtomicBool) -> Result<RawImage> {
    let mut img: Option<RawImage> = None;
    let mut buf = vec![0u8; 256 * 1024];
    let mut line_out = Vec::new();
    let mut live: Option<LiveView> = None;
    let mut last_progress = Instant::now();
    let mut last_live = Instant::now();
    let mut frame_no = 0u32;
    loop {
        o.dev.start()?;
        let p = o.dev.parameters()?;
        let (frame_ch, channel_index) = match p.format {
            sane::ffi::SANE_FRAME_GRAY => (1usize, None),
            sane::ffi::SANE_FRAME_RGB => (3, None),
            sane::ffi::SANE_FRAME_RED => (1, Some(0usize)),
            sane::ffi::SANE_FRAME_GREEN => (1, Some(1)),
            sane::ffi::SANE_FRAME_BLUE => (1, Some(2)),
            f => bail!("unsupported frame format {f}"),
        };
        if p.pixels_per_line <= 0 || p.bytes_per_line <= 0 {
            bail!("scanner reported an empty image");
        }
        let width = p.pixels_per_line as u32;
        let bpl = p.bytes_per_line as usize;
        let samples = width as usize * frame_ch;
        let out_ch: u8 = if channel_index.is_some() || frame_ch == 3 {
            3
        } else {
            1
        };
        let three_pass = channel_index.is_some();
        let frames_total = if three_pass { 3.0 } else { 1.0 };
        let im = img.get_or_insert_with(|| RawImage {
            width,
            height: 0,
            channels: out_ch,
            data: Vec::with_capacity(if p.lines > 0 {
                (p.lines as usize * width as usize * out_ch as usize).min(MAX_IMAGE_BYTES as usize)
            } else {
                0
            }),
        });
        if im.width != width {
            bail!("frames of different widths");
        }
        if live.is_none() {
            live = Some(LiveView::new(width, out_ch, LIVE_WIDTH));
        }
        let expected_lines = if p.lines > 0 {
            p.lines as f32
        } else {
            // unknown (-1): estimate from the area
            ((req.area[3] - req.area[1]) * o.bed[1] / 25.4 * req.dpi as f64).max(1.0) as f32
        };
        let mut row = 0usize;
        let mut pending: Vec<u8> = Vec::with_capacity(bpl);
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(Cancelled.into());
            }
            let n = match o.dev.read(&mut buf)? {
                Read::Eof => break,
                Read::Data(n) => n,
            };
            let mut chunk = &buf[..n];
            while !chunk.is_empty() {
                let take = (bpl - pending.len()).min(chunk.len());
                pending.extend_from_slice(&chunk[..take]);
                chunk = &chunk[take..];
                if pending.len() < bpl {
                    continue;
                }
                convert_line(&pending, p.depth, samples, &mut line_out)?;
                pending.clear();
                match channel_index {
                    None => {
                        if (im.data.len() + line_out.len()) as u64 > MAX_IMAGE_BYTES {
                            bail!("scan too large");
                        }
                        im.data.extend_from_slice(&line_out);
                        im.height += 1;
                    }
                    Some(c) => {
                        if frame_no == 0 || row >= im.height as usize {
                            if (im.data.len() + samples * 3) as u64 > MAX_IMAGE_BYTES {
                                bail!("scan too large");
                            }
                            im.data.extend(std::iter::repeat_n(0, samples * 3));
                            im.height += 1;
                        }
                        let base = row * samples * 3;
                        for (x, v) in line_out.iter().enumerate() {
                            im.data[base + x * 3 + c] = *v;
                        }
                    }
                }
                row += 1;
            }
            if last_progress.elapsed() >= Duration::from_millis(250) {
                last_progress = Instant::now();
                let mut live_jpeg = None;
                if last_live.elapsed() >= Duration::from_millis(500) {
                    last_live = Instant::now();
                    if let Some(lv) = live.as_mut() {
                        if !three_pass || frame_no == 0 {
                            lv.update(&im.data, im.height as usize);
                        }
                        live_jpeg = lv.jpeg().map(Bytes::from);
                    }
                }
                let frac =
                    (frame_no as f32 + (row as f32 / expected_lines).min(1.0)) / frames_total;
                (req.progress)(Progress {
                    fraction: frac.min(0.999),
                    live: live_jpeg,
                });
            }
        }
        frame_no += 1;
        if p.last_frame != 0 || frame_no >= 3 {
            break;
        }
    }
    let im = img.ok_or_else(|| anyhow!("no image data"))?;
    if im.height == 0 {
        bail!("scanner delivered no image data");
    }
    (req.progress)(Progress {
        fraction: 1.0,
        live: None,
    });
    Ok(im)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_resolution() {
        let l = [75, 150, 300, 600, 1200];
        assert_eq!(nearest_dpi(&l, 300), 300);
        assert_eq!(nearest_dpi(&l, 400), 300);
        assert_eq!(nearest_dpi(&l, 450), 600); // tie -> higher
        assert_eq!(nearest_dpi(&l, 10), 75);
        assert_eq!(nearest_dpi(&l, 9999), 1200);
        assert_eq!(nearest_dpi(&[], 300), 300);
    }

    #[test]
    fn lide400_buttons() {
        let b = Buttons {
            options: vec![(1, "button-1".into()), (2, "button-2".into())],
            update: true,
            target: true,
            target_map: LIDE400,
            ..Default::default()
        };
        assert_eq!(b.count(), 5);
        assert_eq!(b.number(1, 5), 1);
        assert_eq!(b.number(1, 2), 2);
        assert_eq!(b.number(2, 6), 5);
        assert_eq!(b.number(2, 0), 2); // unknown target: the option's number
        assert_eq!(b.labels()["1"], "PDF");
    }
}
