//! docs/HOOKS.md on Windows, where no executable bit says what a hook is.
#![cfg(windows)]
use std::time::Duration;

use lake_core::hooks;
use lake_core::memory::{Memory, Source};
use lake_core::Library;

#[test]
fn a_cmd_file_runs_and_other_files_are_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
    let dir = tmp.path().join("memory");
    std::fs::create_dir_all(&dir).unwrap();
    let hooks_dir = lib.hooks_dir().join("on-memory");
    std::fs::write(
        hooks_dir.join("10-tag.cmd"),
        "@echo {\"tags\":[\"from-cmd\"]}\r\n",
    )
    .unwrap();
    std::fs::write(hooks_dir.join("README.md"), "notes about my hooks").unwrap();
    std::fs::write(hooks_dir.join("20-unix.sh"), "#!/bin/sh\nexit 1\n").unwrap();

    let mut m = Memory::new("01TEST".into(), Source::default());
    let results = hooks::run(&lib, "on-memory", &dir, &m, Duration::from_secs(30));
    let names: Vec<&str> = results.iter().map(|r| r.script.as_str()).collect();
    assert_eq!(names, ["10-tag.cmd"]);
    assert_eq!(results[0].exit, 0, "{}", results[0].stderr);
    assert!(hooks::apply(&mut m, &results));
    assert_eq!(m.tags, ["from-cmd"]);
}
