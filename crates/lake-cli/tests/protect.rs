//! `lake protect` and `lake unprotect`, as a person at a terminal meets
//! them: the built `lake` is started and answered prompt by prompt.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use lake_core::memory::Source;
use lake_core::transcript::{Segment, Transcript};
use lake_core::{Index, Library, Memory};

const YES: &str = "Type yes to go on: ";
const CHOOSE: &str = "Choose a passphrase: ";
const AGAIN: &str = "The same passphrase again: ";
const PASSPHRASE: &str = "Passphrase (or the 24 recovery words): ";
const WORD: &str = "Word ";

struct Ran {
    ok: bool,
    out: String,
    err: String,
}

/// Runs `lake` on the library at `root` and types `answers` in, each when
/// the prompt it is for appears. A prompt nobody answers gets the end of
/// the input, as when a person closes the terminal.
fn lake(root: &Path, args: &[&str], answers: &mut dyn FnMut(&str, &str) -> Option<String>) -> Ran {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lake"))
        .arg("--library")
        .arg(root)
        .args(args)
        .env_remove("LAKE_LIBRARY")
        // a home of its own, so that it finds this test's cache folder and
        // never the one of whoever runs the test
        .env("HOME", home(root))
        .env("XDG_CACHE_HOME", home(root).join(".cache"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start lake");
    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut all = String::new();
        stdout.read_to_string(&mut all).unwrap();
        all
    });
    let mut stderr = child.stderr.take().unwrap();
    let (mut err, mut answered) = (String::new(), 0);
    let mut byte = [0u8; 1];
    while stderr.read(&mut byte).unwrap() == 1 {
        err.push(byte[0] as char);
        let asked = &err[answered..];
        let prompt = [YES, CHOOSE, AGAIN, PASSPHRASE]
            .into_iter()
            .find(|p| asked.ends_with(p))
            .or_else(|| {
                let word = asked.rfind(WORD)?;
                let number = asked[word + WORD.len()..].strip_suffix(": ")?;
                number.parse::<usize>().ok().map(|_| &asked[word..])
            });
        if let Some(prompt) = prompt {
            let answer = answers(prompt, &err);
            answered = err.len();
            match (answer, stdin.as_mut()) {
                (Some(answer), Some(stdin)) => writeln!(stdin, "{answer}").unwrap(),
                _ => stdin = None,
            }
        }
    }
    Ran {
        ok: child.wait().unwrap().success(),
        out: out.join().unwrap(),
        err,
    }
}

/// The home folder `lake` is given: beside the library, in the test's own
/// temporary folder.
fn home(root: &Path) -> PathBuf {
    root.parent().unwrap().join("home")
}

/// Where the app's player would keep its copy of the memory `id` in that
/// home (`lake_core::trash::playback_cache`).
fn players_copy(root: &Path, id: &str) -> PathBuf {
    let cache = if cfg!(target_os = "macos") {
        home(root).join("Library").join("Caches")
    } else {
        home(root).join(".cache")
    };
    cache
        .join("audio.droplet.lake")
        .join("playback")
        .join(format!("{id}.wav"))
}

/// The 24 words `lake protect` showed, by their number.
fn words_shown(err: &str) -> BTreeMap<usize, String> {
    let mut words = BTreeMap::new();
    for line in err.lines().filter(|l| l.starts_with("  ")) {
        let mut parts = line.split_whitespace();
        while let (Some(number), Some(word)) = (parts.next(), parts.next()) {
            if let Some(n) = number.strip_suffix('.').and_then(|n| n.parse().ok()) {
                words.insert(n, word.to_string());
            }
        }
    }
    words
}

/// The word a `Word 7: ` prompt asks for.
fn word_asked(prompt: &str, err: &str) -> String {
    let n: usize = prompt[WORD.len()..prompt.len() - 2].parse().unwrap();
    words_shown(err)[&n].clone()
}

