//! The hooks directory: `hooks/<event>/*` scripts run with the event as JSON
//! on stdin. Exit 0 with JSON on stdout merges fields back; anything else is a
//! recorded, non-blocking failure. The contract is docs/HOOKS.md and
//! `tests/hooks.rs` holds a test per rule: change all three together.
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
    /// From a plugin's action: what its undo program needs to take back
    /// what it did outside Lake (docs/PLUGINS.md). Lake keeps it and hands
    /// it back, and never looks inside.
    #[serde(default)]
    pub undo: Option<serde_json::Value>,
    /// From a plugin's action: what it made, for the rule's later steps
    /// when the rule names it with `into`. Text is a document; an object is
    /// fields, or a document when it has a `body`.
    #[serde(default)]
    pub result: Option<serde_json::Value>,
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

/// What Windows can start by itself. There is no executable bit there, so
/// the name decides: a README or a `.sh` in the folder is left alone.
#[cfg(any(windows, test))]
fn runs_on_windows(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["exe", "cmd", "bat"]
            .iter()
            .any(|x| e.eq_ignore_ascii_case(x))
    })
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p)
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        p.is_file() && runs_on_windows(p)
    }
    #[cfg(not(any(unix, windows)))]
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

/// One installed hook and how its last run went, for `lake hooks` and the app.
#[derive(Debug, Clone, Serialize)]
pub struct Installed {
    /// `<event>/<file>`.
    pub hook: String,
    pub last: Option<LastRun>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LastRun {
    pub at: String,
    pub ok: bool,
    pub error: Option<String>,
    pub memory_id: Option<String>,
}

/// Every hook script in the library, by event and name, with its last run
/// as the event log remembers it.
pub fn installed(lib: &Library, index: &crate::index::Index) -> Result<Vec<Installed>> {
    let ran = index.events_of(crate::events::HOOK_RAN, 10_000)?;
    let mut out = Vec::new();
    for event in crate::library::HOOK_EVENTS {
        for script in scripts(lib, event) {
            let name = script.file_name().and_then(|n| n.to_str()).unwrap_or("?");
            let hook = format!("{event}/{name}");
            let last = ran
                .iter()
                .find(|e| e.data["hook"] == hook.as_str())
                .map(|e| LastRun {
                    at: e.at.clone(),
                    ok: e.data["ok"] == true,
                    error: e.data["error"].as_str().map(str::to_string),
                    memory_id: e.memory_id.clone(),
                });
            out.push(Installed { hook, last });
        }
    }
    Ok(out)
}

/// The name a hook's outcome is kept under in `Memory::runs`.
pub fn run_key(event: &str, script: &str) -> String {
    format!("hook:{event}/{script}")
}

/// Run every script for `event`. Never fails the pipeline.
pub fn run(
    lib: &Library,
    event: &str,
    dir: &Path,
    m: &Memory,
    timeout: Duration,
) -> Vec<HookResult> {
    run_scripts(lib, event, dir, m, timeout, &scripts(lib, event))
}

/// Run these scripts of `event`, in the order given. In a protected library
/// they run on a plain copy of the memory's folder (`crate::working`), which
/// is what `memory_dir` and `files` then name, and what they wrote there is
/// taken into the library when the last of them has ended.
pub fn run_scripts(
    lib: &Library,
    event: &str,
    dir: &Path,
    m: &Memory,
    timeout: Duration,
    scripts: &[std::path::PathBuf],
) -> Vec<HookResult> {
    if scripts.is_empty() {
        return Vec::new();
    }
    let working = match crate::working::for_programs(lib, dir) {
        Ok(working) => working,
        // a failure of each, so that `lake resume` tries them again
        Err(e) => {
            return scripts
                .iter()
                .map(|script| HookResult {
                    script: name_of(script),
                    exit: -1,
                    seconds: 0.0,
                    stderr: format!("could not start: {e:#}"),
                    vetoed: false,
                    output: None,
                })
                .collect()
        }
    };
    let at = working.as_ref().map_or(dir, |copy| copy.dir());
    // so that `lake`, run by a hook, opens the library as it does a plain one
    let env = working.as_ref().map(|copy| copy.env());
    let env = env.as_ref().map_or(&[][..], |env| &env[..]);
    let payload = serde_json::to_vec(&event_for(lib, event, at, m)).unwrap_or_default();
    let results = scripts
        .iter()
        .map(|script| run_one(script, &payload, at, &m.id, event, timeout, env))
        .collect();
    crate::working::finish(working, dir, m.source.file.as_deref());
    results
}

fn name_of(script: &Path) -> String {
    script
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("?")
        .to_string()
}

/// What a hook or a plugin's program is told on stdin.
pub(crate) fn event_for<'a>(
    lib: &Library,
    event: &'a str,
    dir: &Path,
    m: &'a Memory,
) -> HookEvent<'a> {
    HookEvent {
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
    }
}

