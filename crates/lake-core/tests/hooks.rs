//! The hook contract of docs/HOOKS.md, rule by rule. A change to what a hook
//! may do changes that document and a test here.
#![cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lake_core::hooks::{self, HookResult};
use lake_core::memory::{Memory, Source};
use lake_core::Library;

const EVENT: &str = "on-memory";

struct Fixture {
    _tmp: tempfile::TempDir,
    lib: Library,
    dir: PathBuf,
    memory: Memory,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
    let dir = tmp.path().join("memory");
    std::fs::create_dir_all(&dir).unwrap();
    let memory = Memory::new("01TEST".into(), Source::default());
    Fixture {
        _tmp: tmp,
        lib,
        dir,
        memory,
    }
}

fn script(lib: &Library, name: &str, body: &str, mode: u32) -> PathBuf {
    let path = lib.hooks_dir().join(EVENT).join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    path
}

fn run(f: &Fixture, timeout: Duration) -> Vec<HookResult> {
    hooks::run(&f.lib, EVENT, &f.dir, &f.memory, timeout)
}

fn names(results: &[HookResult]) -> Vec<&str> {
    results.iter().map(|r| r.script.as_str()).collect()
}

#[test]
fn only_executable_files_run_in_name_order() {
    let f = fixture();
    script(&f.lib, "20-second.sh", "cat >/dev/null", 0o755);
    script(&f.lib, "10-first.sh", "cat >/dev/null", 0o755);
    script(&f.lib, "15-not-executable.sh", "cat >/dev/null", 0o644);
    std::fs::create_dir(f.lib.hooks_dir().join(EVENT).join("05-a-folder")).unwrap();

    let results = run(&f, Duration::from_secs(10));
    assert_eq!(names(&results), ["10-first.sh", "20-second.sh"]);
    assert!(results.iter().all(|r| r.exit == 0));
}

#[test]
fn the_event_arrives_on_stdin_and_in_the_environment() {
    let f = fixture();
    let seen = f.dir.join("seen");
    script(
        &f.lib,
        "10-record.sh",
        &format!(
            "{{ cat; printf '\\n%s %s %s' \"$LAKE_EVENT\" \"$LAKE_MEMORY_ID\" \"$PWD\"; }} > '{}'",
            seen.display()
        ),
        0o755,
    );
    run(&f, Duration::from_secs(10));

    let seen = std::fs::read_to_string(seen).unwrap();
    let (json, env) = seen.rsplit_once('\n').unwrap();
    let event: serde_json::Value = serde_json::from_str(json).unwrap();
    assert_eq!(event["event"], EVENT);
    assert_eq!(event["memory_id"], "01TEST");
    assert_eq!(event["memory"]["id"], "01TEST");
    assert!(event["files"]["memory_md"]
        .as_str()
        .unwrap()
        .ends_with("memory.md"));
    let cwd = std::fs::canonicalize(&f.dir).unwrap();
    let mut env = env.split(' ');
    assert_eq!(env.next(), Some(EVENT));
    assert_eq!(env.next(), Some("01TEST"));
    assert_eq!(
        env.next().map(|p| std::fs::canonicalize(p).unwrap()),
        Some(cwd)
    );
}

#[test]
fn exit_zero_with_json_adds_tags_labels_and_properties() {
    let mut f = fixture();
    script(
        &f.lib,
        "10-add.sh",
        r#"cat >/dev/null; printf '%s' '{"tags":["a"],"labels":["reminder"],"properties":{"k":"v"}}'"#,
        0o755,
    );
    let results = run(&f, Duration::from_secs(10));

    assert!(hooks::apply(&mut f.memory, &results));
    assert_eq!(f.memory.tags, ["a"]);
    assert_eq!(f.memory.hook_labels, ["reminder"]);
    assert_eq!(f.memory.labels, ["reminder"]);
    assert_eq!(f.memory.extra.get("k").and_then(|v| v.as_str()), Some("v"));
    // the same answer twice changes nothing more
    hooks::apply(&mut f.memory, &results);
    assert_eq!(f.memory.tags, ["a"]);
    assert_eq!(f.memory.hook_labels, ["reminder"]);
}

