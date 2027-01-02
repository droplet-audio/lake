//! Model manager: a manifest of downloadable models (id, URL, SHA-256,
//! licence), downloads with verification into `<library>/models/<id>/`.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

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
    /// Role -> the file an earlier Lake downloaded for it, where the engine
    /// still reads that file. A folder that has it counts as installed, so a
    /// newer manifest never asks for a download the library does not need.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub older_files: std::collections::BTreeMap<String, String>,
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

/// What a pull is doing. The app and the CLI name the step, so the wait
/// after the last byte arrived does not look like a download that hung.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PullStep {
    /// Fetching the model's bytes.
    Download,
    /// Reading the download back to compare its SHA-256 with the manifest's.
    Check,
    /// Unpacking the archive (bzip2 is slow: tens of seconds for 500 MB).
    Unpack,
}

/// `progress(step, done, total)`: bytes of that step. A download counts the
/// whole model, a check the file it reads, an unpack the archive it reads.
pub type PullProgress<'a> = &'a mut dyn FnMut(PullStep, u64, u64);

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

    /// Installed when every file the spec names exists, or the file an
    /// earlier Lake downloaded in its place (`older_files`).
    pub fn installed(&self, id: &str) -> bool {
        match self.spec(id) {
            Some(s) => {
                let dir = self.path(id);
                if s.files.is_empty() {
                    dir.join(".ok").exists()
                } else {
                    s.files.iter().all(|(role, f)| {
                        dir.join(f).exists()
                            || s.older_files
                                .get(role)
                                .is_some_and(|older| dir.join(older).exists())
                    })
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

    /// Download, verify and unpack, saying which step it is at (`PullProgress`).
    pub fn pull(&self, id: &str, progress: PullProgress) -> Result<PathBuf> {
        let spec = self
            .spec(id)
            .ok_or_else(|| anyhow!("unknown model {id}"))?
            .clone();
        // Nothing unverified is ever installed: a model whose checksum is not
        // pinned in the manifest is refused before a byte is fetched.
        if spec.parts.is_empty() && !is_sha256(&spec.sha256) {
            bail!("{id} has no pinned checksum in the manifest, so Lake will not download it");
        }
        if let Some(p) = spec.parts.iter().find(|p| !is_sha256(&p.sha256)) {
            bail!(
                "{id}: {} has no pinned checksum in the manifest, so Lake will not download it",
                p.file
            );
        }
        let target = self.path(id);
        std::fs::create_dir_all(&self.dir)?;
        // A download directory of its own per call, so two pulls of the same
        // model (two clicks, or the app and the CLI) never write the same
        // partial file; leftovers of interrupted pulls are swept first.
        sweep_stale_downloads(&self.dir, id);
        let tmp_dir = self.dir.join(format!(".{id}.download-{}", unique_suffix()));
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
        progress: PullProgress,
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
                    progress(PullStep::Download, before + done, total)
                })?;
                let sha = sha256_with(&dst, &mut |done, of| progress(PullStep::Check, done, of))?;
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
        download(&spec.url, &archive, spec.size, &mut |done, total| {
            progress(PullStep::Download, done, total)
        })?;
        let sha = sha256_with(&archive, &mut |done, of| {
            progress(PullStep::Check, done, of)
        })?;
        if sha != spec.sha256 {
            bail!(
                "{id}: checksum mismatch (got {sha}, expected {}); the download is discarded",
                spec.sha256
            );
        }
        let staged = tmp_dir.join("unpacked");
        std::fs::create_dir_all(&staged)?;
        if file_name.ends_with(".tar.bz2") {
            let f = std::fs::File::open(&archive)?;
            let size = f.metadata()?.len();
            let mut on = |done: u64| progress(PullStep::Unpack, done, size);
            let dec = bzip2::read::BzDecoder::new(Counted::new(f, &mut on));
            let mut ar = tar::Archive::new(dec);
            ar.unpack(&staged).context("unpack archive")?;
            drop(ar);
            // tar stops at its end mark, which may come before the last byte
            on(size);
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
        // The stamp travels with the files, so the model appears whole or not
        // at all.
        std::fs::write(src_root.join(".ok"), sha.as_bytes())?;
        // An older copy is moved aside, not deleted in place: if it cannot be
        // moved (an engine has its files open on Windows) nothing is lost,
        // and if the new one cannot be moved in, the old one goes back.
        let aside = self.dir.join(format!(".{id}.old-{}", unique_suffix()));
        let had_old = match std::fs::rename(target, &aside) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => {
                return Err(e).with_context(|| {
                    format!(
                        "replace the model in {} (is it in use? quit Lake and try again)",
                        target.display()
                    )
                })
            }
        };
        if let Err(e) = std::fs::rename(src_root, target) {
            if had_old {
                let _ = std::fs::rename(&aside, target);
            }
            if self.installed(id) {
                return Ok(target.to_path_buf()); // lost the race to an identical install
            }
            return Err(e).with_context(|| format!("move model into {}", target.display()));
        }
        if had_old {
            let _ = std::fs::remove_dir_all(&aside);
        }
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

/// `<process id>-<nanoseconds>`: a name no other pull uses.
fn unique_suffix() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    )
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Removes `.<id>.download*` directories that no pull is writing any more:
/// untouched for an hour (a live download writes every few milliseconds),
/// and `.<id>.old-*` copies a replaced model left behind.
fn sweep_stale_downloads(dir: &Path, id: &str) {
    let prefixes = [format!(".{id}.download"), format!(".{id}.old-")];
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !prefixes.iter().any(|p| name.starts_with(p)) {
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

/// How a download treats the network. One place, so tests can shorten it.
#[derive(Debug, Clone, Copy)]
struct Net {
    /// Connecting may take this long.
    connect: Duration,
    /// A request fails when the server sends nothing for this long (it is
    /// not a limit on the whole download, which may take an hour on a slow
    /// link).
    stall: Duration,
    /// Tries in all. A try that fails part-way is continued, not restarted.
    attempts: u32,
    /// Wait before the second try; doubles each time.
    backoff: Duration,
}

const NET: Net = Net {
    connect: Duration::from_secs(20),
    stall: Duration::from_secs(30),
    attempts: 5,
    backoff: Duration::from_secs(2),
};

/// A failed try: whether another one could succeed.
enum Fetch {
    /// A dropped or stalled connection, a busy server: continue from where it stopped.
    Again(anyhow::Error),
    /// The server's answer will not change (not found, forbidden, too large).
    Fatal(anyhow::Error),
}

/// Download `url` to `dest`. `progress(done, total)`. A connection that
/// drops or stalls is picked up where it stopped (an HTTP range request), so
/// a 500 MB model does not start over at 90%. `expected` is the size the
/// manifest names (0: unknown); more than that is refused.
fn download(
    url: &str,
    dest: &Path,
    expected: u64,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<()> {
    download_with(&NET, url, dest, expected, progress)
}

fn download_with(
    net: &Net,
    url: &str,
    dest: &Path,
    expected: u64,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<()> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(format!("lake/{}", lake_core::LAKE_VERSION))
        .connect_timeout(net.connect)
        // for the blocking client this bounds the wait for the response's
        // headers and each read of its body, not the transfer as a whole
        .timeout(net.stall)
        .build()?;
    let mut file = std::fs::File::create(dest)?;
    let mut done = 0u64;
    // what the first answer said the file is, so a later try never continues
    // a different file
    let mut validator: Option<String> = None;
    let mut attempt = 1;
    loop {
        match fetch(
            &client,
            url,
            &mut file,
            &mut done,
            &mut validator,
            expected,
            progress,
        ) {
            Ok(()) => break,
            Err(Fetch::Fatal(e)) => return Err(e),
            Err(Fetch::Again(e)) if attempt >= net.attempts => {
                return Err(e.context(format!("gave up after {attempt} tries")));
            }
            Err(Fetch::Again(e)) => {
                tracing::warn!(
                    "download of {url} interrupted at {done} bytes (try {attempt}): {e:#}"
                );
                std::thread::sleep(net.backoff * 2u32.saturating_pow(attempt - 1));
                attempt += 1;
            }
        }
    }
    file.flush()?;
    Ok(())
}

/// One request: the whole file, or the rest of it when `done > 0`.
fn fetch(
    client: &reqwest::blocking::Client,
    url: &str,
    file: &mut std::fs::File,
    done: &mut u64,
    validator: &mut Option<String>,
    expected: u64,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), Fetch> {
    use reqwest::header::{CONTENT_RANGE, ETAG, IF_RANGE, LAST_MODIFIED, RANGE};
    use reqwest::StatusCode;
    use std::io::{Seek, SeekFrom};

    let restart = |file: &mut std::fs::File, done: &mut u64| -> Result<(), Fetch> {
        file.set_len(0)
            .and_then(|_| file.seek(SeekFrom::Start(0)).map(|_| ()))
            .map_err(|e| Fetch::Fatal(e.into()))?;
        *done = 0;
        Ok(())
    };

    let mut req = client.get(url);
    if *done > 0 {
        match validator {
            Some(v) => {
                req = req
                    .header(RANGE, format!("bytes={done}-"))
                    .header(IF_RANGE, v.as_str())
            }
            // nothing to tell a changed file by: start over rather than splice two files
            None => restart(file, done)?,
        }
    }
    let mut resp = req
        .send()
        .map_err(|e| Fetch::Again(anyhow!(e).context(format!("GET {url}"))))?;
    let status = resp.status();
    match status {
        StatusCode::PARTIAL_CONTENT => {
            let from = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("bytes "))
                .and_then(|v| v.split('-').next())
                .and_then(|v| v.trim().parse::<u64>().ok());
            if from != Some(*done) {
                // not the part that was asked for: take nothing from this answer
                restart(file, done)?;
                return Err(Fetch::Again(anyhow!(
                    "GET {url}: the server sent another part of the file than asked"
                )));
            }
        }
        StatusCode::OK => {
            // the whole file (a first try, a server without ranges, or a file that changed)
            if *done > 0 {
                restart(file, done)?;
            }
            *validator = resp
                .headers()
                .get(ETAG)
                .and_then(|v| v.to_str().ok())
                .filter(|v| !v.starts_with("W/"))
                .or_else(|| {
                    resp.headers()
                        .get(LAST_MODIFIED)
                        .and_then(|v| v.to_str().ok())
                })
                .map(str::to_string);
        }
        StatusCode::RANGE_NOT_SATISFIABLE => {
            restart(file, done)?;
            return Err(Fetch::Again(anyhow!("GET {url}: HTTP {status}")));
        }
        s if s.is_server_error()
            || s == StatusCode::TOO_MANY_REQUESTS
            || s == StatusCode::REQUEST_TIMEOUT =>
        {
            return Err(Fetch::Again(anyhow!("GET {url}: HTTP {status}")));
        }
        _ => return Err(Fetch::Fatal(anyhow!("GET {url}: HTTP {status}"))),
    }
    let total = if expected > 0 {
        expected
    } else {
        *done + resp.content_length().unwrap_or(0)
    };
    let mut buf = vec![0u8; 1 << 16];
    let mut last = *done;
    loop {
        let n = resp
            .read(&mut buf)
            .map_err(|e| Fetch::Again(anyhow!(e).context(format!("GET {url}"))))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| Fetch::Fatal(anyhow!(e).context("write the download")))?;
        *done += n as u64;
        if expected > 0 && *done > expected {
            return Err(Fetch::Fatal(anyhow!(
                "GET {url}: the server sent more than the {expected} bytes this model has"
            )));
        }
        if *done - last > (1 << 20) {
            progress(*done, total);
            last = *done;
        }
    }
    progress(*done, total);
    if expected > 0 && *done < expected {
        // a connection closed early without an error (no Content-Length to check against)
        return Err(Fetch::Again(anyhow!(
            "GET {url}: the connection closed after {done} of {expected} bytes"
        )));
    }
    Ok(())
}

pub fn sha256_of(path: &Path) -> Result<String> {
    sha256_with(path, &mut |_, _| {})
}

/// `sha256_of` that says how far it is: `progress(done, total)` in bytes,
/// about once a megabyte and once at the end.
fn sha256_with(path: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let total = f.metadata()?.len();
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let (mut done, mut last) = (0u64, 0u64);
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        done += n as u64;
        if done - last > STEP_BYTES {
            progress(done, total);
            last = done;
        }
    }
    progress(done, total);
    Ok(hex::encode(h.finalize()))
}

/// A check or an unpack reports about this often, like a download does.
const STEP_BYTES: u64 = 1 << 20;

/// Counts what is read through it, so an unpack can say how much of the
/// archive it has taken in: `progress(done)` about once a megabyte.
struct Counted<'a, R> {
    inner: R,
    done: u64,
    last: u64,
    progress: &'a mut dyn FnMut(u64),
}

impl<'a, R> Counted<'a, R> {
    fn new(inner: R, progress: &'a mut dyn FnMut(u64)) -> Self {
        Self {
            inner,
            done: 0,
            last: 0,
            progress,
        }
    }
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.done += n as u64;
        if self.done - self.last > STEP_BYTES {
            (self.progress)(self.done);
            self.last = self.done;
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    /// What the test server does with one request.
    #[derive(Clone, Copy)]
    enum Reply {
        /// Serve the file (or the range asked for) completely.
        Whole,
        /// Serve this many bytes of what was asked, then drop the connection.
        CutAfter(usize),
        /// Serve this many bytes, then send nothing for the given time.
        StallAfter(usize, Duration),
        /// Serve everything, a small piece at a time with this pause between.
        Trickle(Duration),
        /// Answer with this status and no file.
        Status(u16),
        /// Ignore any range and serve the whole file with status 200.
        IgnoreRange,
    }

    /// A one-file HTTP server on localhost. Each request takes the next
    /// reply of the script (the last one repeats); `seen` records the Range
    /// header of every request.
    struct Server {
        url: String,
        seen: Arc<Mutex<Vec<Option<String>>>>,
    }

    fn serve(body: Vec<u8>, etag: Option<&'static str>, script: Vec<Reply>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model.bin", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            for (i, stream) in listener.incoming().enumerate() {
                let Ok(stream) = stream else { break };
                let reply = script[i.min(script.len() - 1)];
                let body = body.clone();
                let seen = seen2.clone();
                std::thread::spawn(move || answer(stream, &body, etag, reply, &seen));
            }
        });
        Server { url, seen }
    }

    fn answer(
        mut stream: TcpStream,
        body: &[u8],
        etag: Option<&str>,
        reply: Reply,
        seen: &Mutex<Vec<Option<String>>>,
    ) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut range: Option<String> = None;
        let mut if_range: Option<String> = None;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                break;
            }
            let lower = line.to_ascii_lowercase();
            if let Some(v) = lower.strip_prefix("range:") {
                range = Some(v.trim().to_string());
            }
            if lower.starts_with("if-range:") {
                if_range = Some(line["if-range:".len()..].trim().to_string());
            }
        }
        seen.lock().unwrap().push(range.clone());
        if let Reply::Status(code) = reply {
            let _ = write!(
                stream,
                "HTTP/1.1 {code} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            return;
        }
        // a range is honoured only when If-Range names this file, as a real server does
        let from = match (&range, matches!(reply, Reply::IgnoreRange)) {
            (Some(r), false) if if_range.as_deref() == etag => r
                .strip_prefix("bytes=")
                .and_then(|r| r.strip_suffix('-'))
                .and_then(|r| r.parse::<usize>().ok()),
            _ => None,
        };
        let part = &body[from.unwrap_or(0).min(body.len())..];
        let mut head = match from {
            Some(f) => format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {f}-{}/{}\r\n",
                body.len() - 1,
                body.len()
            ),
            None => "HTTP/1.1 200 OK\r\n".to_string(),
        };
        if let Some(e) = etag {
            head.push_str(&format!("ETag: {e}\r\n"));
        }
        head.push_str(&format!(
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            part.len()
        ));
        let _ = stream.write_all(head.as_bytes());
        match reply {
            Reply::CutAfter(n) => {
                let _ = stream.write_all(&part[..n.min(part.len())]);
            }
            Reply::StallAfter(n, pause) => {
                let _ = stream.write_all(&part[..n.min(part.len())]);
                let _ = stream.flush();
                std::thread::sleep(pause);
            }
            Reply::Trickle(pause) => {
                for piece in part.chunks(part.len().div_ceil(10).max(1)) {
                    if stream
                        .write_all(piece)
                        .and_then(|_| stream.flush())
                        .is_err()
                    {
                        return;
                    }
                    std::thread::sleep(pause);
                }
            }
            _ => {
                let _ = stream.write_all(part);
            }
        }
    }

    /// Short waits, so the tests take a second, not minutes.
    const FAST: Net = Net {
        connect: Duration::from_secs(5),
        stall: Duration::from_millis(400),
        attempts: 4,
        backoff: Duration::from_millis(10),
    };

    fn payload() -> Vec<u8> {
        (0..300_000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect()
    }

    fn fetch_to_vec(net: &Net, server: &Server, expected: u64) -> Result<Vec<u8>> {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out");
        download_with(net, &server.url, &dest, expected, &mut |_, _| {})?;
        Ok(std::fs::read(dest)?)
    }

    #[test]
    fn a_dropped_connection_is_continued_not_restarted() {
        let body = payload();
        let server = serve(
            body.clone(),
            Some("\"v1\""),
            vec![
                Reply::CutAfter(100_000),
                Reply::CutAfter(50_000),
                Reply::Whole,
            ],
        );
        let got = fetch_to_vec(&FAST, &server, body.len() as u64).unwrap();
        assert_eq!(got, body, "the pieces join into the exact file");
        let seen = server.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0], None, "the first request asks for the whole file");
        let resumed_at = |r: &Option<String>| -> usize {
            r.as_deref()
                .and_then(|r| r.strip_prefix("bytes="))
                .and_then(|r| r.strip_suffix('-'))
                .and_then(|r| r.parse().ok())
                .expect("a range request")
        };
        // each retry asks only for what is still missing
        assert!(resumed_at(&seen[1]) >= 100_000);
        assert!(resumed_at(&seen[2]) >= resumed_at(&seen[1]) + 50_000);
    }

    #[test]
    fn a_stalled_connection_times_out_and_is_continued() {
        let body = payload();
        let server = serve(
            body.clone(),
            Some("\"v1\""),
            vec![
                Reply::StallAfter(120_000, Duration::from_secs(3)),
                Reply::Whole,
            ],
        );
        let started = std::time::Instant::now();
        let got = fetch_to_vec(&FAST, &server, body.len() as u64).unwrap();
        assert_eq!(got, body);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the stall ended after the stall timeout, not after the server's 3 s"
        );
        assert!(
            server.seen.lock().unwrap()[1].is_some(),
            "continued with a range"
        );
    }

    #[test]
    fn a_slow_but_steady_download_is_never_cut_off() {
        // ten pieces 150 ms apart: 1.5 s in all, far over the 400 ms stall
        // limit, which only counts silence
        let body = payload();
        let server = serve(
            body.clone(),
            None,
            vec![Reply::Trickle(Duration::from_millis(150))],
        );
        let got = fetch_to_vec(&FAST, &server, body.len() as u64).unwrap();
        assert_eq!(got, body);
        assert_eq!(
            server.seen.lock().unwrap().len(),
            1,
            "one request, no retry"
        );
    }

    #[test]
    fn a_server_without_ranges_or_a_changed_file_starts_over_cleanly() {
        let body = payload();
        // no validator: the retry must not send a range at all
        let server = serve(
            body.clone(),
            None,
            vec![Reply::CutAfter(100_000), Reply::Whole],
        );
        assert_eq!(
            fetch_to_vec(&FAST, &server, body.len() as u64).unwrap(),
            body
        );
        assert_eq!(server.seen.lock().unwrap().clone(), vec![None, None]);
        // a validator, but the server answers the range request with the whole file
        let server = serve(
            body.clone(),
            Some("\"v1\""),
            vec![Reply::CutAfter(100_000), Reply::IgnoreRange],
        );
        assert_eq!(
            fetch_to_vec(&FAST, &server, body.len() as u64).unwrap(),
            body,
            "the first 100 000 bytes are not kept twice"
        );
    }

    #[test]
    fn a_missing_file_fails_at_once_and_a_busy_server_is_retried() {
        let body = payload();
        let server = serve(body.clone(), None, vec![Reply::Status(404)]);
        let err = fetch_to_vec(&FAST, &server, body.len() as u64).unwrap_err();
        assert!(format!("{err:#}").contains("404"), "{err:#}");
        assert_eq!(server.seen.lock().unwrap().len(), 1, "404 is not retried");

        let server = serve(
            body.clone(),
            None,
            vec![Reply::Status(503), Reply::Status(429), Reply::Whole],
        );
        assert_eq!(
            fetch_to_vec(&FAST, &server, body.len() as u64).unwrap(),
            body
        );

        let server = serve(body.clone(), None, vec![Reply::Status(503)]);
        let err = fetch_to_vec(&FAST, &server, body.len() as u64).unwrap_err();
        assert!(
            format!("{err:#}").contains("gave up after 4 tries"),
            "{err:#}"
        );
        assert_eq!(server.seen.lock().unwrap().len(), 4);
    }

    #[test]
    fn more_bytes_than_the_manifest_names_are_refused() {
        let body = payload();
        let server = serve(body.clone(), None, vec![Reply::Whole]);
        let err = fetch_to_vec(&FAST, &server, 1000).unwrap_err();
        assert!(
            format!("{err:#}").contains("more than the 1000 bytes"),
            "{err:#}"
        );
        assert_eq!(server.seen.lock().unwrap().len(), 1, "not retried");
    }

    fn manager_with(dir: &Path, spec: ModelSpec) -> ModelManager {
        ModelManager {
            dir: dir.to_path_buf(),
            specs: vec![spec],
        }
    }

    fn single_file_spec(url: &str, body: &[u8]) -> ModelSpec {
        ModelSpec {
            id: "m".into(),
            kind: "vad".into(),
            name: "M".into(),
            url: url.into(),
            sha256: hex::encode(Sha256::digest(body)),
            size: body.len() as u64,
            license: "MIT".into(),
            languages: vec![],
            archive_root: None,
            files: [("model".to_string(), "model.bin".to_string())].into(),
            older_files: Default::default(),
            notes: String::new(),
            parts: vec![],
        }
    }

    #[test]
    fn pulling_twice_gives_the_same_install_and_leaves_nothing_behind() {
        let body = payload();
        let server = serve(body.clone(), None, vec![Reply::Whole]);
        let tmp = tempfile::tempdir().unwrap();
        let mm = manager_with(tmp.path(), single_file_spec(&server.url, &body));
        assert!(!mm.installed("m"));
        let first = mm.pull("m", &mut |_, _, _| {}).unwrap();
        assert!(mm.installed("m"));
        let stamp = std::fs::read_to_string(first.join(".ok")).unwrap();
        let second = mm.pull("m", &mut |_, _, _| {}).unwrap();
        assert_eq!(first, second);
        assert_eq!(std::fs::read(second.join("model.bin")).unwrap(), body);
        assert_eq!(std::fs::read_to_string(second.join(".ok")).unwrap(), stamp);
        let names: Vec<String> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["m"], "no partial download or old copy is left");
    }

    /// The steps a pull reported, in order, without repeats.
    fn steps_in(reports: &[(PullStep, u64, u64)]) -> Vec<PullStep> {
        let mut steps: Vec<PullStep> = reports.iter().map(|r| r.0).collect();
        steps.dedup();
        steps
    }

    #[test]
    fn an_archive_pull_names_the_check_and_the_unpack_after_the_download() {
        // 3 MB that bzip2 cannot shrink, so every step reports more than once
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let weights: Vec<u8> = (0..3 << 20)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 32) as u8
            })
            .collect();
        let mut tar = tar::Builder::new(bzip2::write::BzEncoder::new(
            Vec::new(),
            bzip2::Compression::fast(),
        ));
        let mut header = tar::Header::new_gnu();
        header.set_size(weights.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, "m/model.bin", &weights[..])
            .unwrap();
        let archive = tar.into_inner().unwrap().finish().unwrap();
        let size = archive.len() as u64;

        let server = serve(archive.clone(), None, vec![Reply::Whole]);
        let tmp = tempfile::tempdir().unwrap();
        let mut spec = single_file_spec(&server.url.replace("model.bin", "m.tar.bz2"), &archive);
        spec.archive_root = Some("m".into());
        let mm = manager_with(tmp.path(), spec);
        let mut reports = Vec::new();
        let dir = mm
            .pull("m", &mut |step, done, total| {
                reports.push((step, done, total))
            })
            .unwrap();
        assert_eq!(std::fs::read(dir.join("model.bin")).unwrap(), weights);

        let steps = steps_in(&reports);
        assert_eq!(
            steps,
            [PullStep::Download, PullStep::Check, PullStep::Unpack]
        );
        for step in steps {
            let of: Vec<_> = reports.iter().filter(|r| r.0 == step).collect();
            assert!(of.len() > 1, "{step:?} moves while it runs");
            assert!(
                of.windows(2).all(|w| w[0].1 <= w[1].1),
                "{step:?} never goes back"
            );
            let last = of[of.len() - 1];
            assert_eq!((last.1, last.2), (size, size), "{step:?} runs to its end");
        }
    }

    /// The speech model's encoder keeps its weights in a file beside it
    /// (`encoder.int8.weights`) that the manifest's `files` does not name.
    #[test]
    fn an_archive_pull_keeps_the_files_the_manifest_does_not_name() {
        let mut tar = tar::Builder::new(bzip2::write::BzEncoder::new(
            Vec::new(),
            bzip2::Compression::fast(),
        ));
        for (name, body) in [
            ("m/model.bin", &b"graph"[..]),
            ("m/model.weights", &b"weights"[..]),
            ("m/ort.config", &b"config"[..]),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, name, body).unwrap();
        }
        let archive = tar.into_inner().unwrap().finish().unwrap();

        let server = serve(archive.clone(), None, vec![Reply::Whole]);
        let tmp = tempfile::tempdir().unwrap();
        let mut spec = single_file_spec(&server.url.replace("model.bin", "m.tar.bz2"), &archive);
        spec.archive_root = Some("m".into());
        let mm = manager_with(tmp.path(), spec);
        let dir = mm.pull("m", &mut |_, _, _| {}).unwrap();
        assert_eq!(std::fs::read(dir.join("model.bin")).unwrap(), b"graph");
        assert_eq!(
            std::fs::read(dir.join("model.weights")).unwrap(),
            b"weights"
        );
        assert_eq!(std::fs::read(dir.join("ort.config")).unwrap(), b"config");
    }

    #[test]
    fn a_model_made_of_parts_names_the_check_of_each_part() {
        let body = payload();
        let size = body.len() as u64;
        let server = serve(body.clone(), None, vec![Reply::Whole]);
        let tmp = tempfile::tempdir().unwrap();
        let mut spec = single_file_spec(&server.url, &body);
        spec.sha256 = String::new();
        spec.files = [("weights".to_string(), "b.bin".to_string())].into();
        spec.parts = ["a.bin", "b.bin"]
            .iter()
            .map(|file| ModelPart {
                file: file.to_string(),
                url: server.url.clone(),
                sha256: hex::encode(Sha256::digest(&body)),
                size,
            })
            .collect();
        let mm = manager_with(tmp.path(), spec);
        let mut reports = Vec::new();
        let dir = mm
            .pull("m", &mut |step, done, total| {
                reports.push((step, done, total))
            })
            .unwrap();
        assert_eq!(std::fs::read(dir.join("a.bin")).unwrap(), body);
        assert_eq!(std::fs::read(dir.join("b.bin")).unwrap(), body);

        use PullStep::{Check, Download};
        assert_eq!(steps_in(&reports), [Download, Check, Download, Check]);
        // the download counts the whole model, a check the part it reads
        let last_of = |step| *reports.iter().rfind(|r| r.0 == step).unwrap();
        assert_eq!(last_of(Download), (Download, 2 * size, 2 * size));
        assert_eq!(last_of(Check), (Check, size, size));
    }

    #[test]
    fn a_wrong_checksum_installs_nothing_and_keeps_the_model_already_there() {
        let body = payload();
        let server = serve(body.clone(), None, vec![Reply::Whole]);
        let tmp = tempfile::tempdir().unwrap();
        let good = manager_with(tmp.path(), single_file_spec(&server.url, &body));
        good.pull("m", &mut |_, _, _| {}).unwrap();

        let mut tampered = body.clone();
        tampered[7] ^= 1;
        let evil = serve(tampered, None, vec![Reply::Whole]);
        let mm = manager_with(tmp.path(), single_file_spec(&evil.url, &body));
        let err = mm.pull("m", &mut |_, _, _| {}).unwrap_err();
        assert!(format!("{err:#}").contains("checksum mismatch"), "{err:#}");
        assert_eq!(
            std::fs::read(tmp.path().join("m").join("model.bin")).unwrap(),
            body,
            "the verified model is untouched"
        );
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_model_without_a_pinned_checksum_is_never_downloaded() {
        let body = payload();
        let server = serve(body.clone(), None, vec![Reply::Whole]);
        let tmp = tempfile::tempdir().unwrap();
        let mut spec = single_file_spec(&server.url, &body);
        spec.sha256 = String::new();
        let mm = manager_with(tmp.path(), spec);
        let err = mm.pull("m", &mut |_, _, _| {}).unwrap_err();
        assert!(format!("{err:#}").contains("no pinned checksum"), "{err:#}");
        assert!(
            server.seen.lock().unwrap().is_empty(),
            "nothing was requested"
        );
        assert!(!mm.installed("m"));
    }

    #[test]
    fn every_model_in_the_manifest_is_pinned_and_fetched_over_https() {
        let mm = ModelManager::new("unused").unwrap();
        assert!(!mm.specs.is_empty());
        for s in &mm.specs {
            assert!(s.size > 0, "{}: size", s.id);
            if s.parts.is_empty() {
                assert!(is_sha256(&s.sha256), "{}: sha256 is not pinned", s.id);
                assert!(s.url.starts_with("https://"), "{}: {}", s.id, s.url);
            }
            for p in &s.parts {
                assert!(
                    is_sha256(&p.sha256),
                    "{}/{}: sha256 is not pinned",
                    s.id,
                    p.file
                );
                assert!(
                    p.url.starts_with("https://"),
                    "{}/{}: {}",
                    s.id,
                    p.file,
                    p.url
                );
                assert!(p.size > 0, "{}/{}: size", s.id, p.file);
                assert!(
                    !p.file.contains(['/', '\\']) && p.file != "..",
                    "{}/{}: a part is a plain file name",
                    s.id,
                    p.file
                );
            }
        }
    }

    /// Lake 0.4 downloaded the sorting model's weights as `model.safetensors`.
    /// A library that has that folder is not asked to download the model
    /// again; a folder with neither weights file is not installed.
    #[test]
    fn a_sorting_model_from_an_older_lake_is_still_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let mm = ModelManager::new(tmp.path()).unwrap();
        let id = "multilingual-e5-base";
        let dir = mm.path(id);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["config.json", "tokenizer.json"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        assert!(!mm.installed(id));
        std::fs::write(dir.join("model.safetensors"), b"x").unwrap();
        assert!(mm.installed(id));
        std::fs::remove_file(dir.join("model.safetensors")).unwrap();
        std::fs::write(dir.join("model.gguf"), b"x").unwrap();
        assert!(mm.installed(id));
    }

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
