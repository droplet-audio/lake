//! The hooks directory: `hooks/<event>/*` scripts run with the event as JSON
//! on stdin. Exit 0 with JSON on stdout merges fields back; anything else is a
//! logged, non-blocking error. The contract, and what is not enforced yet
//! (exit 2 does not stop the export), is in docs/HOOKS.md: change both together.
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::library::Library;
use crate::memory::Memory;

#[derive(Debug, Clone, Serialize)]
pub struct HookEvent<'a> {
    pub event: &'a str,
    pub lake_version: &'a str,
    pub library: String,
    pub memory_id: &'a str,
    pub memory_dir: String,
    pub memory: &'a Memory,
    pub files: HookFiles,
}

#[derive(Debug, Clone, Serialize)]
pub struct HookFiles {
    pub memory_json: String,
    pub transcript_json: String,
    pub memory_md: String,
    pub source: Option<String>,
}

/// What a hook may hand back on stdout.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct HookOutput {
    #[serde(default)]
    pub tags: Vec<String>,
    /// Label ids to add (see `labels::LABELS`). A label the user turned off
    /// stays off.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Older hooks: one category. Taken as a label when it names one.
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub properties: std::collections::BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HookResult {
    pub script: String,
    pub exit: i32,
    pub seconds: f32,
    pub stderr: String,
    pub vetoed: bool,
    #[serde(skip)]
    pub output: Option<HookOutput>,
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p)
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// Scripts in `hooks/<event>/`, sorted by name.
pub fn scripts(lib: &Library, event: &str) -> Vec<std::path::PathBuf> {
    let dir = lib.hooks_dir().join(event);
    let mut v: Vec<_> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| is_executable(p))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Run every script for `event`. Never fails the pipeline.
pub fn run(
    lib: &Library,
    event: &str,
    dir: &Path,
    m: &Memory,
    timeout: Duration,
) -> Vec<HookResult> {
    let ev = HookEvent {
        event,
        lake_version: crate::LAKE_VERSION,
        library: lib.root.to_string_lossy().into_owned(),
        memory_id: &m.id,
        memory_dir: dir.to_string_lossy().into_owned(),
        memory: m,
        files: HookFiles {
            memory_json: dir
                .join(crate::library::MEMORY_JSON)
                .to_string_lossy()
                .into_owned(),
            transcript_json: dir
                .join(crate::library::TRANSCRIPT_JSON)
                .to_string_lossy()
                .into_owned(),
            memory_md: dir
                .join(crate::library::MEMORY_MD)
                .to_string_lossy()
                .into_owned(),
            source: Library::source_file(dir, m).map(|p| p.to_string_lossy().into_owned()),
        },
    };
    let payload = serde_json::to_vec(&ev).unwrap_or_default();
    let mut results = Vec::new();
    for script in scripts(lib, event) {
        results.push(run_one(&script, &payload, dir, m, event, timeout));
    }
    results
}

fn run_one(
    script: &Path,
    payload: &[u8],
    dir: &Path,
    m: &Memory,
    event: &str,
    timeout: Duration,
) -> HookResult {
    let name = script
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("?")
        .to_string();
    let started = Instant::now();
    let fail = |msg: String| HookResult {
        script: name.clone(),
        exit: -1,
        seconds: 0.0,
        stderr: msg,
        vetoed: false,
        output: None,
    };
    let mut child = match Command::new(script)
        .current_dir(dir)
        .env("LAKE_EVENT", event)
        .env("LAKE_MEMORY_ID", &m.id)
        .env("LAKE_MEMORY_DIR", dir)
        .env("LAKE_VERSION", crate::LAKE_VERSION)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return fail(format!("could not start: {e}")),
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload);
    }
    // wait with a timeout, reading pipes on threads so a chatty script cannot block
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_h = std::thread::spawn(move || {
        stdout
            .map(|mut s| {
                let mut v = Vec::new();
                let _ = std::io::Read::read_to_end(&mut s, &mut v);
                v
            })
            .unwrap_or_default()
    });
    let err_h = std::thread::spawn(move || {
        stderr
            .map(|mut s| {
                let mut v = Vec::new();
                let _ = std::io::Read::read_to_end(&mut s, &mut v);
                v
            })
            .unwrap_or_default()
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => {
                if started.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => break None,
        }
    };
    let out = out_h.join().unwrap_or_default();
    let err = String::from_utf8_lossy(&err_h.join().unwrap_or_default())
        .trim()
        .to_string();
    let seconds = started.elapsed().as_secs_f32();
    match status {
        None => HookResult {
            script: name,
            exit: -1,
            seconds,
            stderr: format!("timed out after {} s; {err}", timeout.as_secs()),
            vetoed: false,
            output: None,
        },
        Some(s) => {
            let code = s.code().unwrap_or(-1);
            let output = if code == 0 && !out.is_empty() {
                serde_json::from_slice::<HookOutput>(&out).ok()
            } else {
                None
            };
            HookResult {
                script: name,
                exit: code,
                seconds,
                stderr: err,
                vetoed: code == 2,
                output,
            }
        }
    }
}

/// Apply what hooks returned to the memory. Returns true if anything changed.
pub fn apply(m: &mut Memory, results: &[HookResult]) -> bool {
    let mut changed = false;
    for r in results {
        if let Some(o) = &r.output {
            for t in &o.tags {
                if !m.tags.contains(t) {
                    m.tags.push(t.clone());
                    changed = true;
                }
            }
            let mut add: Vec<String> = o.labels.clone();
            if let Some(c) = &o.category {
                if let Some(d) = crate::labels::LABELS
                    .iter()
                    .find(|d| d.id.eq_ignore_ascii_case(c) || d.name.eq_ignore_ascii_case(c))
                {
                    add.push(d.id.to_string());
                }
            }
            for l in crate::labels::normalize(&add) {
                if !m.hook_labels.contains(&l) {
                    m.hook_labels.push(l);
                    changed = true;
                }
            }
            if changed {
                m.settle_labels();
            }
            for (k, v) in &o.properties {
                m.extra.insert(k.clone(), v.clone());
                changed = true;
            }
        }
    }
    changed
}

pub fn vetoed(results: &[HookResult]) -> bool {
    results.iter().any(|r| r.vetoed)
}

pub fn result_ok(r: &HookResult) -> Result<()> {
    if r.exit == 0 || r.exit == 2 {
        Ok(())
    } else {
        anyhow::bail!("{} exited {}: {}", r.script, r.exit, r.stderr)
    }
}