/// A plain library with one memory and two notes, and every file of it
/// that a protected library keeps locked, by name.
fn library(tmp: &Path) -> (PathBuf, String, BTreeMap<PathBuf, Vec<u8>>) {
    let lib = Library::open_or_create(tmp.join("Lake")).unwrap();
    let index = Index::open(&lib).unwrap();
    let mut m = Memory::new("01TESTPROTECT".into(), Source::default());
    m.title = "Lunch with Santiago".into();
    let dir = lib.new_memory_dir(&m.id).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let mut t = Transcript::new("fake", "fake-model");
    t.segments.push(Segment {
        start_ms: 0,
        end_ms: 1500,
        text: "Remember to buy milk tomorrow.".into(),
        speaker: None,
        speaker_id: None,
        words: Vec::new(),
    });
    Library::write_transcript(&dir, &t).unwrap();
    Library::write_memory(&dir, &m).unwrap();
    std::fs::write(
        dir.join("memory.md"),
        "# Lunch with Santiago\n\nRemember to buy milk tomorrow.\n",
    )
    .unwrap();
    index.upsert(&dir, &m, Some(&t)).unwrap();
    std::fs::create_dir_all(lib.root.join("notes")).unwrap();
    std::fs::write(lib.root.join("notes").join("Ideas.md"), "call Anna").unwrap();
    std::fs::write(lib.root.join("about-me.md"), "I am Anna's neighbour.").unwrap();
    drop(index);
    let files = locked_places(&lib.root);
    assert_eq!(files.len(), 5, "{:?}", files.keys());
    (lib.root, m.id, files)
}