#[test]
fn a_label_the_user_turned_off_stays_off() {
    let mut f = fixture();
    f.memory.label_overrides.insert("reminder".into(), false);
    script(
        &f.lib,
        "10-label.sh",
        r#"cat >/dev/null; printf '%s' '{"labels":["reminder","not-a-label"]}'"#,
        0o755,
    );
    let results = run(&f, Duration::from_secs(10));
    hooks::apply(&mut f.memory, &results);

    assert!(!f.memory.labels.contains(&"reminder".to_string()));
    assert!(!f.memory.hook_labels.contains(&"not-a-label".to_string()));
}

#[test]
fn a_failing_hook_changes_nothing_and_the_next_one_still_runs() {
    let mut f = fixture();
    script(
        &f.lib,
        "10-fails.sh",
        r#"cat >/dev/null; echo broken >&2; printf '%s' '{"tags":["from-failure"]}'; exit 1"#,
        0o755,
    );
    script(
        &f.lib,
        "20-not-json.sh",
        "cat >/dev/null; echo hello",
        0o755,
    );
    script(
        &f.lib,
        "30-works.sh",
        r#"cat >/dev/null; printf '%s' '{"tags":["ok"]}'"#,
        0o755,
    );
    let results = run(&f, Duration::from_secs(10));

    assert_eq!(results.len(), 3);
    assert_eq!(results[0].exit, 1);
    assert_eq!(results[0].stderr, "broken");
    assert!(hooks::result_ok(&results[0]).is_err());
    assert!(results[1].output.is_none());
    hooks::apply(&mut f.memory, &results);
    assert_eq!(f.memory.tags, ["ok"]);
}

#[test]
fn a_hook_that_cannot_start_is_reported_not_fatal() {
    let f = fixture();
    let path = script(&f.lib, "10-bad.sh", "", 0o755);
    std::fs::write(&path, "#!/no/such/interpreter\n").unwrap();
    let results = run(&f, Duration::from_secs(10));

    assert_eq!(results[0].exit, -1);
    assert!(results[0].stderr.starts_with("could not start"));
}

#[test]
fn a_hook_past_its_time_limit_is_stopped() {
    let mut f = fixture();
    script(
        &f.lib,
        "10-slow.sh",
        r#"cat >/dev/null; printf '%s' '{"tags":["late"]}'; exec sleep 30"#,
        0o755,
    );
    let started = Instant::now();
    let results = run(&f, Duration::from_secs(1));

    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(results[0].exit, -1);
    assert!(results[0].stderr.starts_with("timed out after 1 s"));
    assert!(!hooks::apply(&mut f.memory, &results));
    assert!(f.memory.tags.is_empty());
}

#[test]
fn exit_two_is_reported_as_a_veto() {
    let f = fixture();
    script(&f.lib, "10-veto.sh", "cat >/dev/null; exit 2", 0o755);
    let results = run(&f, Duration::from_secs(10));

    assert!(hooks::vetoed(&results));
    assert!(hooks::result_ok(&results[0]).is_ok());
}

#[test]
fn an_event_without_scripts_runs_nothing() {
    let f = fixture();
    assert!(run(&f, Duration::from_secs(10)).is_empty());
    assert!(hooks::scripts(&f.lib, "no-such-event").is_empty());
}

#[test]
fn the_time_limit_also_stops_what_the_hook_started() {
    let f = fixture();
    let survived = f.dir.join("survived");
    script(
        &f.lib,
        "10-spawns.sh",
        &format!(
            "cat >/dev/null; (sleep 2; touch '{}') & sleep 30",
            survived.display()
        ),
        0o755,
    );
    let started = Instant::now();
    let results = run(&f, Duration::from_secs(1));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "did not wait for the child"
    );
    assert!(results[0].stderr.starts_with("timed out after 1 s"));
    std::thread::sleep(Duration::from_secs(2));
    assert!(!survived.exists(), "the program it started was stopped too");
}

