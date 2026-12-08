//! Projects on disk.
//!
//! ```text
//! <data>/projects/<project>/project.json    metadata + item list (atomic writes)
//! <data>/projects/<project>/raw/<shot>.png   lossless scan (archival master, dpi in pHYs)
//! <data>/projects/<project>/items/<item>.{jpg,png}
//! <data>/projects/<project>/thumbs/<item>.jpg
//! <data>/preview.png, preview.jpg, preview.json   latest preview and its regions
//! <data>/settings.json
//! ```
//! Raw shots are written before items are created, so a crash never loses a scan.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ColorMode {
    Color,
    Gray,
    Bw,
    Original,
}

impl ColorMode {
    /// Scan in gray (smaller, faster) when the result is gray or black & white anyway.
    pub fn scan_gray(self) -> bool {
        matches!(self, ColorMode::Gray | ColorMode::Bw)
    }
    pub fn as_str(self) -> &'static str {
        match self {
            ColorMode::Color => "color",
            ColorMode::Gray => "gray",
            ColorMode::Bw => "bw",
            ColorMode::Original => "original",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    Document,
    Photos,
    Raw,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Photo,
    Document,
    Raw,
}

impl ItemKind {
    pub fn preset(self) -> Preset {
        match self {
            ItemKind::Photo => Preset::Photos,
            ItemKind::Document => Preset::Document,
            ItemKind::Raw => Preset::Raw,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            ItemKind::Photo => "photo",
            ItemKind::Document => "document",
            ItemKind::Raw => "raw",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ItemState {
    Processing,
    Ready,
    Error,
}

pub type Corners = [[f32; 2]; 4];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub shot: String,
    pub kind: ItemKind,
    pub created: String,
    pub state: ItemState,
    pub error: Option<String>,
    /// region inside the shot (fractions of the shot image); None = whole shot / automatic
    pub corners: Option<Corners>,
    pub rotation: u16,
    /// None = preset default
    pub color: Option<ColorMode>,
    /// of the result image
    pub dpi: u32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub warnings: Vec<String>,
    pub rev: u32,
    /// file name inside items/ (e.g. "abc.jpg"); None until processed
    pub file: Option<String>,
    /// resolution of the raw shot
    pub shot_dpi: u32,
    /// corners the worker found itself (documents without manual corners)
    #[serde(default)]
    pub detected_corners: Option<Corners>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub created: String,
    pub updated: String,
    pub preset: Preset,
    pub items: Vec<Item>,
}

/// Item as sent to clients (adds URLs, hides internal fields).
#[derive(Debug, Clone, Serialize)]
pub struct ItemView {
    pub id: String,
    pub shot: String,
    pub kind: ItemKind,
    pub created: String,
    pub state: ItemState,
    pub error: Option<String>,
    pub corners: Option<Corners>,
    pub detected_corners: Option<Corners>,
    pub rotation: u16,
    pub color: Option<ColorMode>,
    pub dpi: u32,
    pub width: u32,
    pub height: u32,
    pub warnings: Vec<String>,
    pub rev: u32,
    pub image: Option<String>,
    pub thumb: Option<String>,
    pub raw: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectView {
    pub id: String,
    pub name: String,
    pub created: String,
    pub updated: String,
    pub preset: Preset,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<ItemView>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<Option<String>>,
}

impl Item {
    pub fn view(&self, project: &str) -> ItemView {
        let base = format!("/files/{project}");
        ItemView {
            id: self.id.clone(),
            shot: self.shot.clone(),
            kind: self.kind,
            created: self.created.clone(),
            state: self.state,
            error: self.error.clone(),
            corners: self.corners,
            detected_corners: self.detected_corners,
            rotation: self.rotation,
            color: self.color,
            dpi: self.dpi,
            width: self.width,
            height: self.height,
            warnings: self.warnings.clone(),
            rev: self.rev,
            image: self
                .file
                .as_ref()
                .map(|f| format!("{base}/items/{f}?v={}", self.rev)),
            thumb: self
                .file
                .as_ref()
                .map(|_| format!("{base}/thumbs/{}.jpg?v={}", self.id, self.rev)),
            raw: format!("{base}/raw/{}.png", self.shot),
        }
    }
}

impl Project {
    pub fn view_full(&self) -> ProjectView {
        ProjectView {
            id: self.id.clone(),
            name: self.name.clone(),
            created: self.created.clone(),
            updated: self.updated.clone(),
            preset: self.preset,
            items: Some(self.items.iter().map(|p| p.view(&self.id)).collect()),
            item_count: None,
            cover: None,
        }
    }
    pub fn view_list(&self) -> ProjectView {
        let cover = self
            .items
            .iter()
            .find(|p| p.file.is_some())
            .and_then(|p| p.view(&self.id).thumb);
        ProjectView {
            id: self.id.clone(),
            name: self.name.clone(),
            created: self.created.clone(),
            updated: self.updated.clone(),
            preset: self.preset,
            items: None,
            item_count: Some(self.items.len()),
            cover: Some(cover),
        }
    }
    pub fn item_mut(&mut self, id: &str) -> Result<&mut Item> {
        self.items
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(|| anyhow!("item not found"))
    }
}

pub struct Store {
    pub root: PathBuf,
    projects: Mutex<HashMap<String, Project>>,
}

pub fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

pub fn new_id() -> String {
    use rand::Rng;
    const A: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut r = rand::rng();
    (0..8)
        .map(|_| A[r.random_range(0..A.len())] as char)
        .collect()
}

/// Ids come from URLs: only allow our alphabet so they can never escape the data dir.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[cfg(target_os = "linux")]
fn fs_info(path: &Path) -> Option<(Option<u64>, bool)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    const TMPFS_MAGIC: i64 = 0x0102_1994;
    const RAMFS_MAGIC: i64 = 0x8584_58f6;
    let kind = s.f_type as i64;
    let free = (s.f_bavail as u64).saturating_mul(s.f_bsize as u64);
    Some((Some(free), kind == TMPFS_MAGIC || kind == RAMFS_MAGIC))
}

#[cfg(not(target_os = "linux"))]
fn fs_info(_path: &Path) -> Option<(Option<u64>, bool)> {
    None
}

pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    // unique temp name: two writers of the same file must not share one temp file
    let tmp = path.with_extension(format!("{}.tmp", new_id()));
    {
        use std::io::Write;
        let mut f =
            std::fs::File::create(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        std::fs::remove_file(&tmp).ok();
        return Err(e.into());
    }
    // make the rename itself durable
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        if let Ok(d) = std::fs::File::open(dir) {
            d.sync_all().ok();
        }
    }
    Ok(())
}

impl Store {
    pub fn open(root: PathBuf) -> Result<Store> {
        std::fs::create_dir_all(root.join("projects"))
            .with_context(|| format!("create {}", root.display()))?;
        let mut map = HashMap::new();
        for e in std::fs::read_dir(root.join("projects"))?.flatten() {
            let f = e.path().join("project.json");
            match std::fs::read(&f)
                .map_err(anyhow::Error::from)
                .and_then(|b| Ok(serde_json::from_slice::<Project>(&b)?))
            {
                Ok(mut p) => {
                    // items that were processing when we stopped need another run
                    for it in &mut p.items {
                        if it.state == ItemState::Processing {
                            it.state = ItemState::Error;
                            it.error = Some("interrupted".into());
                        }
                    }
                    map.insert(p.id.clone(), p);
                }
                Err(e) => tracing::warn!("skipping {}: {e:#}", f.display()),
            }
        }
        tracing::info!(projects = map.len(), root = %root.display(), "store opened");
        Ok(Store {
            root,
            projects: Mutex::new(map),
        })
    }

