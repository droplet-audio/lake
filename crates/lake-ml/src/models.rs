//! Model manager: a manifest of downloadable models (id, URL, SHA-256,
//! licence), downloads with verification into `<library>/models/<id>/`.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MANIFEST_TOML: &str = include_str!("../../../models/manifest.toml");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelSpec {
    pub id: String,
    /// "asr-transducer", "asr-whisper", "asr-moonshine", "vad".
    pub kind: String,
    pub name: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub license: String,
    #[serde(default)]
    pub languages: Vec<String>,
    /// Directory inside the archive that holds the files (archives only).
    #[serde(default)]
    pub archive_root: Option<String>,
    /// Role -> file name inside the model directory.
    #[serde(default)]
    pub files: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub notes: String,
    /// Models made of several files (a Hugging Face repo): each is downloaded
    /// and verified on its own. When set, `url` is only for people to read.
    #[serde(default)]
    pub parts: Vec<ModelPart>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelPart {
    /// File name inside the model directory.
    pub file: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct Manifest {
    #[serde(rename = "model")]
    models: Vec<ModelSpec>,
}

pub struct ModelManager {
    pub dir: PathBuf,
    pub specs: Vec<ModelSpec>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelStatus {
    pub spec: ModelSpec,
    pub installed: bool,
    pub path: String,
}

impl ModelManager {
    pub fn new(models_dir: impl Into<PathBuf>) -> Result<Self> {
        let m: Manifest = toml::from_str(MANIFEST_TOML).context("parse models/manifest.toml")?;
        Ok(ModelManager {
            dir: models_dir.into(),
            specs: m.models,
        })
    }

    /// Deletes partial downloads no pull is writing any more (see
    /// `sweep_stale_downloads`); the app calls it at start-up.
    pub fn sweep_partials(&self) {
        for s in &self.specs {
            sweep_stale_downloads(&self.dir, &s.id);
        }
    }

    pub fn spec(&self, id: &str) -> Option<&ModelSpec> {
        self.specs.iter().find(|s| s.id == id)
    }

    pub fn path(&self, id: &str) -> PathBuf {
        self.dir.join(id)
    }

    /// Installed when every file the spec names exists.
    pub fn installed(&self, id: &str) -> bool {
        match self.spec(id) {
            Some(s) => {
                let dir = self.path(id);
                if s.files.is_empty() {
                    dir.join(".ok").exists()
                } else {
                    s.files.values().all(|f| dir.join(f).exists())
                }
            }
            None => false,
        }
    }

    pub fn status(&self) -> Vec<ModelStatus> {
        self.specs
            .iter()
            .map(|s| ModelStatus {
                spec: s.clone(),
                installed: self.installed(&s.id),
                path: self.path(&s.id).to_string_lossy().into_owned(),
            })
            .collect()
    }

    /// Download, verify and unpack. `progress(done, total)`.
    pub fn pull(&self, id: &str, progress: &mut dyn FnMut(u64, u64)) -> Result<PathBuf> {
        let spec = self
            .spec(id)
            .ok_or_else(|| anyhow!("unknown model {id}"))?
            .clone();
        let target = self.path(id);
        std::fs::create_dir_all(&self.dir)?;
        // A download directory of its own per call, so two pulls of the same
        // model (two clicks, or the app and the CLI) never write the same
        // partial file; leftovers of interrupted pulls are swept first.
        sweep_stale_downloads(&self.dir, id);
        let tmp_dir = self.dir.join(format!(
            ".{id}.download-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&tmp_dir)?;
        let result = self.pull_into(id, &spec, &tmp_dir, &target, progress);
        let _ = std::fs::remove_dir_all(&tmp_dir);
        result
    }

    fn pull_into(
        &self,
        id: &str,
        spec: &ModelSpec,
        tmp_dir: &Path,
        target: &Path,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<PathBuf> {
        if !spec.parts.is_empty() {
            let staged = tmp_dir.join("unpacked");
            std::fs::create_dir_all(&staged)?;
            let total: u64 = spec.parts.iter().map(|p| p.size).sum();
            let mut before = 0u64;
            let mut hashes = String::new();
            for part in &spec.parts {
                let dst = staged.join(&part.file);
                download(&part.url, &dst, part.size, &mut |done, _| {
                    progress(before + done, total)
                })?;
                let sha = sha256_of(&dst)?;
                if sha != part.sha256 {
                    bail!(
                        "{id}: checksum mismatch on {} (got {sha}, expected {}); the download is discarded",
                        part.file,
                        part.sha256
                    );
                }
                before += part.size;
                hashes.push_str(&sha);
            }
            // one stamp for the set: the hash of the parts' hashes
            let sha = hex::encode(Sha256::digest(hashes.as_bytes()));
            return self.install(id, spec, &staged, &sha, target);
        }
        let file_name = spec
            .url
            .rsplit('/')
            .next()
            .unwrap_or("model.bin")
            .to_string();
        let archive = tmp_dir.join(&file_name);
        download(&spec.url, &archive, spec.size, progress)?;
        let sha = sha256_of(&archive)?;
        if !spec.sha256.is_empty() && sha != spec.sha256 {
            bail!(
                "{id}: checksum mismatch (got {sha}, expected {}); the download is discarded",
                spec.sha256
            );
        }
        let staged = tmp_dir.join("unpacked");
        std::fs::create_dir_all(&staged)?;
        if file_name.ends_with(".tar.bz2") {
            let f = std::fs::File::open(&archive)?;
            let dec = bzip2::read::BzDecoder::new(f);
            let mut ar = tar::Archive::new(dec);
            ar.unpack(&staged).context("unpack archive")?;
            std::fs::remove_file(&archive)?;
        } else if file_name.ends_with(".tar.gz") || file_name.ends_with(".tgz") {
            bail!("gzip archives are not supported yet");
        } else {
            // a single file model (e.g. silero_vad.onnx)
            let dst = staged.join(
                spec.files
                    .get("model")
                    .cloned()
                    .unwrap_or(file_name.clone()),
            );
            std::fs::rename(&archive, &dst)?;
        }
        let src_root = match &spec.archive_root {
            Some(r) if staged.join(r).is_dir() => staged.join(r),
            _ => staged.clone(),
        };
        self.install(id, spec, &src_root, &sha, target)
    }

    /// Move a verified, unpacked model into place.
    fn install(
        &self,
        id: &str,
        spec: &ModelSpec,
        src_root: &Path,
        sha: &str,
        target: &Path,
    ) -> Result<PathBuf> {
        if !spec.files.is_empty() {
            for f in spec.files.values() {
                if !src_root.join(f).exists() {
                    bail!("{id}: file {f} missing after unpack");
                }
            }
        }
        // Another pull of the same model may have finished first: a verified
        // install is kept rather than swapped out under a running engine.
        if self.installed(id)
            && std::fs::read_to_string(target.join(".ok")).ok().as_deref() == Some(sha)
        {
            return Ok(target.to_path_buf());
        }
        let _ = std::fs::remove_dir_all(target);
        if let Err(e) = std::fs::rename(src_root, target) {
            if self.installed(id) {
                return Ok(target.to_path_buf()); // lost the race to an identical install
            }
            return Err(e).with_context(|| format!("move model into {}", target.display()));
        }
        std::fs::write(target.join(".ok"), sha.as_bytes())?;
        Ok(target.to_path_buf())
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        let p = self.path(id);
        if p.exists() {
            std::fs::remove_dir_all(p)?;
        }
        Ok(())
    }
}

/// Removes `.<id>.download*` directories that no pull is writing any more:
/// untouched for an hour (a live download writes every few milliseconds).
fn sweep_stale_downloads(dir: &Path, id: &str) {
    let prefix = format!(".{id}.download");
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with(&prefix) {
            continue;
        }
        let newest = newest_mtime(&e.path());
        let stale = newest
            .and_then(|t| t.elapsed().ok())
            .is_none_or(|age| age > std::time::Duration::from_secs(3600));
        if stale {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Newest modification time of the files in a download directory (the
/// directory's own time when it is empty).
fn newest_mtime(p: &Path) -> Option<std::time::SystemTime> {
    let mut newest = None;
    if let Ok(rd) = std::fs::read_dir(p) {
        for e in rd.flatten() {
            if let Ok(t) = e.metadata().and_then(|m| m.modified()) {
                newest = Some(newest.map_or(t, |n: std::time::SystemTime| n.max(t)));
            }
        }
    }
    newest.or_else(|| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

fn download(
    url: &str,
    dest: &Path,
    expected: u64,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<()> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(format!("lake/{}", lake_core::LAKE_VERSION))
        .timeout(None)
        .build()?;
    let mut resp = client
        .get(url)
        .send()
        .with_context(|| format!("GET {url}"))?;
    if !resp.status().is_success() {
        bail!("GET {url}: HTTP {}", resp.status());
    }
    let total = resp.content_length().unwrap_or(expected);
    let mut file = std::fs::File::create(dest)?;
    let mut buf = vec![0u8; 1 << 16];
    let mut done = 0u64;
    let mut last = 0u64;
    loop {
        let n = resp.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        done += n as u64;
        if done - last > (1 << 20) {
            progress(done, total);
            last = done;
        }
    }
    file.flush()?;
    progress(done, total);
    Ok(())
}

pub fn sha256_of(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_removes_only_abandoned_partials() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join(".m.download");
        let live = tmp.path().join(".m.download-1-2");
        let other = tmp.path().join(".n.download");
        for d in [&old, &live, &other] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("part"), b"x").unwrap();
        }
        let two_hours_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
        for p in [old.join("part"), other.join("part")] {
            std::fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(two_hours_ago)
                .unwrap();
        }
        sweep_stale_downloads(tmp.path(), "m");
        assert!(!old.exists(), "an abandoned partial is removed");
        assert!(live.exists(), "a download still being written is kept");
        assert!(
            other.exists(),
            "another model's partials are left to its own sweep"
        );
    }
}