/// The hooks of this memory that failed and are still installed, per event.
pub fn failed(lib: &Library, m: &Memory) -> Vec<(String, std::path::PathBuf)> {
    m.runs
        .iter()
        .filter(|(_, run)| !run.ok)
        .filter_map(|(key, _)| key.strip_prefix("hook:")?.split_once('/'))
        .map(|(event, name)| (event.to_string(), lib.hooks_dir().join(event).join(name)))
        .filter(|(_, path)| is_executable(path))
        .collect()
}

/// Drop the failures of hooks that are no longer installed: there is nothing
/// left to try again.
pub fn forget_removed(lib: &Library, m: &mut Memory) {
    let keep: Vec<String> = failed(lib, m)
        .iter()
        .filter_map(|(event, path)| Some(run_key(event, path.file_name()?.to_str()?)))
        .collect();
    m.runs
        .retain(|key, run| run.ok || !key.starts_with("hook:") || keep.contains(key));
}

/// Why the first failed hook of this memory failed, if one did.
pub fn first_failure(m: &Memory) -> Option<String> {
    m.runs
        .iter()
        .find(|(key, run)| key.starts_with("hook:") && !run.ok)
        .map(|(_, run)| run.error.clone().unwrap_or_default())
}

/// Note in the memory how each hook went.
pub fn record(m: &mut Memory, event: &str, results: &[HookResult]) {
    for r in results {
        m.runs.insert(
            run_key(event, &r.script),
            crate::memory::Run {
                at: crate::now_rfc3339(),
                ok: result_ok(r).is_ok(),
                error: result_ok(r).err().map(|e| e.to_string()),
                added: Default::default(),
                ..Default::default()
            },
        );
    }
}

/// Start one program with `payload` on stdin and wait for it, at most
/// `timeout`. Never fails: what went wrong is in the result.
pub(crate) fn run_one(
    script: &Path,
    payload: &[u8],
    dir: &Path,
    memory_id: &str,
    event: &str,
    timeout: Duration,
    env: &[(&str, String)],
) -> HookResult {
    let name = name_of(script);
    let started = Instant::now();
    let fail = |msg: String| HookResult {
        script: name.clone(),
        exit: -1,
        seconds: 0.0,
        stderr: msg,
        vetoed: false,
        output: None,
    };
    let mut command = Command::new(script);
    // its own process group, so the time limit stops what it started too
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = match command
        .current_dir(dir)
        .env("LAKE_EVENT", event)
        .env("LAKE_MEMORY_ID", memory_id)
        .env("LAKE_MEMORY_DIR", dir)
        .env("LAKE_VERSION", crate::LAKE_VERSION)
        .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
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
                    #[cfg(unix)]
                    // SAFETY: a signal to the group this child leads; no memory is touched.
                    unsafe {
                        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
                    }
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
        match r.exit {
            -1 => anyhow::bail!("{}: {}", r.script, r.stderr),
            code => anyhow::bail!("{} exited {code}: {}", r.script, r.stderr),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_windows_the_file_name_says_what_can_run() {
        for yes in ["10-tag.cmd", "sync.BAT", "tool.exe"] {
            assert!(runs_on_windows(Path::new(yes)), "{yes}");
        }
        for no in ["README.md", "10-tag.sh", "notes", "tag.py", ".exe.txt"] {
            assert!(!runs_on_windows(Path::new(no)), "{no}");
        }
    }
}