    pub fn project_dir(&self, id: &str) -> PathBuf {
        self.root.join("projects").join(id)
    }

    /// Free space and whether the data dir is volatile (tmpfs/ramfs: gone after a reboot).
    pub fn storage(&self) -> serde_json::Value {
        let (free, volatile) = fs_info(&self.root).unwrap_or((None, false));
        serde_json::json!({
            "path": self.root.display().to_string(),
            "free_bytes": free,
            "volatile": volatile,
        })
    }

    fn save(&self, p: &Project) -> Result<()> {
        let dir = self.project_dir(&p.id);
        write_atomic(&dir.join("project.json"), &serde_json::to_vec_pretty(p)?)
    }

    pub fn list(&self) -> Vec<Project> {
        let mut v: Vec<Project> = self.projects.lock().unwrap().values().cloned().collect();
        v.sort_by(|a, b| b.updated.cmp(&a.updated));
        v
    }

    pub fn get(&self, id: &str) -> Option<Project> {
        self.projects.lock().unwrap().get(id).cloned()
    }

    pub fn create(&self, name: String, preset: Preset) -> Result<Project> {
        let id = new_id();
        let dir = self.project_dir(&id);
        for sub in ["raw", "items", "thumbs"] {
            std::fs::create_dir_all(dir.join(sub))?;
        }
        let t = now();
        let p = Project {
            id: id.clone(),
            name,
            created: t.clone(),
            updated: t,
            preset,
            items: vec![],
        };
        self.save(&p)?;
        self.projects.lock().unwrap().insert(id, p.clone());
        Ok(p)
    }