fn locked_places(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut folders = vec![root.join("memories"), root.join("notes")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    let about = root.join("about-me.md");
    files.insert(about.clone(), std::fs::read(about).unwrap());
    files
}

const LOCKED: &[u8] = b"age-encryption.org/v1\n";

#[test]
fn a_library_is_protected_used_and_unprotected_from_the_terminal() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, id, before) = library(tmp.path());
    let untouched = |root: &Path| {
        assert!(!root.join("vault.json").exists());
        assert_eq!(locked_places(root), before);
    };

    // a person who does not say yes, a passphrase too short, two that
    // differ, a recovery word typed wrong: each time nothing is changed
    let ran = lake(&root, &["protect"], &mut |prompt, _| {
        (prompt == YES).then(|| "y".to_string())
    });
    assert!(
        !ran.ok && ran.err.contains("Nothing was changed"),
        "{}",
        ran.err
    );
    untouched(&root);
    let ran = lake(&root, &["protect"], &mut |prompt, _| match prompt {
        YES => Some("yes".into()),
        CHOOSE => Some("short".into()),
        _ => None,
    });
    assert!(
        !ran.ok && ran.err.contains("at least 8 characters"),
        "{}",
        ran.err
    );
    untouched(&root);
    let ran = lake(&root, &["protect"], &mut |prompt, _| match prompt {
        YES => Some("yes".into()),
        CHOOSE => Some("correct horse battery".into()),
        AGAIN => Some("correct horse batter".into()),
        _ => None,
    });
    assert!(
        !ran.ok && ran.err.contains("were not the same"),
        "{}",
        ran.err
    );
    untouched(&root);
    let ran = lake(&root, &["protect"], &mut |prompt, _| match prompt {
        YES => Some("yes".into()),
        CHOOSE | AGAIN => Some("correct horse battery".into()),
        _ => Some("notaword".into()),
    });
    assert!(
        !ran.ok && ran.err.contains("That is not word"),
        "{}",
        ran.err
    );
    untouched(&root);

    // and one who does it all. The player's plain copy of the recording,
    // kept outside the library, goes with it; another library's stays.
    // (Windows finds the cache folder without asking the environment, so
    // there the program cannot be shown this test's folder: the two files
    // are where it does not look, and that part is not checked.)
    let (copy, another) = (
        players_copy(&root, &id),
        players_copy(&root, "01ANOTHERLIBRARY"),
    );
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::write(&copy, b"RIFF").unwrap();
    std::fs::write(&another, b"RIFF").unwrap();
    let ran = lake(&root, &["protect"], &mut |prompt, err| match prompt {
        YES => Some("yes".into()),
        CHOOSE | AGAIN => Some("correct horse battery".into()),
        word => Some(word_asked(word, err)),
    });
    assert!(ran.ok, "{}", ran.err);
    assert!(ran.out.contains("5 files locked"), "{}", ran.out);
    assert!(
        ran.out.contains("This library is protected."),
        "{}",
        ran.out
    );
    if cfg!(not(windows)) {
        assert!(ran.err.contains("Removed 1 plain copy"), "{}", ran.err);
        assert!(!copy.exists() && another.exists());
    }
    let words = words_shown(&ran.err);
    assert_eq!(words.len(), 24, "{}", ran.err);
    assert_eq!(
        ran.err.matches(WORD).count(),
        3,
        "three words are asked back"
    );
    assert!(
        !ran.out.contains(&words[&1]),
        "the words go to the terminal only"
    );
    let locked = locked_places(&root);
    assert_eq!(locked.len(), before.len());
    for (path, bytes) in &locked {
        assert!(
            bytes.starts_with(LOCKED),
            "{} is not locked",
            path.display()
        );
    }
    assert!(!std::fs::read(root.join("lake.sqlite"))
        .unwrap()
        .starts_with(b"SQLite format 3"));
    let vault = std::fs::read_to_string(root.join("vault.json")).unwrap();
    assert!(!vault.contains("state"), "{vault}");
    assert!(std::fs::read_to_string(root.join("lake.toml"))
        .unwrap()
        .contains("format = 2"));

    // every command asks first, and gives nothing to a wrong answer or none
    let pass = &mut |prompt: &str, _: &str| {
        (prompt == PASSPHRASE).then(|| "correct horse battery".to_string())
    };
    let ran = lake(&root, &["list"], pass);
    assert!(ran.ok, "{}", ran.err);
    assert!(
        ran.err.contains("This library is protected."),
        "{}",
        ran.err
    );
    assert!(ran.out.contains("Lunch with Santiago"), "{}", ran.out);
    let ran = lake(&root, &["show", &id], pass);
    assert!(
        ran.ok && ran.out.contains("buy milk"),
        "{} {}",
        ran.out,
        ran.err
    );
    let ran = lake(&root, &["list"], &mut |prompt, _| {
        (prompt == PASSPHRASE).then(|| "not the passphrase".to_string())
    });
    assert!(!ran.ok && ran.out.is_empty(), "{}", ran.out);
    assert!(
        ran.err.contains("does not open this library"),
        "{}",
        ran.err
    );
    let ran = lake(&root, &["show", &id], &mut |_, _| None);
    assert!(!ran.ok && ran.out.is_empty(), "{}", ran.out);

    // the 24 words open it as the passphrase does
    let all: Vec<&str> = words.values().map(String::as_str).collect();
    let ran = lake(&root, &["list"], &mut |prompt, _| {
        (prompt == PASSPHRASE).then(|| all.join(" "))
    });
    assert!(
        ran.ok && ran.out.contains("Lunch with Santiago"),
        "{}",
        ran.err
    );

    // another passphrase: asked for the one it has, which a wrong answer
    // is not, and then the new one opens it and the old one does not
    let ran = lake(&root, &["passphrase"], &mut |prompt, _| match prompt {
        PASSPHRASE => Some("not the passphrase".into()),
        _ => Some("staple battery horse".into()),
    });
    assert!(
        !ran.ok && ran.err.contains("does not open this library"),
        "{}",
        ran.err
    );
    let ran = lake(&root, &["passphrase"], &mut |prompt, _| match prompt {
        PASSPHRASE => Some("correct horse battery".into()),
        CHOOSE => Some("staple battery horse".into()),
        _ => Some("staple battery hors".into()),
    });
    assert!(
        !ran.ok && ran.err.contains("were not the same"),
        "{}",
        ran.err
    );
    let ran = lake(&root, &["list"], pass);
    assert!(ran.ok, "{}", ran.err);
    let ran = lake(&root, &["passphrase"], &mut |prompt, _| match prompt {
        PASSPHRASE => Some("correct horse battery".into()),
        _ => Some("staple battery horse".into()),
    });
    assert!(
        ran.ok && ran.out.contains("The passphrase is changed"),
        "{} {}",
        ran.out,
        ran.err
    );
    assert_eq!(locked_places(&root), locked);
    let ran = lake(&root, &["list"], pass);
    assert!(
        !ran.ok && ran.err.contains("does not open this library"),
        "{}",
        ran.err
    );
    // the words open it as before, and are shown again for the passphrase,
    // on the terminal only
    let ran = lake(&root, &["list"], &mut |prompt, _| {
        (prompt == PASSPHRASE).then(|| all.join(" "))
    });
    assert!(ran.ok, "{}", ran.err);
    let ran = lake(&root, &["passphrase", "--words"], &mut |prompt, _| {
        (prompt == PASSPHRASE).then(|| "staple battery horse".to_string())
    });
    assert!(ran.ok, "{}", ran.err);
    assert_eq!(words_shown(&ran.err), words);
    assert!(ran.out.is_empty(), "{}", ran.out);
    // and back, with the words in place of a passphrase that was forgotten
    let ran = lake(&root, &["passphrase"], &mut |prompt, _| match prompt {
        PASSPHRASE => Some(all.join(" ")),
        _ => Some("correct horse battery".into()),
    });
    assert!(ran.ok, "{}", ran.err);

    // every locked file reads to its end; asking to protect again finds
    // nothing left to do
    let ran = lake(&root, &["protect", "--check"], pass);
    assert!(
        ran.ok && ran.out.contains("5 locked files read"),
        "{} {}",
        ran.out,
        ran.err
    );
    let ran = lake(&root, &["protect"], pass);
    assert!(
        ran.ok && ran.out.contains("0 files locked now, 5 were"),
        "{}",
        ran.out
    );
    assert_eq!(locked_places(&root), locked);

    // back to a plain library, every file as it was
    let ran = lake(&root, &["unprotect"], &mut |prompt, _| match prompt {
        PASSPHRASE => Some("correct horse battery".into()),
        _ => Some("no".into()),
    });
    assert!(
        !ran.ok && ran.err.contains("Nothing was changed"),
        "{}",
        ran.err
    );
    assert_eq!(locked_places(&root), locked);
    let ran = lake(&root, &["unprotect"], &mut |prompt, _| match prompt {
        PASSPHRASE => Some("correct horse battery".into()),
        _ => Some("yes".into()),
    });
    assert!(ran.ok, "{}", ran.err);
    assert!(ran.out.contains("5 files unlocked"), "{}", ran.out);
    untouched(&root);
    assert!(std::fs::read_to_string(root.join("lake.toml"))
        .unwrap()
        .contains("format = 1"));
    let ran = lake(&root, &["list"], &mut |_, _| {
        panic!("a plain library asks nothing")
    });
    assert!(
        ran.ok && ran.out.contains("Lunch with Santiago"),
        "{}",
        ran.err
    );
    let ran = lake(&root, &["unprotect"], &mut |_, _| None);
    assert!(
        !ran.ok && ran.err.contains("not a protected one"),
        "{}",
        ran.err
    );
}

