//! Runs the Python image-processing worker as short-lived subprocesses.
//!
//! One process per job keeps failures isolated: a crash or hang affects one item, never the
//! daemon or the scanner. See "Worker contract" in docs/api.md.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::Semaphore;

use crate::store::{ColorMode, Corners, ItemKind};

/// 1200 dpi photos are big: give the worker time
const PROCESS_TIMEOUT: Duration = Duration::from_secs(300);
const DETECT_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Capabilities {
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub ocr: bool,
    #[serde(default)]
    pub ocr_languages: Vec<String>,
}

/// A region on the preview (see docs/api.md, "Region").
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Region {
    pub kind: RegionKind,
    pub corners: Corners,
    #[serde(default)]
    pub angle: f32,
    #[serde(default = "one")]
    pub confidence: f32,
}

fn one() -> f32 {
    1.0
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RegionKind {
    Photo,
    Document,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Detection {
    #[serde(default)]
    pub regions: Vec<Region>,
    #[serde(default = "empty_layout")]
    pub layout: String,
}

fn empty_layout() -> String {
    "empty".into()
}

#[derive(Debug, Deserialize)]
pub struct Processed {
    pub image: PathBuf,
    pub thumb: PathBuf,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub dpi: Option<u32>,
    #[serde(default)]
    pub corners: Option<Corners>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

pub struct ProcessJob<'a> {
    pub input: &'a Path,
    pub output_dir: &'a Path,
    pub name: &'a str,
    pub kind: ItemKind,
    pub corners: Option<Corners>,
    pub color: ColorMode,
    pub rotation: u16,
    pub dpi: u32,
}

#[derive(Clone)]
pub struct Worker {
    python: PathBuf,
    script: PathBuf,
    slots: Arc<Semaphore>,
}

impl Worker {
    pub fn new(python: PathBuf, script: PathBuf, parallel: usize) -> Worker {
        Worker {
            python,
            script,
            slots: Arc::new(Semaphore::new(parallel.max(1))),
        }
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(&self.python);
        c.arg("-I").arg(&self.script);
        c.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        c
    }

    pub async fn capabilities(&self) -> Capabilities {
        let run = async {
            let out = self.cmd().arg("capabilities").output().await?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr));
            }
            let mut c: Capabilities = serde_json::from_slice(&out.stdout)?;
            c.available = true;
            Ok::<_, anyhow::Error>(c)
        };
        match tokio::time::timeout(Duration::from_secs(30), run).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                tracing::warn!("worker unavailable: {e:#}");
                Capabilities::default()
            }
            Err(_) => {
                tracing::warn!("worker capabilities timed out");
                Capabilities::default()
            }
        }
    }

    async fn run(&self, c: &mut Command, timeout: Duration) -> Result<Vec<u8>> {
        let out = tokio::time::timeout(timeout, c.output())
            .await
            .map_err(|_| anyhow!("worker timed out"))??;
        let stderr = String::from_utf8_lossy(&out.stderr);
        for line in stderr.lines().filter(|l| !l.trim().is_empty()) {
            tracing::debug!(target: "worker", "{line}");
        }
        if !out.status.success() {
            bail!("{}", failure_message(&out.stdout, &stderr));
        }
        Ok(out.stdout)
    }

    /// Find photos / a document on a preview.
    pub async fn detect(&self, input: &Path, dpi: u32) -> Result<Detection> {
        let _slot = self.slots.acquire().await?;
        let mut c = self.cmd();
        c.arg("detect")
            .arg("--input")
            .arg(input)
            .arg("--dpi")
            .arg(dpi.to_string());
        let out = self.run(&mut c, DETECT_TIMEOUT).await?;
        let mut d: Detection = serde_json::from_slice(&out).context("worker output")?;
        // never trust coordinates from a subprocess blindly
        d.regions.retain(|r| {
            r.corners
                .iter()
                .flatten()
                .all(|v| v.is_finite() && (-0.01..=1.01).contains(v))
        });
        for r in &mut d.regions {
            for v in r.corners.iter_mut().flatten() {
                *v = v.clamp(0.0, 1.0);
            }
        }
        Ok(d)
    }

    pub async fn process(&self, job: ProcessJob<'_>) -> Result<Processed> {
        let _slot = self.slots.acquire().await?;
        let mut c = self.cmd();
        c.arg("process")
            .arg("--input")
            .arg(job.input)
            .arg("--output-dir")
            .arg(job.output_dir)
            .arg("--name")
            .arg(job.name)
            .arg("--kind")
            .arg(job.kind.as_str())
            .arg("--color")
            .arg(job.color.as_str())
            .arg("--rotation")
            .arg(job.rotation.to_string())
            .arg("--dpi")
            .arg(job.dpi.to_string());
        if let Some(cs) = job.corners {
            c.arg("--corners").arg(serde_json::to_string(&cs)?);
        }
        let out = self.run(&mut c, PROCESS_TIMEOUT).await?;
        let mut p: Processed = serde_json::from_slice(&out).context("worker output")?;
        // outputs must stay inside the work dir we gave it: only the file names count
        for f in [&mut p.image, &mut p.thumb] {
            let name = f
                .file_name()
                .ok_or_else(|| anyhow!("worker returned no file name"))?;
            *f = job.output_dir.join(name);
        }
        Ok(p)
    }

    /// Build a PDF; `progress` is called with 0..1.
    pub async fn export_pdf(
        &self,
        pages: &[PathBuf],
        output: &Path,
        title: &str,
        ocr: Option<&[String]>,
        progress: impl Fn(f32),
    ) -> Result<()> {
        let _slot = self.slots.acquire().await?;
        let list = output.with_extension("pages.json");
        std::fs::write(&list, serde_json::to_vec(pages)?)?;
        let mut c = self.cmd();
        c.arg("export-pdf")
            .arg("--list")
            .arg(&list)
            .arg("--output")
            .arg(output)
            // `=` form: a title starting with '-' must not be read as an option
            .arg(format!("--title={title}"));
        if let Some(langs) = ocr {
            c.arg("--ocr").arg("--languages").arg(if langs.is_empty() {
                "eng".into()
            } else {
                langs.join("+")
            });
        }
        // own process group, so a timeout or shutdown also stops ocrmypdf's tesseract/gs children
        #[cfg(unix)]
        c.process_group(0);
        let mut child = c.spawn()?;
        let _group = GroupKill(child.id());
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let err_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            let mut last = String::new();
            while let Ok(Some(l)) = lines.next_line().await {
                tracing::debug!(target: "worker", "{l}");
                if !l.trim().is_empty() {
                    last = l;
                }
            }
            last
        });
        let mut error = None;
        let run = async {
            let mut lines = BufReader::new(stdout).lines();
            while let Some(l) = lines.next_line().await? {
                if let Some(e) = error_line(&l) {
                    error = Some(e);
                } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(&l) {
                    if let Some(p) = v.get("progress").and_then(|p| p.as_f64()) {
                        progress(p as f32);
                    }
                }
            }
            Ok::<_, anyhow::Error>(child.wait().await?)
        };
        // generous: OCR of a few hundred pages on a small box takes a while
        let status = match tokio::time::timeout(EXPORT_TIMEOUT, run).await {
            Ok(r) => r?,
            Err(_) => {
                std::fs::remove_file(&list).ok();
                bail!("PDF export timed out");
            }
        };
        let last = err_task.await.unwrap_or_default();
        std::fs::remove_file(&list).ok();
        if !status.success() {
            let msg = error.unwrap_or(if last.is_empty() {
                "PDF export failed".into()
            } else {
                last
            });
            bail!("{msg}");
        }
        Ok(())
    }
}

const EXPORT_TIMEOUT: Duration = Duration::from_secs(4 * 3600);

/// Kills a child's whole process group when dropped (timeout, cancelled task); after a normal
/// exit the group is empty and the signal goes nowhere.
struct GroupKill(Option<u32>);

impl Drop for GroupKill {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.0 {
            // SAFETY: plain syscall; a negative pid addresses the process group
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
    }
}

/// Worker contract: on failure the last stdout line is `{"error": "..."}`; fall back to stderr.
fn failure_message(stdout: &[u8], stderr: &str) -> String {
    let out = String::from_utf8_lossy(stdout);
    if let Some(msg) = out.lines().rev().find_map(error_line) {
        return msg;
    }
    stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("worker failed")
        .to_string()
}

fn error_line(l: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(l.trim()).ok()?;
    v.get("error")?.as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_json_error() {
        assert_eq!(
            failure_message(b"{\"error\": \"bad image\"}\n", "Traceback\nValueError"),
            "bad image"
        );
        assert_eq!(failure_message(b"", "x\nValueError: y\n"), "ValueError: y");
    }
}