    /// Mutate a project under the lock and persist it.
    pub fn update<R>(
        &self,
        id: &str,
        f: impl FnOnce(&mut Project) -> Result<R>,
    ) -> Result<(Project, R)> {
        let mut map = self.projects.lock().unwrap();
        let p = map
            .get_mut(id)
            .ok_or_else(|| anyhow!("project not found"))?;
        let mut copy = p.clone();
        let r = f(&mut copy)?;
        copy.updated = now();
        self.save(&copy)?;
        *p = copy.clone();
        Ok((copy, r))
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let mut projects = self.projects.lock().unwrap();
        if !projects.contains_key(id) {
            bail!("project not found");
        }
        let dir = self.project_dir(id);
        // move to trash first so a half-deleted project never looks valid
        let trash = self.root.join("trash").join(format!("{id}-{}", new_id()));
        std::fs::create_dir_all(trash.parent().unwrap())?;
        std::fs::rename(&dir, &trash)?;
        projects.remove(id);
        drop(projects);
        std::fs::remove_dir_all(&trash).ok();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("platen-test-{}", new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    pub fn item(state: ItemState) -> Item {
        Item {
            id: new_id(),
            shot: new_id(),
            kind: ItemKind::Photo,
            created: now(),
            state,
            error: None,
            corners: None,
            rotation: 0,
            color: None,
            dpi: 600,
            width: 0,
            height: 0,
            warnings: vec![],
            rev: 0,
            file: None,
            shot_dpi: 600,
            detected_corners: None,
        }
    }

    #[test]
    fn create_update_reload() {
        let root = tmp();
        let s = Store::open(root.clone()).unwrap();
        let p = s.create("Urlaub".into(), Preset::Photos).unwrap();
        s.update(&p.id, |p| {
            p.items.push(item(ItemState::Processing));
            Ok(())
        })
        .unwrap();
        drop(s);
        let s = Store::open(root.clone()).unwrap();
        let p2 = s.get(&p.id).unwrap();
        assert_eq!(p2.items.len(), 1);
        // interrupted processing is surfaced as an error so it can be retried
        assert_eq!(p2.items[0].state, ItemState::Error);
        assert_eq!(p2.items[0].error.as_deref(), Some("interrupted"));
        s.delete(&p.id).unwrap();
        assert!(s.get(&p.id).is_none());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn ids_are_safe() {
        assert!(valid_id(&new_id()));
        assert!(!valid_id("../etc"));
        assert!(!valid_id(""));
        assert!(!valid_id("A"));
    }

    #[test]
    fn views_match_api() {
        let mut it = item(ItemState::Ready);
        it.file = Some(format!("{}.jpg", it.id));
        it.rev = 2;
        let v = serde_json::to_value(it.view("proj")).unwrap();
        assert_eq!(v["kind"], "photo");
        assert_eq!(v["state"], "ready");
        assert_eq!(v["image"], format!("/files/proj/items/{}.jpg?v=2", it.id));
        assert_eq!(v["raw"], format!("/files/proj/raw/{}.png", it.shot));
        assert!(v.get("file").is_none() && v.get("shot_dpi").is_none());
        assert_eq!(serde_json::to_value(ColorMode::Bw).unwrap(), "bw");
        assert_eq!(serde_json::to_value(Preset::Photos).unwrap(), "photos");
    }
}