#[test]
fn how_each_hook_went_is_noted_in_the_memory() {
    let mut f = fixture();
    script(&f.lib, "10-ok.sh", "cat >/dev/null", 0o755);
    script(
        &f.lib,
        "20-fails.sh",
        "cat >/dev/null; echo no disk >&2; exit 3",
        0o755,
    );
    script(&f.lib, "30-veto.sh", "cat >/dev/null; exit 2", 0o755);
    let results = run(&f, Duration::from_secs(10));
    hooks::record(&mut f.memory, EVENT, &results);

    let runs = &f.memory.runs;
    assert_eq!(runs.len(), 3);
    assert!(runs["hook:on-memory/10-ok.sh"].ok);
    assert!(
        runs["hook:on-memory/30-veto.sh"].ok,
        "holding a memory back is not a failure"
    );
    let failed = &runs["hook:on-memory/20-fails.sh"];
    assert!(!failed.ok);
    assert_eq!(
        failed.error.as_deref(),
        Some("20-fails.sh exited 3: no disk")
    );
    assert_eq!(
        hooks::first_failure(&f.memory).as_deref(),
        failed.error.as_deref()
    );

    // only the failed one is there to try again, while it is installed
    let again = hooks::failed(&f.lib, &f.memory);
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].0, EVENT);
    assert!(again[0].1.ends_with("on-memory/20-fails.sh"));
    std::fs::remove_file(&again[0].1).unwrap();
    assert!(hooks::failed(&f.lib, &f.memory).is_empty());
    hooks::forget_removed(&f.lib, &mut f.memory);
    assert_eq!(f.memory.runs.len(), 2, "its failure is forgotten with it");
    assert_eq!(hooks::first_failure(&f.memory), None);
}

/// In a protected library (docs/VAULT.md) the files a hook is told about are
/// plain copies in a folder of Lake's own, outside the library, and what the
/// hook writes there is kept in the memory's folder, locked.
#[test]
fn in_a_protected_library_a_hook_gets_plain_files_and_what_it_writes_is_kept() {
    use lake_core::library;
    use lake_core::vault::{is_sealed, switch, Key, Vault};
    let mut f = fixture();
    let key = Key::generate();
    switch::turn_on(&f.lib, &key, Vault::new(&key), &mut |_| true).unwrap();
    f.lib.unlock(key).unwrap();
    f.dir = f.lib.root.join("memories/2026/12/25/01TEST");
    std::fs::create_dir_all(&f.dir).unwrap();
    library::write_atomic(&f.dir.join("transcript.json"), b"said").unwrap();
    library::write_atomic(&f.dir.join("original.drp"), b"from the Droplet").unwrap();
    script(
        &f.lib,
        "10-copy.sh",
        "cat >/dev/null; pwd > where; cp transcript.json \"$LAKE_MEMORY_DIR/heard.txt\"; \
         printf '%s' \"${LAKE_PASS:+given}\" > pass; cp original.drp read.drp; \
         printf altered > original.drp",
        0o755,
    );

    let results = run(&f, Duration::from_secs(10));
    assert_eq!(results[0].exit, 0, "{}", results[0].stderr);
    for name in ["transcript.json", "where", "heard.txt"] {
        assert!(
            is_sealed(&std::fs::read(f.dir.join(name)).unwrap()),
            "{name}"
        );
    }
    assert_eq!(
        library::read_to_string(&f.dir.join("heard.txt")).unwrap(),
        "said"
    );
    // a Droplet clip's original is the hook's to read and nobody's to alter
    for name in ["read.drp", "original.drp"] {
        assert_eq!(
            library::read_to_string(&f.dir.join(name)).unwrap(),
            "from the Droplet",
            "{name}"
        );
    }
    let ran_in = library::read_to_string(&f.dir.join("where")).unwrap();
    let ran_in = PathBuf::from(ran_in.trim());
    assert!(!ran_in.starts_with(&f.lib.root));
    assert_eq!(ran_in.file_name(), f.dir.file_name());
    assert!(!ran_in.exists(), "the copy is removed when the hooks ended");
    // and a pass for `lake`, which a plain library has no use for
    assert_eq!(
        library::read_to_string(&f.dir.join("pass")).unwrap(),
        "given"
    );
    let plain = fixture();
    script(
        &plain.lib,
        "10-pass.sh",
        "cat >/dev/null; printf '%s' \"${LAKE_PASS:-none}\" > pass",
        0o755,
    );
    run(&plain, Duration::from_secs(10));
    assert_eq!(
        std::fs::read_to_string(plain.dir.join("pass")).unwrap(),
        "none"
    );
}
