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
        let tmp_dir = self.dir.join(format!(".{id}.download"));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;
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
            let _ = std::fs::remove_dir_all(&tmp_dir);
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
        if !spec.files.is_empty() {
            for f in spec.files.values() {
                if !src_root.join(f).exists() {
                    bail!("{id}: file {f} missing after unpack");
                }
            }
        }
        let _ = std::fs::remove_dir_all(&target);
        std::fs::rename(&src_root, &target)
            .with_context(|| format!("move model into {}", target.display()))?;
        std::fs::write(target.join(".ok"), sha.as_bytes())?;
        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(target)
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        let p = self.path(id);
        if p.exists() {
            std::fs::remove_dir_all(p)?;
        }
        Ok(())
    }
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
