//! `lake` starts where the first thread of a program has little stack.
//! Windows gives it 1 MB, and the table of commands alone needs more than
//! that in a build without optimisation.
#![cfg(unix)]

use std::process::Command;

#[test]
fn lake_starts_with_the_stack_a_windows_program_gets() {
    // the shell lowers its own limit, then becomes `lake`
    let ran = Command::new("sh")
        .arg("-c")
        .arg(r#"ulimit -s 1024 && exec "$0" --help"#)
        .arg(env!("CARGO_BIN_EXE_lake"))
        .output()
        .expect("start lake");
    let (out, err) = (
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr),
    );
    assert!(ran.status.success(), "{err}");
    assert!(out.contains("protect") && out.contains("reindex"), "{out}");
}