/// A hook that runs `lake` itself works in a protected library as it does
/// in a plain one: Lake hands the hook a pass (docs/HOOKS.md), so the
/// hook's `lake` opens the library without a passphrase. The pass is good
/// while the hook runs and not after, and it does not turn protection off.
#[cfg(unix)]
#[test]
fn a_hook_runs_lake_in_a_protected_library_without_the_passphrase() {
    use lake_core::vault::{switch, Key, SecretString, Vault};
    use std::os::unix::fs::PermissionsExt;
    const WORDS: &str = "correct horse battery";

    let tmp = tempfile::tempdir().unwrap();
    let (root, id, _) = library(tmp.path());
    let out = tmp.path().join("seen");
    std::fs::create_dir_all(&out).unwrap();
    let hook = root.join("hooks").join("on-export").join("10-ask-lake.sh");
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\n\
             lake='{lake}'\n\
             cat > /dev/null\n\
             \"$lake\" --library '{root}' show \"$LAKE_MEMORY_ID\" > '{out}/show' 2> '{out}/show.err'\n\
             echo $? > '{out}/show.exit'\n\
             \"$lake\" --library '{root}' unprotect < /dev/null > /dev/null 2> '{out}/unprotect.err'\n\
             echo $? > '{out}/unprotect.exit'\n\
             \"$lake\" --library '{root}' passphrase --words < /dev/null > '{out}/words' 2> '{out}/words.err'\n\
             echo $? > '{out}/words.exit'\n\
             printf '%s' \"$LAKE_PASS\" > '{out}/pass'\n",
            lake = env!("CARGO_BIN_EXE_lake"),
            root = root.display(),
            out = out.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let seen = |name: &str| std::fs::read_to_string(out.join(name)).unwrap();
    let export = |answers: &mut dyn FnMut(&str, &str) -> Option<String>| {
        let to = tmp.path().join("notes-out");
        let _ = std::fs::remove_dir_all(&to);
        lake(&root, &["export", "--to", to.to_str().unwrap()], answers)
    };

    // a plain library: the hook's `lake` shows the memory
    let ran = export(&mut |_, _| panic!("a plain library asks nothing"));
    assert!(ran.ok, "{}", ran.err);
    assert_eq!(seen("show.exit").trim(), "0", "{}", seen("show.err"));
    assert!(seen("show").contains("buy milk"));
    assert_eq!(seen("pass"), "", "a plain library needs no pass");

    // the same library protected: the same, and nothing was asked of the hook
    let recovery = {
        use lake_core::vault::ExposeSecret;
        let lib = Library::open_or_create(&root).unwrap();
        let key = Key::generate();
        let mut vault = Vault::new(&key);
        vault
            .set_passphrase_at(&key, SecretString::from(WORDS), 10)
            .unwrap();
        switch::turn_on(&lib, &key, vault, &mut |_| true).unwrap();
        key.recovery_words().expose_secret().to_string()
    };
    std::fs::remove_dir_all(&out).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    let ran = export(&mut |prompt, _| (prompt == PASSPHRASE).then(|| WORDS.to_string()));
    assert!(ran.ok, "{}", ran.err);
    assert_eq!(seen("show.exit").trim(), "0", "{}", seen("show.err"));
    assert!(seen("show").contains("buy milk"));
    assert!(
        !seen("show.err").contains("Passphrase"),
        "{}",
        seen("show.err")
    );

    // the pass does not stand in for the passphrase where protection ends
    assert_ne!(seen("unprotect.exit").trim(), "0");
    assert!(root.join("vault.json").exists());
    assert!(std::fs::read(root.join("about-me.md"))
        .unwrap()
        .starts_with(LOCKED));

    // nor where the recovery words are shown
    assert_ne!(seen("words.exit").trim(), "0");
    let first = recovery.split_whitespace().next().unwrap();
    assert!(
        !seen("words").contains(first) && !seen("words.err").contains(&recovery),
        "the hook was shown the recovery words"
    );

    // and once the hook has ended, what it was given opens nothing
    let pass = seen("pass");
    assert!(!pass.is_empty());
    let late = Command::new(env!("CARGO_BIN_EXE_lake"))
        .arg("--library")
        .arg(&root)
        .args(["show", &id])
        .env("LAKE_PASS", &pass)
        .env("HOME", home(&root))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!late.status.success());
    assert!(late.stdout.is_empty());
}
