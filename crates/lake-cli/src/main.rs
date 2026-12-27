//! `lake`: everything the desktop app does, from a terminal.
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand};
use lake_core::engines::Engines;
use lake_core::engines::{Embedder, Router};
use lake_core::transcript::duration_text;
use lake_core::vault::{switch, ExposeSecret, Key, SecretString, Vault};
use lake_core::{Index, Library};
use lake_ml::{E5Router, ModelManager, TitlingEnricher};

#[derive(Parser)]
#[command(
    name = "lake",
    version,
    about = "Lake: memories from your recordings, all on this computer"
)]
struct Cli {
    /// Library folder (default: ~/Lake or $LAKE_LIBRARY)
    #[arg(long, global = true)]
    library: Option<PathBuf>,
    /// JSON output where it makes sense
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Import audio files (or folders of them) and process them
    Import {
        paths: Vec<PathBuf>,
        /// Use this model instead of the configured one
        #[arg(long)]
        model: Option<String>,
    },
    /// Record from the microphone, then import it (Enter or --seconds stops)
    Record {
        /// Stop after this many seconds
        #[arg(long)]
        seconds: Option<u64>,
        /// Input device name (see --list-devices)
        #[arg(long)]
        device: Option<String>,
        /// Print the input devices and exit
        #[arg(long)]
        list_devices: bool,
        /// Keep the WAV in <library>/inbox instead of importing it
        #[arg(long)]
        no_import: bool,
    },
    /// Re-run the stages a memory still needs (after a crash or a failure)
    Resume { id: String },
    /// Transcribe memories again with the current model and audio settings
    /// (labels, title and summary are redone; labels you set by hand are kept)
    Retranscribe {
        /// Memory ids (see `lake list`)
        ids: Vec<String>,
        /// Every memory in the library
        #[arg(long, conflicts_with = "ids")]
        all: bool,
    },
    /// Who speaks when: label a memory's speakers again, or diarize any
    /// audio file (prints the turns, or RTTM with --rttm)
    Speakers {
        /// A memory id, or the path of an audio file
        #[arg(required_unless_present = "droplet")]
        target: Option<String>,
        /// Every Droplet clip in the library, oldest first
        #[arg(long, conflicts_with = "target")]
        droplet: bool,
        /// Print RTTM lines (for scoring against a reference)
        #[arg(long)]
        rttm: bool,
        /// Voice print every n-th window (default 2)
        #[arg(long)]
        every: Option<usize>,
        /// Clustering threshold (default 0.80)
        #[arg(long)]
        threshold: Option<f32>,
        /// How alike two voices of a clip must be to count as one person,
        /// as a share of what one person's prints would be (default 0.80,
        /// 0 never joins)
        #[arg(long)]
        same_voice: Option<f32>,
        /// Threads (default: all cores, at most 8)
        #[arg(long, default_value_t = 0)]
        threads: usize,
    },
    /// Name a speaker in a memory: Lake remembers the voice and recognises it
    /// in later recordings (`lake name <id> S2 Anna`; "me" marks the wearer)
    Name {
        id: String,
        /// Speaker id from `lake show` (S1, S2...)
        speaker: String,
        /// The name, or "me"
        name: String,
    },
    /// The voices Lake knows (--forget <id>, or --rename <id> <name>)
    Voices {
        #[arg(long)]
        forget: Option<String>,
        #[arg(long, num_args = 2, value_names = ["ID", "NAME"])]
        rename: Option<Vec<String>>,
    },
    /// The cleaned 16 kHz track Lake transcribes (hum, noise, two mics into
    /// one): write it for audio files, or with --compare transcribe memories
    /// with and without cleaning and print both (nothing in the library changes)
    Prep {
        /// Audio files; with --compare, memory ids
        inputs: Vec<String>,
        /// Folder for the WAVs and transcripts (default: next to each file)
        #[arg(long)]
        out: Option<PathBuf>,
        /// Treat a stereo file as a Droplet's two mics (default: by its name)
        #[arg(long)]
        two_mic: Option<bool>,
        /// Transcribe memories both ways and compare
        #[arg(long)]
        compare: bool,
        /// With --compare: every Droplet clip in the library
        #[arg(long, conflicts_with = "inputs")]
        droplet: bool,
    },
    /// List memories, newest first
    List {
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Only the memories that carry this tag (in the app: `#tag` in search)
        #[arg(long)]
        tag: Option<String>,
    },
    /// Show one memory (the note, or --json for the record)
    Show { id: String },
    /// Find the moments that fit these words: what was said, by whom, and
    /// where in which memory. A word need not be spelled as it was said, and
    /// not every word has to be there
    Search {
        query: String,
        /// How many memories to list
        #[arg(long, default_value_t = 30)]
        limit: usize,
        /// Match words only, not meaning (the meaning model takes a second
        /// or two to load)
        #[arg(long)]
        words_only: bool,
        /// Only memories recorded on or after this day (2026-12-01) or moment (RFC 3339)
        #[arg(long)]
        since: Option<String>,
        /// Only memories recorded up to and including this day, or before this moment
        #[arg(long)]
        until: Option<String>,
    },
    /// List the labels, or make or remove one of your own: `lake labels add
    /// "Shopping list"`, `lake labels remove shopping-list`
    Labels {
        #[command(subcommand)]
        cmd: Option<LabelsCmd>,
    },
    /// Turn a label on or off on a memory (Lake learns from it), or `auto` to
    /// hand it back to Lake. Labels: memory, conversation, reminder and your own
    /// (`lake labels`)
    Label {
        id: String,
        label: String,
        #[arg(value_parser = ["on", "off", "auto"])]
        state: String,
    },
    /// Sort memories again with the router (keeps the labels you set by hand),
    /// or score a text: `lake route --text "remind me to call Anna"`
    Route {
        /// Memory ids
        ids: Vec<String>,
        /// Every memory in the library
        #[arg(long)]
        all: bool,
        /// Score this text instead of a memory and print every label
        #[arg(long)]
        text: Option<String>,
    },
    /// Write every transcribed memory as one JSON line: its text as the router
    /// reads it, its labels, which of them you set by hand, and where its audio
    /// is. For testing or retraining the router on your own clips. The file
    /// holds what you said: it is written where you ask and goes nowhere else.
    Dataset {
        /// The file to write (JSON Lines)
        file: PathBuf,
        /// Only memories with a label set by hand
        #[arg(long)]
        checked: bool,
    },
    /// Set the title of a memory
    Title { id: String, title: String },
    /// Tick off one of a memory's to-dos (`lake show` lists them): its number,
    /// 1 for the first, or its text. --undo unticks it
    Done {
        id: String,
        todo: String,
        #[arg(long)]
        undo: bool,
    },
    /// Delete a memory (it moves to <library>/trash and goes for good after 30 days)
    Delete { id: String },
    /// Deleted memories still in the trash; `trash empty` removes them for good now
    Trash {
        #[command(subcommand)]
        cmd: Option<TrashCmd>,
    },
    /// Settings: print lake.toml, or set one key (`config set export.enabled true`)
    Config {
        #[command(subcommand)]
        cmd: Option<ConfigCmd>,
    },
    /// Export every memory to the configured notes folder (or --to DIR)
    Export {
        #[arg(long)]
        to: Option<PathBuf>,
        #[arg(long, default_value = "obsidian")]
        template: String,
    },
    /// Past searches the app kept on this computer: list them, or `searches clear`.
    /// Stop keeping them with `config set search.remember false`.
    Searches {
        #[command(subcommand)]
        cmd: Option<SearchesCmd>,
    },
    /// Rebuild the index from the files in the library
    Reindex,
    /// Lock this library with a key of its own: every recording, transcript
    /// and note in it becomes a file that only your passphrase or your 24
    /// recovery words open. Asks for both on the terminal. Run it again to
    /// go on after it was stopped (docs/VAULT.md)
    Protect {
        /// Change nothing: read every locked file to its end
        #[arg(long)]
        check: bool,
    },
    /// Make a protected library a plain one again: every file unlocked, as
    /// it was before `lake protect`
    Unprotect,
    /// Change the passphrase of a protected library. Asks for the one it
    /// has (or the 24 recovery words) and then for the new one. The
    /// recovery words stay the same
    Passphrase {
        /// Change nothing: show the 24 recovery words again
        #[arg(long)]
        words: bool,
    },
    /// Check the library, the models and the machine
    Doctor,
    /// Models: list, pull <id>, remove <id>
    Models {
        #[command(subcommand)]
        cmd: ModelsCmd,
    },
    /// Print the library folder, or the folder of one memory
    Where { id: Option<String> },
    /// Rules: when this happens and this holds, do that (docs/RULES.md).
    /// Without a subcommand, lists them
    Rules {
        #[command(subcommand)]
        cmd: Option<RulesCmd>,
    },
    /// What is waiting for you: to-dos Lake heard and what your rules put
    /// in Needs you, until ticked off with `lake done`
    Needs,
    /// Connections to outside services, each with your own key
    /// (docs/CONNECTIONS.md). Alone: list them. `lake connect <id>` sets one
    /// up: the key is read from the prompt or from standard input, never
    /// from an argument. Also: `test <id>`, `choices <id> <step>` (what a
    /// step can pick from, such as `database`), `off <id>`, `forget <id>`,
    /// `cap <id> <name> <a day>`, and for plugins `call <action>` (JSON in on
    /// standard input, JSON out)
    Connect {
        words: Vec<String>,
        /// A choice of setup, such as --set model=...; repeat for more
        #[arg(long, value_name = "NAME=VALUE")]
        set: Vec<String>,
    },
    /// The plugins Lake knows, what each offers to rules, and how its
    /// actions last went (docs/PLUGINS.md)
    Plugins,
    /// Prompts you keep to start a rule's prompt from, one file each in the
    /// library's prompts folder. Alone: list them. Also `show <name>`,
    /// `save <name>` (the text on standard input) and `remove <name>`
    Prompts { words: Vec<String> },
    /// The hook scripts installed in <library>/hooks and how each last went
    /// (docs/HOOKS.md)
    Hooks,
    /// What happened in the library, one JSON line per event, oldest first
    /// (docs/EVENTS.md)
    Events {
        /// Only events after this number (`seq` of the last one you saw)
        #[arg(long, default_value_t = 0)]
        after: i64,
        /// Only events of this kind, e.g. memory.ready
        #[arg(long)]
        kind: Option<String>,
        /// Keep running and print new events as they happen
        #[arg(long)]
        follow: bool,
    },
}

/// A day ("2026-12-01", on this computer's clock) or a moment (RFC 3339) as
/// a point in time. A day given as an end means through the end of that day.
fn moment_of(text: &str, end: bool) -> Result<jiff::Timestamp> {
    if let Ok(t) = text.parse::<jiff::Timestamp>() {
        return Ok(t);
    }
    let day: jiff::civil::Date = text
        .parse()
        .map_err(|_| anyhow::anyhow!("{text}: give a day like 2026-12-01 or an RFC 3339 time"))?;
    let day = if end { day.tomorrow()? } else { day };
    Ok(day.to_zoned(jiff::tz::TimeZone::system())?.timestamp())
}

#[derive(Subcommand)]
enum TrashCmd {
    /// Print them, the longest deleted first (or --json)
    List,
    /// Remove them all for good, now
    Empty,
}

#[derive(Subcommand)]
enum SearchesCmd {
    /// Print them, oldest first (or --json)
    List,
    /// Forget them all
    Clear,
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// Print lake.toml (or --json)
    Get,
    /// Set one key: a dotted path and a value (true, 4, 1.5, or text)
    Set { key: String, value: String },
}

#[derive(Subcommand)]
enum RulesCmd {
    /// Read every rule file and say what is wrong with it
    Check,
    /// Show what the rules would do with a memory, without doing it
    Test {
        id: String,
        /// The event to play: memory.ready, memory.changed, or one of yours
        #[arg(long, default_value = "memory.ready")]
        event: String,
    },
    /// Try one rule on a memory: what each step would make and what it
    /// would send. Nothing is sent or written
    Try { id: String, rule: String },
    /// Show what rules did to a memory and why each holds for it or not.
    /// With a rule's id, that rule alone
    Explain { id: String, rule: Option<String> },
    /// Switch a rule on
    On { rule: String },
    /// Switch a rule off
    Off { rule: String },
    /// Hand the rules every event they have not seen yet, and go on with
    /// any run of a rule with steps that was cut short
    Run,
    /// Take back what a rule added to a memory
    Undo { id: String, rule: String },
    /// Run a rule's steps again for a memory, from the step it stopped at
    /// or from --step. The results of the steps above are reused
    Retry {
        id: String,
        rule: String,
        /// The step to start again from, counted from 1
        #[arg(long)]
        step: Option<usize>,
    },
    /// Say that a step which may have been done when Lake stopped was
    /// done, and go on with the step after it
    Done { id: String, rule: String },
    /// Say yes to a step that waits before it sends (`lake needs` lists
    /// them): it sends the values shown and the rule goes on
    Approve {
        id: String,
        rule: String,
        /// Change a value first: --set "Name=value" (the value as JSON, or as text)
        #[arg(long)]
        set: Vec<String>,
        /// This step of this rule need not ask again
        #[arg(long)]
        stop_asking: bool,
    },
    /// Say no to a step that waits before it sends. The rule ends there
    /// for this memory and what it made so far is kept
    Reject { id: String, rule: String },
    /// Make a step ask before it sends again, after `approve --stop-asking`
    Ask { rule: String, step: usize },
    /// Save a rule the way the Rules page does, from JSON in a file or on
    /// standard input (-): {"title", "groups": [[{"field", "op", "values"}]],
    /// "then": [{"action", "args"}]}. The tests of a group must all hold and
    /// one group is enough. With "id" it replaces that rule
    Save { file: String },
    /// Remove a rule made on the Rules page or with `save`
    Remove { rule: String },
    /// Show what rules did, newest first. With a memory's id, to that memory
    Log {
        id: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
}

#[derive(Subcommand)]
enum LabelsCmd {
    /// Make a label of your own
    Add {
        name: String,
        /// Which of the app's label colours it wears, from 1 to 6
        #[arg(long)]
        color: Option<u8>,
    },
    /// Remove a label of your own. Memories that carry it are not rewritten
    Remove { id: String },
}

#[derive(Subcommand)]
enum ModelsCmd {
    List,
    Pull { id: String },
    Remove { id: String },
}

/// One line of `lake dataset`. `set_by_hand` holds the labels the user turned
/// on or off themselves (also when they agreed with Lake): those are checked
/// answers. `lake` is what the router said on its own.
fn dataset_row(
    dir: &std::path::Path,
    m: &lake_core::Memory,
    t: &lake_core::transcript::Transcript,
) -> serde_json::Value {
    serde_json::json!({
        "id": m.id,
        "when": m.when(),
        "duration_ms": m.duration_ms,
        "droplet": m.source.is_droplet(),
        "language": t.language,
        "text": lake_ml::router::routing_text(t),
        "labels": m.labels,
        "set_by_hand": m.label_overrides,
        "lake": m.routing.iter().map(|s| (s.label.clone(), s.score)).collect::<std::collections::BTreeMap<_, _>>(),
        "router": m.provenance.router,
        "transcriber": m.provenance.transcriber,
        "media_parts": m.media_parts,
        "title": m.title,
        "title_by_hand": m.title_by.as_deref() == Some("user"),
        "audio": Library::source_file(dir, m),
        "transcript": dir.join(lake_core::library::TRANSCRIPT_JSON),
    })
}

fn open(cli: &Cli) -> Result<(Library, Index)> {
    let root = cli.library.clone().unwrap_or_else(Library::default_root);
    let lib = Library::open_or_create(&root)?;
    // a protected library is opened by the person, each time they run `lake`
    if let Some(vault) = lib.vault()? {
        match vault.state.as_deref() {
            None => {}
            Some(lake_core::vault::switch::TURNING_OFF) => bail!(
                "Unprotecting this library was started and not finished. \
                 `lake unprotect` finishes it."
            ),
            Some(_) => bail!(
                "Protecting this library was started and not finished. `lake protect` \
                 finishes it, `lake unprotect` takes it back."
            ),
        }
        // nothing is asked of a `lake` that a hook, a plugin's program or a
        // script runs while Lake has the library open: Lake gave that
        // program a pass. `lake protect`, `lake unprotect` and `lake passphrase`
        // take none.
        match lake_core::vault::pass::from_env(&vault) {
            Some(key) => lib.unlock(key)?,
            None => drop(unlock(&lib, &vault)?),
        }
    }
    let index = Index::open(&lib)?;
    Ok((lib, index))
}

/// One line typed without being shown, or the next line of what is piped
/// in. The words asking for it go to the terminal either way.
fn read_secret(prompt: &str) -> Result<SecretString> {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        eprint!("{prompt}");
        eprintln!();
    }
    read_key(prompt)
        .map(SecretString::from)
        .map_err(|_| anyhow!("nothing was typed"))
}

/// One line typed and shown.
fn read_line(prompt: &str) -> Result<String> {
    use std::io::Write;
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

/// Asks for the passphrase of a protected library, or its 24 recovery
/// words, and unlocks it for this run of `lake`. Three tries at a terminal.
fn unlock(lib: &Library, vault: &Vault) -> Result<Key> {
    use std::io::IsTerminal;
    let tries = if std::io::stdin().is_terminal() { 3 } else { 1 };
    eprintln!("This library is protected.");
    for left in (0..tries).rev() {
        let typed = read_secret("Passphrase (or the 24 recovery words): ")?;
        match vault.unlock_with(&typed) {
            Ok(key) => {
                lib.unlock(key.clone())?;
                return Ok(key);
            }
            Err(e) if left > 0 => eprintln!("{e}. Try again."),
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!("the last try returns")
}

/// A line of progress for `lake protect` and `lake unprotect`.
fn switch_progress(what: &'static str) -> impl FnMut(&switch::Step) -> bool {
    use std::io::IsTerminal;
    let shown = std::io::stderr().is_terminal();
    move |step| {
        if shown {
            eprint!("\r  {what} {} of {} files", step.done, step.of);
            if step.done == step.of {
                eprintln!();
            }
        }
        true
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

/// What was left as it is, if anything, and the player's copies that went.
fn say_left(report: &switch::Report) {
    if report.copies > 0 {
        eprintln!(
            "Removed {} plain cop{} of recordings that the app's player kept outside the library.",
            report.copies,
            if report.copies == 1 { "y" } else { "ies" }
        );
    }
    if report.left.is_empty() {
        return;
    }
    eprintln!("Left as they are (links, and files locked with another key):");
    for path in &report.left {
        eprintln!("  {}", path.display());
    }
}

/// `lake protect`.
fn protect(cli: &Cli, check: bool) -> Result<()> {
    let root = cli.library.clone().unwrap_or_else(Library::default_root);
    let lib = Library::open_or_create(&root)?;
    if !lake_core::index::can_lock() {
        bail!("This build of Lake cannot protect a library.");
    }
    if let Some(vault) = lib.vault()? {
        if vault.state.as_deref() == Some(switch::TURNING_OFF) {
            bail!(
                "Unprotecting this library was started and not finished. \
                 `lake unprotect` finishes it."
            );
        }
        let key = unlock(&lib, &vault)?;
        if check {
            if vault.state.is_some() {
                bail!("Protecting this library was not finished. `lake protect` finishes it.");
            }
            let report = switch::check(&lib, &key, &mut switch_progress("read"))?;
            drop(Index::open(&lib)?);
            println!(
                "{} locked files read to their end ({}), and the index opens.",
                report.already,
                megabytes(report.bytes)
            );
            say_left(&report);
            return Ok(());
        }
        // going on where it stopped, or locking what arrived plain since
        let report = switch::turn_on(&lib, &key, vault, &mut switch_progress("locked"))?;
        println!(
            "{} files locked now, {} were locked already. This library is protected.",
            report.changed, report.already
        );
        say_left(&report);
        return Ok(());
    }
    if check {
        bail!("This library is not a protected one.");
    }

    eprintln!(
        "This locks every recording, transcript and note in {} with a key of its own.\n\
         \n\
         - Close the Lake app first, and leave the library alone until this is done.\n\
         - You will choose a passphrase and be shown 24 recovery words. Whoever has either\n\
         \x20 can open the library. Without both of them nobody can: not you, and not us.\n\
         - The Lake app and `lake` ask for the passphrase each time they start.\n\
         - `lake unprotect` makes it a plain library again, every file as it was.\n\
         - If this is stopped halfway, nothing is lost: run it again to go on.\n",
        lib.root.display()
    );
    if read_line("Type yes to go on: ")? != "yes" {
        bail!("Nothing was changed.");
    }
    let passphrase = choose_passphrase()?;
    let key = Key::generate();
    let mut vault = Vault::new(&key);
    vault.set_passphrase(&key, passphrase)?;

    let words = key.recovery_words();
    let words: Vec<&str> = words.expose_secret().split_whitespace().collect();
    show_words(&words);
    for n in lake_core::vault::asked_back(words.len()) {
        let typed = read_line(&format!("Word {}: ", n + 1))?;
        if !typed.eq_ignore_ascii_case(words[n]) {
            bail!("That is not word {}. Nothing was changed.", n + 1);
        }
    }

    let report = switch::turn_on(&lib, &key, vault, &mut switch_progress("locked"))?;
    println!(
        "{} files locked ({}). This library is protected.",
        report.changed,
        megabytes(report.bytes)
    );
    say_left(&report);
    Ok(())
}

/// Asks for a new passphrase, twice.
fn choose_passphrase() -> Result<SecretString> {
    let passphrase = read_secret("Choose a passphrase: ")?;
    if passphrase.expose_secret().chars().count() < lake_core::vault::SHORTEST_PASSPHRASE {
        bail!(
            "A passphrase needs at least {} characters. Nothing was changed.",
            lake_core::vault::SHORTEST_PASSPHRASE
        );
    }
    let again = read_secret("The same passphrase again: ")?;
    if again.expose_secret() != passphrase.expose_secret() {
        bail!("The two were not the same. Nothing was changed.");
    }
    Ok(passphrase)
}

/// The 24 recovery words on the terminal, down the columns as they are
/// written on paper. Never on standard output, which may be a file.
fn show_words(words: &[&str]) {
    eprintln!("\nYour 24 recovery words. Write them on paper, in this order, and keep the paper");
    eprintln!("somewhere safe. They open the library if the passphrase is ever forgotten.\n");
    for row in 0..6 {
        let line: Vec<String> = (0..4)
            .map(|col| {
                let n = row + col * 6;
                format!("{:>2}. {:<10}", n + 1, words[n])
            })
            .collect();
        eprintln!("  {}", line.join(" "));
    }
    eprintln!();
}

/// `lake passphrase`: another passphrase for a protected library, or with
/// `words` its recovery words once more. Either way the person is asked
/// for the passphrase the library has (or the words): a pass is not taken.
fn passphrase(cli: &Cli, words: bool) -> Result<()> {
    let root = cli.library.clone().unwrap_or_else(Library::default_root);
    let lib = Library::open_or_create(&root)?;
    let Some(vault) = lib.vault()? else {
        bail!("This library is not a protected one.");
    };
    if vault.state.is_some() {
        bail!(
            "Protecting this library, or unprotecting it, was started and not finished. \
             `lake protect` or `lake unprotect` finishes it."
        );
    }
    let key = unlock(&lib, &vault)?;
    if words {
        let words = key.recovery_words();
        let words: Vec<&str> = words.expose_secret().split_whitespace().collect();
        show_words(&words);
        return Ok(());
    }
    let passphrase = choose_passphrase()?;
    lake_core::vault::change_passphrase(
        &lib.root,
        &key,
        passphrase,
        lake_core::vault::PASSPHRASE_WORK,
    )?;
    println!("The passphrase is changed. The 24 recovery words are the same as before.");
    Ok(())
}

/// `lake unprotect`.
fn unprotect(cli: &Cli) -> Result<()> {
    let root = cli.library.clone().unwrap_or_else(Library::default_root);
    let lib = Library::open_or_create(&root)?;
    let Some(vault) = lib.vault()? else {
        bail!("This library is not a protected one.");
    };
    let key = unlock(&lib, &vault)?;
    eprintln!(
        "This unlocks every file in {}: anything that can read the folder can read them \
         again. Close the Lake app first.",
        lib.root.display()
    );
    if read_line("Type yes to go on: ")? != "yes" {
        bail!("Nothing was changed.");
    }
    let report = switch::turn_off(&lib, &key, &mut switch_progress("unlocked"))?;
    println!(
        "{} files unlocked ({}). This library is a plain one again.",
        report.changed,
        megabytes(report.bytes)
    );
    say_left(&report);
    Ok(())
}

fn load_transcriber(
    lib: &Library,
    model_override: Option<&str>,
) -> Result<Box<dyn lake_core::engines::Transcriber>> {
    let cfg = lib.config()?;
    let mm = ModelManager::new(lib.models_dir())?;
    let id = model_override
        .map(|s| s.to_string())
        .unwrap_or(cfg.models.transcriber.clone());
    let spec = mm
        .spec(&id)
        .ok_or_else(|| anyhow!("unknown model '{id}'; see `lake models list`"))?
        .clone();
    if !mm.installed(&id) {
        bail!(
            "model '{id}' is not downloaded; run `lake models pull {id}` ({} MB)",
            spec.size / 1_000_000
        );
    }
    let vad = if mm.installed(&cfg.models.vad) {
        mm.spec(&cfg.models.vad).and_then(|s| {
            s.files
                .get("model")
                .map(|f| mm.path(&cfg.models.vad).join(f))
        })
    } else {
        tracing::warn!(
            "VAD model '{}' is not downloaded; using fixed windows (`lake models pull {}`)",
            cfg.models.vad,
            cfg.models.vad
        );
        None
    };
    #[cfg(feature = "sherpa")]
    {
        let t = lake_ml::sherpa::SherpaTranscriber::load(
            &spec,
            &mm.path(&id),
            vad.as_deref(),
            cfg.models.threads,
        )?;
        Ok(Box::new(t))
    }
    #[cfg(not(feature = "sherpa"))]
    {
        let _ = (spec, vad);
        bail!("this build has no speech engine (feature `sherpa` is off)")
    }
}

/// For commands that only route: memories they touch are transcribed already.
struct NoTranscriber;
impl lake_core::engines::Transcriber for NoTranscriber {
    fn id(&self) -> &str {
        "none"
    }
    fn model(&self) -> &str {
        "none"
    }
    fn transcribe(
        &self,
        _pcm: &[f32],
        _language: Option<&str>,
        _progress: &mut dyn FnMut(f32),
    ) -> Result<lake_core::Transcript> {
        bail!("no speech model loaded")
    }
}

/// The router, when its model is installed; None (with a hint) otherwise.
fn load_router(lib: &Library) -> Result<Option<E5Router>> {
    let cfg = lib.config()?;
    let mm = ModelManager::new(lib.models_dir())?;
    let id = &cfg.models.router;
    if !mm.installed(id) {
        let mb = mm.spec(id).map(|s| s.size / 1_000_000).unwrap_or(0);
        tracing::warn!("memories are not sorted until the router model is downloaded: `lake models pull {id}` ({mb} MB)");
        return Ok(None);
    }
    Ok(Some(E5Router::open(&mm.path(id), &lib.learned_dir())?))
}

/// The enricher: first-sentence titles, or the title model's when its folder
/// is in the library.
fn load_enricher(lib: &Library) -> TitlingEnricher {
    let model = lib.config().ok().and_then(|cfg| {
        let mm = ModelManager::new(lib.models_dir()).ok()?;
        lake_ml::title::load(&mm, &cfg.models.titler)
    });
    TitlingEnricher::new(model)
}

/// The meaning model for search, if it is installed. Nothing is said when it
/// is not: search works by words without it.
fn load_embedder(lib: &Library) -> Result<Option<E5Router>> {
    let cfg = lib.config()?;
    let mm = ModelManager::new(lib.models_dir())?;
    if !mm.installed(&cfg.models.router) {
        return Ok(None);
    }
    Ok(Some(E5Router::open(
        &mm.path(&cfg.models.router),
        &lib.learned_dir(),
    )?))
}

fn labels_text(labels: &[String]) -> String {
    if labels.is_empty() {
        "-".into()
    } else {
        labels.join(", ")
    }
}

/// The folder of a memory: the index first, then a walk of the library.
fn locate(lib: &Library, index: &Index, id: &str) -> Result<PathBuf> {
    index
        .dir_of(id)?
        .map(PathBuf::from)
        .filter(|d| d.join(lake_core::library::MEMORY_JSON).exists())
        .or_else(|| lib.find_dir(id))
        .ok_or_else(|| anyhow!("memory {id} not found"))
}

/// Set `a.b.c` in a TOML table, parsing the value as a bool, integer, float
/// or string. Array elements are addressed by index (`hooks.timeout_seconds`).
fn set_toml_key(table: &mut toml::Table, key: &str, value: &str) -> Result<()> {
    let parts: Vec<&str> = key.split('.').collect();
    let (last, path) = parts.split_last().ok_or_else(|| anyhow!("empty key"))?;
    let mut cur = toml::Value::Table(std::mem::take(table));
    {
        let mut node = &mut cur;
        for p in path {
            node = match node {
                toml::Value::Table(t) => t
                    .get_mut(*p)
                    .ok_or_else(|| anyhow!("no such key '{p}' in '{key}'"))?,
                toml::Value::Array(a) => {
                    let i: usize = p
                        .parse()
                        .with_context(|| format!("'{p}' is not an index"))?;
                    a.get_mut(i)
                        .ok_or_else(|| anyhow!("index {i} is out of range in '{key}'"))?
                }
                _ => bail!("'{p}' in '{key}' is not a table"),
            };
        }
        let parsed = if value == "true" || value == "false" {
            toml::Value::Boolean(value == "true")
        } else if let Ok(i) = value.parse::<i64>() {
            toml::Value::Integer(i)
        } else if let Ok(f) = value.parse::<f64>() {
            toml::Value::Float(f)
        } else {
            toml::Value::String(value.to_string())
        };
        match node {
            toml::Value::Table(t) => {
                if let Some(existing) = t.get(*last) {
                    if std::mem::discriminant(existing) != std::mem::discriminant(&parsed) {
                        // keep the type the config expects (e.g. a numeric-looking name)
                        let coerced = match existing {
                            toml::Value::String(_) => toml::Value::String(value.to_string()),
                            _ => bail!("'{key}' expects a {}", existing.type_str()),
                        };
                        t.insert(last.to_string(), coerced);
                        *table = match cur {
                            toml::Value::Table(t) => t,
                            _ => unreachable!(),
                        };
                        return Ok(());
                    }
                }
                t.insert(last.to_string(), parsed);
            }
            _ => bail!("'{key}' is not inside a table"),
        }
    }
    *table = match cur {
        toml::Value::Table(t) => t,
        _ => unreachable!(),
    };
    Ok(())
}

fn collect_files(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        if p.is_dir() {
            let mut entries: Vec<_> = std::fs::read_dir(p)
                .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).collect())
                .unwrap_or_default();
            entries.sort();
            for e in entries {
                if e.is_file() && lake_audio::decode::is_importable(&e) {
                    out.push(e);
                }
            }
        } else {
            out.push(p.clone());
        }
    }
    out
}

/// Read a key without showing it: from the prompt when a person is
/// typing, from standard input when it is piped in.
fn read_key(prompt: &str) -> Result<String> {
    use std::io::{IsTerminal, Write};
    let stdin = std::io::stdin();
    let typed = stdin.is_terminal();
    let mut key = String::new();
    if typed {
        eprint!("{prompt}");
        std::io::stderr().flush()?;
        #[cfg(unix)]
        {
            // echo off while the key is typed or pasted, and back on after
            let mut old = std::mem::MaybeUninit::<libc::termios>::uninit();
            let had = unsafe { libc::tcgetattr(0, old.as_mut_ptr()) } == 0;
            if had {
                let old = unsafe { old.assume_init() };
                let mut quiet = old;
                quiet.c_lflag &= !libc::ECHO;
                unsafe { libc::tcsetattr(0, libc::TCSANOW, &quiet) };
                let read = stdin.read_line(&mut key);
                unsafe { libc::tcsetattr(0, libc::TCSANOW, &old) };
                eprintln!();
                read?;
            } else {
                stdin.read_line(&mut key)?;
            }
        }
        #[cfg(not(unix))]
        {
            eprintln!("(what you type shows on this system; clear the window after)");
            stdin.read_line(&mut key)?;
        }
    } else {
        stdin.read_line(&mut key)?;
    }
    let key = key.trim().to_string();
    anyhow::ensure!(!key.is_empty(), "no key was given");
    Ok(key)
}

fn connect(
    lib: &Library,
    index: &Index,
    words: &[String],
    set: &[String],
    json: bool,
) -> Result<()> {
    use lake_core::connections;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words[..] {
        [] => {
            let all = connections::list(lib, Some(index))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&all)?);
                return Ok(());
            }
            if all.is_empty() {
                println!("This build of Lake has no connections.");
            }
            for c in all {
                let d = &c.declaration;
                let state = match (c.on, c.has_key) {
                    (true, Some(true)) => "on",
                    (true, Some(false)) => "on, but its key is gone from the keychain",
                    (true, None) => "on, but the keychain cannot be reached",
                    (false, _) => "not set up",
                };
                println!("{} ({}) · {state}", d.name, d.id);
                println!("    goes to      {}", d.hosts.join(", "));
                println!("    sends        {}", d.sends);
                println!("    never sends  {}", d.never);
                println!("    costs        {}", d.costs);
                for (name, value) in &c.settings {
                    println!("    {name:<12} {value}");
                }
                for u in c.used.iter().filter(|_| c.on) {
                    println!("    today        {} of {} {}", u.today, u.cap, u.label);
                }
                if !c.on {
                    println!("    lake connect {}   sets it up", d.id);
                }
            }
        }
        ["test", id] => println!("{}", connections::test(lib, id, None)?),
        ["choices", id, step] => {
            for c in connections::choices(lib, id, step, None)? {
                println!("{}\t{}", c.value, c.label);
            }
        }
        ["off", id] => {
            connections::off(lib, id)?;
            println!("{id} is off. Its key is still in the keychain; `lake connect forget {id}` removes it.");
        }
        ["forget", id] => {
            connections::forget(lib, id)?;
            println!("{id} is off and its key is deleted from the keychain.");
        }
        ["cap", id, name, n] => {
            let n: u32 = n.parse().map_err(|_| anyhow::anyhow!("{n} is not a number"))?;
            connections::set_cap(lib, id, name, n)?;
            println!("{id}: at most {n} {name} a day.");
        }
        ["call", action] => {
            // JSON in on standard input, JSON out: for plugins and scripts
            let mut text = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
            let input: serde_json::Value =
                serde_json::from_str(&text).context("the input is not JSON")?;
            let plugin = std::env::var("LAKE_PLUGIN").ok().filter(|p| !p.is_empty());
            let connection = connections::action(action)
                .map(|(c, _)| c.declaration().id)
                .ok_or_else(|| anyhow!("Lake has no action {action}"))?;
            if let Some(name) = &plugin {
                let plugins = lake_core::plugins::load(lib);
                let listed = plugins
                    .iter()
                    .any(|p| &p.name == name && p.problem.is_none() && p.uses.contains(&connection));
                anyhow::ensure!(
                    listed,
                    "the plugin {name} does not list {connection} under `uses` in its plugin.toml, so Lake does not let it call {action}"
                );
            }
            let who = connections::For {
                plugin: plugin.as_deref(),
                memory: None,
                rule: None,
            };
            let memory = std::env::var("LAKE_MEMORY_ID").ok();
            let who = connections::For {
                memory: memory.as_deref().filter(|_| plugin.is_some()),
                ..who
            };
            match connections::call(lib, Some(index), who, action, &input) {
                Ok(out) => {
                    let said = serde_json::json!({
                        "ok": out.fail.is_none(),
                        "note": out.fail.unwrap_or(out.note),
                        "result": out.made,
                    });
                    println!("{said}");
                }
                Err(stop) => anyhow::bail!("{}", stop.message),
            }
        }
        ["test" | "choices" | "off" | "forget" | "cap" | "call", ..] => anyhow::bail!(
            "usage: lake connect [<id> | test <id> | choices <id> <step> | off <id> | forget <id> | cap <id> <name> <a day> | call <action>]"
        ),
        [id] => {
            let all = connections::list(lib, Some(index))?;
            let Some(c) = all.iter().find(|c| c.declaration.id == id) else {
                let ids: Vec<&str> = all.iter().map(|c| c.declaration.id.as_str()).collect();
                anyhow::bail!("Lake has no connection {id}; it has: {}", ids.join(", "));
            };
            let d = &c.declaration;
            let mut chosen = std::collections::BTreeMap::new();
            for pair in set {
                let (name, value) = pair
                    .split_once('=')
                    .ok_or_else(|| anyhow::anyhow!("--set takes NAME=VALUE, not {pair}"))?;
                chosen.insert(name.to_string(), value.to_string());
            }
            eprintln!("{}: {}", d.name, d.about);
            eprintln!("    goes to      {}", d.hosts.join(", "));
            eprintln!("    sends        {}", d.sends);
            eprintln!("    never sends  {}", d.never);
            eprintln!("    costs        {}", d.costs);
            eprintln!("    it keeps     {}", d.keeps);
            eprintln!("Nothing is sent until this is finished, and then only when a rule you made runs.");
            let mut key = None;
            for step in &c.setup {
                if let connections::SetupStep::Key { label, page, .. } = step {
                    if c.has_key == Some(true) && !chosen.is_empty() {
                        continue; // only changing a choice: the kept key is used
                    }
                    eprintln!("Make a key at {page}");
                    key = Some(read_key(&format!("{label}: "))?);
                }
            }
            let note = connections::connect(lib, id, key.as_deref(), &chosen)?;
            println!("{} is on. {note}", d.name);
            let now = lib.config()?.connections.get(id).cloned().unwrap_or_default();
            for (name, value) in now.settings {
                println!("    {name:<12} {value}   (change: lake connect {id} --set {name}=...)");
            }
        }
        _ => anyhow::bail!(
            "usage: lake connect [<id> | test <id> | choices <id> <step> | off <id> | forget <id> | cap <id> <name> <a day> | call <action>]"
        ),
    }
    Ok(())
}

/// The stack `lake` runs on. The first thread of a program gets 1 MB on
/// Windows, and in a build without optimisation the table of commands alone
/// needs more than that, so `lake` does its work on a thread of its own.
const STACK: usize = 8 * 1024 * 1024;

fn main() -> Result<()> {
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(run)?
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

fn run() -> Result<()> {
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env().add_directive("lake=info".parse()?),
        )
        .with_target(false)
        .without_time()
        .init();
    let cli = Cli::parse();
    lake_ml::net::carry_connections();
    match &cli.cmd {
        Cmd::Dataset { file, checked } => {
            let (lib, _index) = open(&cli)?;
            let mut out = String::new();
            let (mut n, mut by_hand) = (0usize, 0usize);
            for dir in lib.memory_dirs() {
                let Ok(m) = Library::read_memory(&dir) else {
                    continue;
                };
                let Some(t) = Library::read_transcript(&dir)? else {
                    continue;
                };
                if *checked && m.label_overrides.is_empty() {
                    continue;
                }
                out.push_str(&serde_json::to_string(&dataset_row(&dir, &m, &t))?);
                out.push('\n');
                n += 1;
                by_hand += usize::from(!m.label_overrides.is_empty());
            }
            lake_core::library::write_atomic(file, out.as_bytes())?;
            eprintln!(
                "{n} memories, {by_hand} with labels set by hand, written to {}",
                file.display()
            );
        }
        Cmd::Rules { cmd } => {
            let (lib, index) = open(&cli)?;
            let set = lake_core::rules::load(&lib)?;
            let problems = |problems: &[lake_core::rules::Problem]| {
                for p in problems {
                    let kind = if p.error { "error" } else { "warning" };
                    let rule = p.rule.as_deref().unwrap_or("");
                    eprintln!("{kind}: {} {rule}: {}", p.file, p.message);
                }
            };
            match cmd {
                None => {
                    if cli.json {
                        let rules: Vec<_> = set
                            .rules
                            .iter()
                            .map(|r| {
                                serde_json::json!({
                                    "id": r.id, "title": r.title, "on": r.on, "when": r.when,
                                    "priority": r.priority, "file": r.file,
                                })
                            })
                            .collect();
                        println!("{}", serde_json::to_string_pretty(&rules)?);
                    } else if set.rules.is_empty() {
                        println!("no rules in {}", lib.rules_dir().display());
                    }
                    for r in set.rules.iter().filter(|_| !cli.json) {
                        let on = if r.on { "on " } else { "off" };
                        println!("{on}  {:<28} {:<32} {}", r.id, r.when.join(", "), r.file);
                    }
                    problems(&set.problems);
                }
                Some(RulesCmd::Check) => {
                    let mut all = set.problems.clone();
                    all.extend(set.pattern_problems());
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&all)?);
                    } else {
                        problems(&all);
                    }
                    let errors = all.iter().filter(|p| p.error).count();
                    println!(
                        "{} rules, {errors} errors, {} warnings",
                        set.rules.len(),
                        all.len() - errors
                    );
                    if errors > 0 {
                        std::process::exit(1);
                    }
                }
                Some(RulesCmd::Try { id, rule }) => {
                    let tried = lake_core::rules::try_rule(&lib, &index, id, rule)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&tried)?);
                    } else {
                        if !tried.holds {
                            println!("(the rule's condition does not hold for this memory; tried anyway)");
                        }
                        for (n, step) in tried.steps.iter().enumerate() {
                            let ok = if step.ok { "would have" } else { "FAILS:" };
                            println!("{}. {} · {ok} {}", n + 1, step.action, step.note);
                            if let Some(at) = &step.reused {
                                println!(
                                    "     shown with the result its last real run made ({at})"
                                );
                            }
                            for v in &step.values {
                                let value = match &v.value {
                                    serde_json::Value::Null => v.note.clone().unwrap_or_default(),
                                    serde_json::Value::String(s) => {
                                        s.lines().next().unwrap_or_default().to_string()
                                    }
                                    other => other.to_string(),
                                };
                                println!("     would send {}: {value}", v.name);
                            }
                        }
                    }
                }
                Some(RulesCmd::Test { id, event }) => {
                    let steps = lake_core::rules::test(&lib, &index, id, event)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&steps)?);
                    }
                    for step in steps.iter().filter(|_| !cli.json) {
                        let indent = "  ".repeat(step.event.depth as usize);
                        println!("{indent}{}", step.event.kind);
                        for f in &step.fired {
                            println!("{indent}  {}", f.rule);
                            for a in &f.acted {
                                let ok = if a.ok { "would have" } else { "FAILS:" };
                                println!("{indent}    {} · {ok} {}", a.action, a.note);
                            }
                        }
                        if step.fired.is_empty() {
                            println!("{indent}  no rule acts");
                        }
                    }
                }
                Some(RulesCmd::Explain { id, rule }) => {
                    let explained = lake_core::rules::explain(&lib, &index, id, rule.as_deref())?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&explained)?);
                    } else if explained.is_empty() {
                        println!("no rule acted on this memory, and none holds for it now");
                    }
                    for e in explained.iter().filter(|_| !cli.json) {
                        let off = if e.on { "" } else { " (off)" };
                        println!("{}{off}", e.rule);
                        for (action, run) in &e.ran {
                            let how = match &run.error {
                                None => "ok".to_string(),
                                Some(why) => format!("FAILED · {why}"),
                            };
                            println!("  ran {action} {} · {how}", run.at);
                        }
                        if e.ran.is_empty() {
                            println!("  has not acted on this memory");
                        }
                        print!(
                            "{}",
                            e.why
                                .lines()
                                .map(|l| format!("  {l}\n"))
                                .collect::<String>()
                        );
                    }
                }
                Some(RulesCmd::On { rule }) => lake_core::rules::set_on(&lib, rule, true)?,
                Some(RulesCmd::Off { rule }) => lake_core::rules::set_on(&lib, rule, false)?,
                Some(RulesCmd::Undo { id, rule }) => {
                    lake_core::rules::undo(&lib, &index, id, rule)?;
                    eprintln!("took back what {rule} added to {id}");
                }
                Some(RulesCmd::Save { file }) => {
                    let json = if file == "-" {
                        std::io::read_to_string(std::io::stdin())?
                    } else {
                        std::fs::read_to_string(file)?
                    };
                    let rule: lake_core::rules::Simple = serde_json::from_str(&json)?;
                    println!("{}", lake_core::rules::save(&lib, &rule)?);
                }
                Some(RulesCmd::Remove { rule }) => {
                    lake_core::rules::delete(&lib, rule)?;
                    eprintln!("removed {rule}");
                }
                Some(RulesCmd::Log { id, limit }) => {
                    let log = lake_core::rules::activity(&lib, &index, id.as_deref(), *limit)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&log)?);
                    } else if log.is_empty() {
                        println!("no rule has acted");
                    }
                    for a in log.iter().filter(|_| !cli.json) {
                        let state = if a.undone { " · taken back" } else { "" };
                        let on = a.memory_id.as_deref().unwrap_or("-");
                        println!("{}  {}  {on}  {}{state}", a.at, a.rule, a.memory_title);
                        for d in &a.did {
                            let ok = if d.ok { "" } else { "FAILED: " };
                            println!("    {} · {ok}{}", d.action, d.note);
                        }
                    }
                }
                Some(RulesCmd::Retry { id, rule, step }) => {
                    lake_core::rules::retry(&lib, &index, id, rule, *step)?;
                    eprintln!("ran {rule} again for {id}; `lake rules explain {id} {rule}` shows how it went");
                }
                Some(RulesCmd::Done { id, rule }) => {
                    lake_core::rules::mark_done(&lib, &index, id, rule)?;
                    eprintln!("marked as done; {rule} went on for {id}");
                }
                Some(RulesCmd::Approve {
                    id,
                    rule,
                    set,
                    stop_asking,
                }) => {
                    for pair in set {
                        let (name, value) = pair
                            .split_once('=')
                            .ok_or_else(|| anyhow::anyhow!("--set takes Name=value, not {pair}"))?;
                        let value = serde_json::from_str(value)
                            .unwrap_or_else(|_| serde_json::Value::String(value.to_string()));
                        lake_core::rules::set_value(&lib, id, rule, name, value)?;
                    }
                    lake_core::rules::approve(&lib, &index, id, rule, *stop_asking)?;
                    eprintln!("sent; {rule} went on for {id}");
                }
                Some(RulesCmd::Reject { id, rule }) => {
                    lake_core::rules::reject(&lib, &index, id, rule)?;
                    eprintln!("not sent; {rule} ended for {id}");
                }
                Some(RulesCmd::Ask { rule, step }) => {
                    lake_core::rules::ask_again(&lib, rule, *step)?;
                    eprintln!("step {step} of {rule} asks before it sends again");
                }
                Some(RulesCmd::Run) => {
                    let fired = lake_core::rules::drain(&lib, &index)?;
                    let steps = lake_core::rules::resume(&lib, &index)?;
                    println!("{fired} rules fired");
                    if steps > 0 {
                        println!("{steps} steps of runs that were cut short were done");
                    }
                }
            }
        }
        Cmd::Labels { cmd } => {
            let (lib, index) = open(&cli)?;
            match cmd {
                Some(LabelsCmd::Add { name, color }) => {
                    let label = lake_core::labels::add(&lib, name, *color)?;
                    println!("{}", label.id);
                }
                Some(LabelsCmd::Remove { id }) => lake_core::labels::remove(&lib, id)?,
                None => {
                    let labels = lake_core::labels::all(&lib.config()?.labels);
                    let counts = index.label_counts()?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&labels)?);
                    }
                    for l in labels.iter().filter(|_| !cli.json) {
                        let n = counts.iter().find(|(id, _)| *id == l.id).map_or(0, |c| c.1);
                        let whose = if l.own { "yours" } else { "Lake's" };
                        println!("{:<20} {:<20} {n:>5}  {whose}", l.id, l.name);
                    }
                }
            }
        }
        Cmd::Needs => {
            let (lib, _index) = open(&cli)?;
            let needs = lake_core::needs::open(&lib)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&needs)?);
            } else if needs.is_empty() {
                println!("nothing needs you");
            }
            for n in needs.iter().filter(|_| !cli.json) {
                println!("{}  [ ] {}  ({})", n.memory_id, n.text, n.title);
                // a step waiting for a yes: what it would send, and how to answer
                let Some(ask) = n.ask.as_ref().filter(|a| a.kind == "approve") else {
                    continue;
                };
                let values = lake_core::rules::waiting_values(&lib, &n.memory_id, &ask.rule);
                for f in values.unwrap_or_default() {
                    let by =
                        f.by.as_deref()
                            .map_or(String::new(), |by| format!("  ({by})"));
                    println!("      {}: {}{by}", f.name, f.value);
                    if let Some(source) = &f.source {
                        println!("        from: \"{source}\"");
                    }
                }
                println!(
                    "      lake rules approve {0} {1}   or   lake rules reject {0} {1}",
                    n.memory_id, ask.rule
                );
            }
        }
        Cmd::Connect { words, set } => {
            let (lib, index) = open(&cli)?;
            connect(&lib, &index, words, set, cli.json)?;
        }
        Cmd::Prompts { words } => {
            let (lib, _) = open(&cli)?;
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            match words[..] {
                [] | ["list"] => {
                    let all = lake_core::prompts::list(&lib)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&all)?);
                    } else {
                        all.iter().for_each(|p| println!("{}", p.name));
                    }
                }
                ["show", name] => print!("{}", lake_core::prompts::show(&lib, name)?.text),
                ["save", name] => {
                    let mut text = String::new();
                    std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
                    let saved = lake_core::prompts::save(&lib, name, &text)?;
                    println!("saved {}", saved.name);
                }
                ["remove", name] => lake_core::prompts::remove(&lib, name)?,
                _ => anyhow::bail!(
                    "usage: lake prompts [list | show <name> | save <name> | remove <name>]"
                ),
            }
        }
        Cmd::Plugins => {
            let (lib, index) = open(&cli)?;
            let plugins = lake_core::plugins::load(&lib);
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&plugins)?);
            }
            for p in plugins.iter().filter(|_| !cli.json) {
                let place = match &p.dir {
                    None => "inside Lake".to_string(),
                    Some(dir) => dir.display().to_string(),
                };
                let state = match &p.problem {
                    None => "loaded".to_string(),
                    Some(why) => format!("NOT LOADED · {why}"),
                };
                println!(
                    "{} {} · {} · {state} · {place}",
                    p.name,
                    p.version,
                    p.os.join(", ")
                );
                if !p.uses.is_empty() {
                    println!("  uses the connections: {}", p.uses.join(", "));
                }
                for a in &p.actions {
                    let last = match lake_core::plugins::last_run(&index, &a.id) {
                        None => "never ran".to_string(),
                        Some(e) if e.kind == lake_core::events::ACTION_RAN => {
                            format!("ok {}", e.at)
                        }
                        Some(e) => format!(
                            "FAILED {} · {}",
                            e.at,
                            e.data["note"].as_str().unwrap_or("")
                        ),
                    };
                    println!("  {:<24} {:<28} {last}", a.id, a.title);
                }
            }
        }
        Cmd::Hooks => {
            let (lib, index) = open(&cli)?;
            let hooks = lake_core::hooks::installed(&lib, &index)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&hooks)?);
            } else if hooks.is_empty() {
                println!("no hooks in {}", lib.hooks_dir().display());
            }
            for h in hooks.iter().filter(|_| !cli.json) {
                let last = match &h.last {
                    None => "never ran".to_string(),
                    Some(l) if l.ok => format!("ok {}", l.at),
                    Some(l) => format!("FAILED {} · {}", l.at, l.error.as_deref().unwrap_or("")),
                };
                println!("{:<32} {last}", h.hook);
            }
        }
        Cmd::Events {
            after,
            kind,
            follow,
        } => {
            use std::io::Write;
            let (_lib, index) = open(&cli)?;
            let mut seen = *after;
            let mut out = std::io::stdout().lock();
            loop {
                let page = index.events_after(seen, 500)?;
                for e in &page {
                    seen = e.seq;
                    if kind.as_deref().is_none_or(|k| k == e.kind) {
                        writeln!(out, "{}", serde_json::to_string(e)?)?;
                    }
                }
                out.flush()?;
                if page.is_empty() {
                    if !*follow {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
            }
        }
        Cmd::Where { id: None } => {
            let (lib, _index) = open(&cli)?;
            println!("{}", lib.root.display());
        }
        Cmd::Where { id: Some(id) } => {
            let (lib, index) = open(&cli)?;
            println!("{}", locate(&lib, &index, id)?.display());
        }
        Cmd::Done { id, todo, undo } => {
            let (lib, index) = open(&cli)?;
            let m = lake_core::edit::set_done(&lib, &index, id, todo, !*undo)?;
            for a in &m.actions {
                println!("[{}] {a}", if m.is_done(a) { 'x' } else { ' ' });
            }
        }
        Cmd::Delete { id } => {
            let (lib, index) = open(&cli)?;
            lake_core::edit::delete(&lib, &index, id)?;
            eprintln!(
                "{id} moved to {}; it goes for good in {} days (`lake trash`)",
                lib.root.join("trash").display(),
                lake_core::trash::KEEP_DAYS
            );
        }
        Cmd::Trash { cmd } => {
            let (lib, _index) = open(&cli)?;
            match cmd {
                None | Some(TrashCmd::List) => {
                    // what is past its days goes first, as it does when the app starts
                    lake_core::trash::sweep(&lib)?;
                    let all = lake_core::trash::list(&lib)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&all)?);
                    } else {
                        for t in &all {
                            println!(
                                "{}  deleted {}  goes {}  {}",
                                t.id, t.deleted_at, t.goes_at, t.title
                            );
                        }
                    }
                }
                Some(TrashCmd::Empty) => {
                    let n = lake_core::trash::empty(&lib)?;
                    eprintln!("{n} removed for good");
                }
            }
        }
        Cmd::Searches { cmd } => {
            let (lib, _index) = open(&cli)?;
            match cmd {
                None | Some(SearchesCmd::List) => {
                    let all = lake_core::searches::list(&lib)?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&all)?);
                    } else {
                        for e in &all {
                            let opened = if e.opened.is_empty() {
                                "nothing opened".to_string()
                            } else {
                                e.opened
                                    .iter()
                                    .map(|o| {
                                        format!(
                                            "opened {} at {} (result {})",
                                            o.id,
                                            lake_core::transcript::duration_text(o.start_ms as u64),
                                            o.rank + 1
                                        )
                                    })
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            };
                            println!("{}  {}  {}", e.at, e.query, opened);
                        }
                        if !lib.config()?.search.remember {
                            eprintln!(
                                "Lake is not keeping new searches (search.remember is false)."
                            );
                        }
                    }
                }
                Some(SearchesCmd::Clear) => {
                    let n = lake_core::searches::clear(&lib)?;
                    eprintln!("{n} searches forgotten");
                }
            }
        }
        Cmd::Config { cmd } => {
            let (lib, _index) = open(&cli)?;
            match cmd {
                None | Some(ConfigCmd::Get) => {
                    let cfg = lib.config()?;
                    if cli.json {
                        println!("{}", serde_json::to_string_pretty(&cfg)?);
                    } else {
                        print!("{}", toml::to_string_pretty(&cfg)?);
                    }
                }
                Some(ConfigCmd::Set { key, value }) => {
                    let cfg = lib.config()?;
                    let mut table: toml::Table = toml::Table::try_from(&cfg)?;
                    set_toml_key(&mut table, key, value)?;
                    let cfg: lake_core::config::Config = table.try_into()?;
                    cfg.save(&lib.config_path())?;
                    println!("{key} = {value}");
                }
            }
        }
        Cmd::Import { paths, model } => {
            let (lib, index) = open(&cli)?;
            let transcriber = load_transcriber(&lib, model.as_deref())?;
            let router = load_router(&lib)?;
            let enricher = load_enricher(&lib);
            let diarizer = load_diarizer(&lib);
            let files = collect_files(paths);
            if files.is_empty() {
                bail!("nothing to import");
            }
            // so a file imported by an older Lake is recognised, not added twice
            lake_core::pipeline::backfill_source_hashes(&index)?;
            let mut failures = 0;
            for f in &files {
                let started = std::time::Instant::now();
                let mut engines = Engines {
                    transcriber: transcriber.as_ref(),
                    router: router.as_ref().map(|r| r as &dyn Router),
                    enricher: &enricher,
                    diarizer: diarizer.as_deref(),
                    embedder: router.as_ref().map(|r| r as &dyn Embedder),
                };
                let mut last = String::new();
                let mut on = |p: lake_core::pipeline::Progress| {
                    let line = format!("{} {}", p.stage, p.message);
                    if line != last {
                        eprintln!("  {line}");
                        last = line;
                    }
                };
                eprintln!("{}", f.display());
                match lake_core::pipeline::import_file(&lib, &index, &mut engines, f, &mut on) {
                    Ok(m) => {
                        let secs = started.elapsed().as_secs_f32();
                        let rt = if secs > 0.0 {
                            m.duration_ms as f32 / 1000.0 / secs
                        } else {
                            0.0
                        };
                        eprintln!(
                            "  {} · {} · {} · {:.0}x real time",
                            m.id,
                            m.title,
                            labels_text(&m.labels),
                            rt
                        );
                        if cli.json {
                            println!("{}", serde_json::to_string(&m)?);
                        }
                    }
                    Err(e) => {
                        failures += 1;
                        eprintln!("  failed: {e:#}");
                    }
                }
            }
            if failures > 0 {
                bail!("{failures} of {} imports failed", files.len());
            }
        }
        Cmd::Record {
            seconds,
            device,
            list_devices,
            no_import,
        } => {
            if *list_devices {
                for d in lake_audio::capture::input_devices() {
                    println!("{d}");
                }
                return Ok(());
            }
            let (lib, index) = open(&cli)?;
            let now = jiff::Zoned::now();
            let path = lib.root.join("inbox").join(format!(
                "Recording {}.wav",
                now.strftime("%Y-%m-%d %H.%M.%S")
            ));
            // in a protected library the take is locked as it is written
            let input = lake_audio::capture::PreparedInput::open(device.as_deref())?;
            let recorder = lake_core::library::start_take(input, &path)?;
            match seconds {
                Some(n) => {
                    eprintln!("recording from {} for {n} s", recorder.device());
                    std::thread::sleep(std::time::Duration::from_secs(*n));
                }
                None => {
                    eprintln!("recording from {}; press Enter to stop", recorder.device());
                    let mut line = String::new();
                    let _ = std::io::stdin().read_line(&mut line);
                }
            }
            let rec = recorder.stop()?;
            lake_core::library::finish_take(&rec.path)?;
            eprintln!(
                "{} · {} at {} Hz",
                rec.path.display(),
                duration_text(rec.duration_ms),
                rec.sample_rate
            );
            if *no_import {
                println!("{}", rec.path.display());
                return Ok(());
            }
            let transcriber = load_transcriber(&lib, None)?;
            let router = load_router(&lib)?;
            let enricher = load_enricher(&lib);
            let diarizer = load_diarizer(&lib);
            let mut engines = Engines {
                transcriber: transcriber.as_ref(),
                router: router.as_ref().map(|r| r as &dyn Router),
                enricher: &enricher,
                diarizer: diarizer.as_deref(),
                embedder: router.as_ref().map(|r| r as &dyn Embedder),
            };
            let mut on =
                |p: lake_core::pipeline::Progress| eprintln!("  {} {}", p.stage, p.message);
            let m =
                lake_core::pipeline::import_file(&lib, &index, &mut engines, &rec.path, &mut on)?;
            let _ = std::fs::remove_file(&rec.path);
            if cli.json {
                println!("{}", serde_json::to_string(&m)?);
            } else {
                println!("{} · {} · {}", m.id, m.title, labels_text(&m.labels));
            }
        }
        Cmd::Resume { id } => {
            let (lib, index) = open(&cli)?;
            let dir = locate(&lib, &index, id)?;
            let transcriber = load_transcriber(&lib, None)?;
            let router = load_router(&lib)?;
            let enricher = load_enricher(&lib);
            let diarizer = load_diarizer(&lib);
            let mut engines = Engines {
                transcriber: transcriber.as_ref(),
                router: router.as_ref().map(|r| r as &dyn Router),
                enricher: &enricher,
                diarizer: diarizer.as_deref(),
                embedder: router.as_ref().map(|r| r as &dyn Embedder),
            };
            let mut on =
                |p: lake_core::pipeline::Progress| eprintln!("  {} {}", p.stage, p.message);
            let m = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)?;
            println!("{} · {} · {}", m.id, m.title, m.status());
        }
        Cmd::Retranscribe { ids, all } => {
            let (lib, index) = open(&cli)?;
            let ids: Vec<String> = if *all {
                index
                    .list(usize::MAX >> 1)?
                    .into_iter()
                    .map(|r| r.id)
                    .collect()
            } else {
                ids.clone()
            };
            if ids.is_empty() {
                bail!("name one or more memory ids, or pass --all");
            }
            let transcriber = load_transcriber(&lib, None)?;
            let router = load_router(&lib)?;
            let enricher = load_enricher(&lib);
            let diarizer = load_diarizer(&lib);
            let mut engines = Engines {
                transcriber: transcriber.as_ref(),
                router: router.as_ref().map(|r| r as &dyn Router),
                enricher: &enricher,
                diarizer: diarizer.as_deref(),
                embedder: router.as_ref().map(|r| r as &dyn Embedder),
            };
            for id in &ids {
                let dir = locate(&lib, &index, id)?;
                let mut m = Library::read_memory(&dir)?;
                for stage in ["transcribe", "route", "enrich", "write"] {
                    m.stages.remove(stage);
                }
                Library::write_memory(&dir, &m)?;
                let mut on =
                    |p: lake_core::pipeline::Progress| eprintln!("  {} {}", p.stage, p.message);
                let m = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)?;
                println!("{} · {} · {}", m.id, m.title, m.status());
            }
        }
        Cmd::Speakers {
            target,
            droplet,
            rttm,
            every,
            threshold,
            same_voice,
            threads,
        } => {
            let (lib, index) = open(&cli)?;
            let mut targets = Vec::new();
            if *droplet {
                for r in index.list(usize::MAX >> 1)?.into_iter().rev() {
                    let m = Library::read_memory(&locate(&lib, &index, &r.id)?)?;
                    if m.source.is_droplet() {
                        let name = m.source.original_name.unwrap_or(r.id.clone());
                        targets.push((r.id, Some(name)));
                    }
                }
                if targets.is_empty() {
                    bail!("no Droplet clips in this library");
                }
            } else if let Some(t) = target {
                targets.push((t.clone(), None));
            }
            for (t, name) in &targets {
                if let Some(n) = name {
                    if !cli.json {
                        println!("\n{n} ({t})");
                    }
                }
                speakers_cmd(
                    &lib,
                    &index,
                    t,
                    *rttm,
                    *every,
                    *threshold,
                    *same_voice,
                    *threads,
                    cli.json,
                )?;
            }
        }
        Cmd::Name { id, speaker, name } => {
            let (lib, index) = open(&cli)?;
            let dir = locate(&lib, &index, id)?;
            let changed = lake_core::edit::name_speaker(&lib, &index, &dir, speaker, name)?;
            println!("{speaker} is {name}");
            if changed > 0 {
                println!("also recognised in {changed} other memories");
            }
        }
        Cmd::Voices { forget, rename } => {
            let (lib, index) = open(&cli)?;
            if let Some(r) = rename {
                let n = lake_core::edit::rename_voice(&lib, &index, &r[0], &r[1])?;
                println!("{} is now {} ({n} memories)", r[0], r[1]);
            } else if let Some(v) = forget {
                lake_core::edit::forget_voice(&lib, &index, v)?;
                println!("forgot {v}");
            } else {
                let book = lake_core::speakers::VoiceBook::load(&lib.root)?;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&book.voices)?);
                }
                for v in &book.voices {
                    println!("{:<26} {:<20} {} recordings", v.id, v.name, v.samples);
                }
            }
        }
        Cmd::Prep {
            inputs,
            out,
            two_mic,
            compare,
            droplet,
        } => {
            if let Some(o) = out {
                std::fs::create_dir_all(o)?;
            }
            if !*compare {
                if inputs.is_empty() {
                    bail!("name one or more audio files");
                }
                // the library's [audio] settings if there is a library; never create one
                let root = cli.library.clone().unwrap_or_else(Library::default_root);
                let cfg = if root.join("lake.toml").exists() {
                    Library::open_or_create(&root)?.config()?
                } else {
                    lake_core::Config::default()
                };
                for f in inputs {
                    let path = PathBuf::from(f);
                    let a = lake_audio::decode_file(&path)?;
                    let mut m = lake_core::Memory::new(
                        String::new(),
                        lake_core::memory::Source {
                            kind: "file".into(),
                            original_name: path.file_name().map(|n| n.to_string_lossy().into()),
                            original_path: Some(path.to_string_lossy().into()),
                            ..Default::default()
                        },
                    );
                    if let Some(t) = two_mic {
                        m.source.kind = if *t { "droplet".into() } else { "file".into() };
                        if !*t {
                            m.source.original_path = None;
                            m.source.original_name = None;
                        }
                    }
                    let p = lake_core::pipeline::asr_input(&a, &m, &cfg);
                    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                    let dest = match out {
                        Some(o) => o.join(format!("{stem}.clean.wav")),
                        None => path.with_file_name(format!("{stem}.clean.wav")),
                    };
                    lake_audio::prep::write_wav(&dest, &p.pcm_16k)?;
                    if cli.json {
                        println!("{}", serde_json::to_string(&p.report)?);
                    } else {
                        println!("{} -> {}", path.display(), dest.display());
                        println!("  {}", prep_summary(&p.report));
                    }
                }
                return Ok(());
            }
            let (lib, index) = open(&cli)?;
            let cfg = lib.config()?;
            let mut dirs = Vec::new();
            if *droplet {
                for r in index.list(usize::MAX >> 1)? {
                    let dir = locate(&lib, &index, &r.id)?;
                    if Library::read_memory(&dir)?.source.is_droplet() {
                        dirs.push(dir);
                    }
                }
            } else {
                for id in inputs {
                    dirs.push(locate(&lib, &index, id)?);
                }
            }
            if dirs.is_empty() {
                bail!("no memories to compare: name ids, or pass --droplet");
            }
            let transcriber = load_transcriber(&lib, None)?;
            let lang = if cfg.models.language == "auto" {
                None
            } else {
                Some(cfg.models.language.as_str())
            };
            let mut off_cfg = cfg.clone();
            off_cfg.audio.clean = false;
            let (mut tot_before, mut tot_after) = (0usize, 0usize);
            println!(
                "{:<34} {:>7} {:>7} {:>7}  what cleaning did",
                "memory", "length", "before", "after"
            );
            for dir in &dirs {
                let m = Library::read_memory(dir)?;
                let Some(src) = Library::source_file(dir, &m) else {
                    continue;
                };
                let a = lake_core::library::decode(&src)?;
                let before = lake_core::pipeline::asr_input(&a, &m, &off_cfg);
                let after = lake_core::pipeline::asr_input(&a, &m, &cfg);
                let mut quiet = |_f: f32| {};
                let tb = transcriber.transcribe(&before.pcm_16k, lang, &mut quiet)?;
                let ta = transcriber.transcribe(&after.pcm_16k, lang, &mut quiet)?;
                let (wb, wa) = (tb.word_count(), ta.word_count());
                tot_before += wb;
                tot_after += wa;
                let name = m
                    .source
                    .original_name
                    .clone()
                    .unwrap_or_else(|| m.id.clone());
                println!(
                    "{:<34} {:>7} {:>7} {:>7}  {}",
                    name.chars().take(34).collect::<String>(),
                    duration_text(m.duration_ms),
                    wb,
                    wa,
                    prep_summary(&after.report)
                );
                if let Some(o) = out {
                    let stem: String = name
                        .trim_end_matches(".flac")
                        .chars()
                        .map(|c| {
                            if c.is_alphanumeric() || c == '-' {
                                c
                            } else {
                                '_'
                            }
                        })
                        .collect();
                    lake_audio::prep::write_wav(
                        &o.join(format!("{stem}.before.wav")),
                        &before.pcm_16k,
                    )?;
                    lake_audio::prep::write_wav(
                        &o.join(format!("{stem}.after.wav")),
                        &after.pcm_16k,
                    )?;
                    std::fs::write(o.join(format!("{stem}.before.txt")), tb.text() + "\n")?;
                    std::fs::write(o.join(format!("{stem}.after.txt")), ta.text() + "\n")?;
                }
            }
            println!(
                "{:<34} {:>7} {:>7} {:>7}",
                "total", "", tot_before, tot_after
            );
        }
        Cmd::List { limit, tag } => {
            let (_lib, index) = open(&cli)?;
            let rows = match tag {
                Some(tag) => index.with_tag(tag.trim_start_matches('#'), *limit)?,
                None => index.list(*limit)?,
            };
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                for r in rows {
                    println!(
                        "{}  {}  {:>7}  {:<22} {}",
                        r.id,
                        r.when.get(..16).unwrap_or(&r.when),
                        duration_text(r.duration_ms),
                        labels_text(&r.labels),
                        r.title
                    );
                }
            }
        }
        Cmd::Show { id } => {
            let (lib, index) = open(&cli)?;
            let dir = locate(&lib, &index, id)?;
            if cli.json {
                let m = Library::read_memory(&dir)?;
                println!("{}", serde_json::to_string_pretty(&m)?);
            } else {
                print!(
                    "{}",
                    lake_core::library::read_to_string(&dir.join(lake_core::library::MEMORY_MD))
                        .unwrap_or_else(|_| "(no note yet)\n".into())
                );
            }
        }
        Cmd::Search {
            query,
            limit,
            words_only,
            since,
            until,
        } => {
            let (lib, index) = open(&cli)?;
            // a library an older Lake indexed has no passages yet
            lake_core::pipeline::backfill_passages(&index)?;
            // by meaning too, where the model is installed and has been at work
            let router = if *words_only {
                None
            } else {
                load_embedder(&lib)?
            };
            let embedder = router.as_ref().map(|r| r as &dyn Embedder);
            let period = lake_core::search::Period {
                since: since.as_deref().map(|s| moment_of(s, false)).transpose()?,
                until: until.as_deref().map(|s| moment_of(s, true)).transpose()?,
            };
            let hits = index.search_in(query, *limit, embedder, &period)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&hits)?);
            } else {
                let line = |m: &lake_core::search::Moment| {
                    let at = if m.in_title {
                        "title".to_string()
                    } else {
                        lake_core::transcript::duration_text(m.start_ms as u64)
                    };
                    let who = m
                        .speaker
                        .as_deref()
                        .map(|s| format!("{s}: "))
                        .unwrap_or_default();
                    format!("    {at:>7}  {who}{}", m.snippet.replace('\n', " "))
                };
                for h in hits {
                    let title = index.get(&h.id)?.map(|m| m.title).unwrap_or_default();
                    println!("{}  {}", h.id, title);
                    println!("{}", line(&h.moment));
                    for m in &h.more {
                        println!("{}", line(m));
                    }
                }
            }
        }
        Cmd::Label { id, label, state } => {
            let (lib, index) = open(&cli)?;
            let router = load_router(&lib)?;
            let on = match state.as_str() {
                "on" => Some(true),
                "off" => Some(false),
                _ => None,
            };
            let m = lake_core::edit::set_label(
                &lib,
                &index,
                router.as_ref().map(|r| r as &dyn Router),
                id,
                label,
                on,
            )?;
            println!("{} · {} · {}", m.id, m.title, labels_text(&m.labels));
        }
        Cmd::Route { ids, all, text } => {
            let (lib, index) = open(&cli)?;
            let Some(router) = load_router(&lib)? else {
                bail!(
                    "the router model is not downloaded; run `lake models pull {}`",
                    lib.config()?.models.router
                );
            };
            if let Some(text) = text {
                let started = std::time::Instant::now();
                let scores = router.route_text(text)?;
                let ms = started.elapsed().as_secs_f32() * 1000.0;
                if cli.json {
                    println!("{}", serde_json::to_string_pretty(&scores)?);
                } else {
                    for s in &scores {
                        println!(
                            "{} {:<13} {:.2}{}",
                            if s.on { "●" } else { "·" },
                            s.label,
                            s.score,
                            s.evidence
                                .as_ref()
                                .map(|e| format!("  “{}”", e.text))
                                .unwrap_or_default()
                        );
                    }
                    eprintln!("{ms:.0} ms");
                }
                return Ok(());
            }
            let dirs: Vec<PathBuf> = if *all {
                lib.memory_dirs()
            } else {
                if ids.is_empty() {
                    bail!("name memory ids, or --all, or --text");
                }
                ids.iter()
                    .map(|id| locate(&lib, &index, id))
                    .collect::<Result<_>>()?
            };
            let enricher = load_enricher(&lib);
            // routing needs no speech model: a stand-in that is never called,
            // since every memory routed here is already transcribed
            let none = NoTranscriber;
            let mut n = 0;
            for dir in dirs {
                let mut m = Library::read_memory(&dir)?;
                if !m.stage_done("transcribe") {
                    eprintln!("{}: not transcribed yet, skipped", m.id);
                    continue;
                }
                m.mark("route", "pending", None);
                Library::write_memory(&dir, &m)?;
                let mut engines = Engines {
                    transcriber: &none,
                    router: Some(&router as &dyn Router),
                    enricher: &enricher,
                    diarizer: None,
                    embedder: Some(&router as &dyn Embedder),
                };
                let mut on = |_p: lake_core::pipeline::Progress| {};
                let m = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)?;
                println!("{}  {:<26} {}", m.id, labels_text(&m.labels), m.title);
                n += 1;
            }
            eprintln!("{n} memories sorted");
        }
        Cmd::Title { id, title } => {
            let (lib, index) = open(&cli)?;
            let m = lake_core::edit::set_title(&lib, &index, id, title)?;
            println!("{} · {}", m.id, m.title);
        }
        Cmd::Export { to, template } => {
            let (lib, index) = open(&cli)?;
            let mut cfg = lib.config()?;
            if let Some(dir) = to {
                cfg.export.enabled = true;
                cfg.export.path = dir.to_string_lossy().into_owned();
                cfg.export.template = template.clone();
            }
            if !cfg.export.enabled || cfg.export.path.is_empty() {
                bail!(
                    "export is not configured: pass --to DIR or set [export] in {}",
                    lib.config_path().display()
                );
            }
            let mut n = 0;
            for dir in lib.memory_dirs() {
                let mut m = Library::read_memory(&dir)?;
                let t = Library::read_transcript(&dir)?;
                let exported = lake_core::pipeline::export_unless_held(
                    &lib,
                    &index,
                    &cfg,
                    &dir,
                    &mut m,
                    t.as_ref(),
                );
                match exported {
                    Ok(rec) => {
                        match &rec {
                            Some(rec) => println!("{}", rec.path),
                            None => eprintln!("{}: held back by a hook", m.id),
                        }
                        m.mark("export", if rec.is_some() { "done" } else { "held" }, None);
                        Library::write_memory(&dir, &m)?;
                        index.upsert(&dir, &m, t.as_ref())?;
                        n += rec.is_some() as usize;
                    }
                    Err(e) => eprintln!("{}: {e:#}", m.id),
                }
            }
            eprintln!("{n} notes written");
        }
        Cmd::Protect { check } => protect(&cli, *check)?,
        Cmd::Unprotect => unprotect(&cli)?,
        Cmd::Passphrase { words } => passphrase(&cli, *words)?,
        Cmd::Reindex => {
            let (lib, index) = open(&cli)?;
            let n = index.rebuild(&lib)?;
            println!("{n} memories indexed");
            // the vectors search by meaning compares, where the model is installed
            if let Some(router) = load_embedder(&lib)? {
                let made = index.embed_passages(&router, None, &mut |done, of| {
                    eprint!("\r  meaning: {done} of {of} passages");
                })?;
                if made > 0 {
                    eprintln!();
                }
            }
        }
        Cmd::Doctor => {
            let (lib, index) = open(&cli)?;
            let cfg = lib.config()?;
            let mm = ModelManager::new(lib.models_dir())?;
            println!("library   {}", lib.root.display());
            println!("memories  {}", index.count()?);
            println!(
                "cpu       {} threads",
                std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(0)
            );
            for s in mm.status() {
                let mark = if s.installed { "ok " } else { "-- " };
                let default = if s.spec.id == cfg.models.transcriber
                    || s.spec.id == cfg.models.vad
                    || s.spec.id == cfg.models.router
                {
                    " (configured)"
                } else {
                    ""
                };
                println!(
                    "model {mark}{:<28} {:>5} MB  {}{default}",
                    s.spec.id,
                    s.spec.size / 1_000_000,
                    s.spec.license
                );
            }
            let hooks: usize = lake_core::library::HOOK_EVENTS
                .iter()
                .map(|e| lake_core::hooks::scripts(&lib, e).len())
                .sum();
            println!("hooks     {hooks} scripts");
            println!(
                "export    {}",
                if cfg.export.enabled {
                    cfg.export.path.clone()
                } else {
                    "off".into()
                }
            );
        }
        Cmd::Models { cmd } => {
            let (lib, _index) = open(&cli)?;
            let mm = ModelManager::new(lib.models_dir())?;
            match cmd {
                ModelsCmd::List => {
                    for s in mm.status() {
                        println!(
                            "{} {:<28} {:>5} MB  {:<10} {}",
                            if s.installed { "ok" } else { "--" },
                            s.spec.id,
                            s.spec.size / 1_000_000,
                            s.spec.license,
                            s.spec.name
                        );
                    }
                }
                ModelsCmd::Pull { id } => {
                    use lake_ml::models::PullStep;
                    let mut last = 0u64;
                    let mut step = PullStep::Download;
                    let mut on = |now: PullStep, done: u64, total: u64| {
                        // after the last byte comes a check and, for an
                        // archive, an unpack that takes a while: say so
                        if now != step {
                            step = now;
                            match now {
                                PullStep::Download => {}
                                PullStep::Check => eprintln!("  checking the download"),
                                PullStep::Unpack => eprintln!("  unpacking"),
                            }
                        }
                        if now != PullStep::Download {
                            return;
                        }
                        if done < last || done - last > 20_000_000 || done == total {
                            eprintln!("  {} / {} MB", done / 1_000_000, total / 1_000_000);
                            last = done;
                        }
                    };
                    let ids: Vec<String> = if id == "speakers" {
                        lake_ml_speaker_models()
                    } else {
                        vec![id.clone()]
                    };
                    for id in ids {
                        let p = mm.pull(&id, &mut on).context("download failed")?;
                        println!("{}", p.display());
                    }
                }
                ModelsCmd::Remove { id } => {
                    mm.remove(id)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(feature = "sherpa")]
fn lake_ml_speaker_models() -> Vec<String> {
    lake_ml::diarize::MODELS
        .iter()
        .map(|s| s.to_string())
        .collect()
}

#[cfg(not(feature = "sherpa"))]
fn lake_ml_speaker_models() -> Vec<String> {
    Vec::new()
}

/// The speaker models, if downloaded (a note on stderr otherwise).
fn load_diarizer(lib: &Library) -> Option<Box<dyn lake_core::speakers::Diarizer>> {
    #[cfg(feature = "sherpa")]
    {
        let cfg = lib.config().ok()?;
        if !cfg.models.speakers {
            return None;
        }
        let mm = ModelManager::new(lib.models_dir()).ok()?;
        match lake_ml::diarize::load(&mm, cfg.models.threads) {
            Ok(d) => Some(Box::new(d)),
            Err(e) => {
                eprintln!("no speaker labels: {e:#} (`lake models pull speakers`, 33 MB)");
                None
            }
        }
    }
    #[cfg(not(feature = "sherpa"))]
    {
        let _ = lib;
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn speakers_cmd(
    lib: &Library,
    index: &Index,
    target: &str,
    rttm: bool,
    every: Option<usize>,
    threshold: Option<f32>,
    same_voice: Option<f32>,
    threads: usize,
    json: bool,
) -> Result<()> {
    #[cfg(feature = "sherpa")]
    {
        let mm = ModelManager::new(lib.models_dir())?;
        let mut d = lake_ml::diarize::load(&mm, threads)?;
        if let Some(e) = every {
            d.options.print_every = e;
        }
        if let Some(t) = threshold {
            d.options.threshold = t;
        }
        if let Some(s) = same_voice {
            d.options.merge = s;
        }
        let path = Path::new(target);
        if path.exists() {
            // any audio file: diarize and print, nothing is stored
            let a = lake_audio::decode_file(path)?;
            let m = lake_core::Memory::new(
                String::new(),
                lake_core::memory::Source {
                    kind: "file".into(),
                    original_name: path.file_name().map(|n| n.to_string_lossy().into()),
                    original_path: Some(path.to_string_lossy().into()),
                    ..Default::default()
                },
            );
            // the same cleaned track the recogniser would hear
            let pcm = lake_core::pipeline::asr_input(&a, &m, &lib.config()?).pcm_16k;
            let started = std::time::Instant::now();
            let (dz, times) = d.run(&pcm, &mut |_| {})?;
            let secs = started.elapsed().as_secs_f32();
            let cues = if a.channels.len() == 2 && m.source.is_droplet() {
                let top = lake_audio::resample::resample(&a.channels[0], a.sample_rate, 16_000);
                let bottom = lake_audio::resample::resample(&a.channels[1], a.sample_rate, 16_000);
                Some(lake_core::speakers::wearer_cues(&top, &bottom, &dz))
            } else {
                None
            };
            let book = lake_core::speakers::VoiceBook::load(&lib.root)?;
            let sp = lake_core::speakers::label(
                &dz,
                cues.as_deref(),
                &book,
                lake_core::speakers::Diarizer::id(&d),
                lake_core::speakers::Diarizer::model(&d),
            );
            let audio_s = pcm.len() as f32 / 16_000.0;
            if rttm {
                let uri = path
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .unwrap_or("audio")
                    .replace(' ', "_");
                for t in &sp.turns {
                    println!(
                        "SPEAKER {uri} 1 {:.3} {:.3} <NA> <NA> {} <NA> <NA>",
                        t.start_ms as f32 / 1000.0,
                        (t.end_ms - t.start_ms) as f32 / 1000.0,
                        sp.speakers[t.voice].id
                    );
                }
            } else if json {
                println!("{}", serde_json::to_string(&sp)?);
            } else {
                for t in &sp.turns {
                    println!(
                        "{:>9}  {:>9}  {}",
                        duration_ms_text(t.start_ms),
                        duration_ms_text(t.end_ms),
                        sp.speakers[t.voice].label
                    );
                }
                println!();
                print_speakers(&sp);
            }
            eprintln!(
                "{:.1} s of audio in {:.2} s ({:.0}x real time): segmentation {:.2} s, voice prints {:.2} s, clustering {:.2} s",
                audio_s,
                secs,
                audio_s / secs.max(1e-6),
                times[0],
                times[1],
                times[2]
            );
            return Ok(());
        }
        // a memory: run its speakers stage again
        let dir = locate(lib, index, target)?;
        let transcriber = load_transcriber(lib, None)?;
        let enricher = load_enricher(lib);
        let mut engines = Engines {
            transcriber: transcriber.as_ref(),
            // only the speakers stage runs again; the labels stay
            router: None,
            enricher: &enricher,
            diarizer: Some(&d),
            embedder: None,
        };
        let mut m = Library::read_memory(&dir)?;
        m.stages.remove("speakers");
        Library::write_memory(&dir, &m)?;
        let mut on = |_: lake_core::pipeline::Progress| {};
        lake_core::pipeline::process(lib, index, &mut engines, &dir, &mut on)?;
        let sp = lake_core::speakers::Speakers::read(&dir)?
            .ok_or_else(|| anyhow!("no speakers were written"))?;
        if json {
            println!("{}", serde_json::to_string(&sp)?);
        } else {
            print_speakers(&sp);
        }
        Ok(())
    }
    #[cfg(not(feature = "sherpa"))]
    {
        let _ = (
            lib, index, target, rttm, every, threshold, same_voice, threads, json,
        );
        bail!("this build has no speaker engine (feature `sherpa` is off)")
    }
}

fn duration_ms_text(ms: u32) -> String {
    format!("{}.{:01}", duration_text(ms as u64), (ms % 1000) / 100)
}

fn print_speakers(sp: &lake_core::speakers::Speakers) {
    for s in &sp.speakers {
        let why = match s.source.as_str() {
            "wearer-mics" => "the wearer, by the two microphones".to_string(),
            "voice" => format!(
                "recognised voice ({:.0} % alike)",
                s.confidence.unwrap_or(0.0) * 100.0
            ),
            "user" => "named by you".into(),
            _ => "new voice".into(),
        };
        print!(
            "{:<3} {:<14} {:>7} talking  {}",
            s.id,
            s.label,
            duration_text(s.talk_ms),
            why
        );
        if let Some(w) = s.wearer {
            print!(
                "   [mics: wearer {:.2}, top mic leads {:+.0} us, {:+.1} dB top/bottom, {:+.1} dB vs loudest, {} frames]",
                w.score, w.lead_us, w.top_over_bottom_db, w.level_db, w.frames
            );
        }
        println!();
    }
}

/// One line on what audio preparation did.
fn prep_summary(r: &lake_audio::PrepReport) -> String {
    let mut parts = Vec::new();
    if r.hum.is_empty() {
        parts.push("no hum".to_string());
    } else {
        let hz: Vec<String> = r.hum.iter().map(|l| format!("{:.0}", l.hz)).collect();
        parts.push(format!("hum removed at {} Hz", hz.join(", ")));
    }
    if r.two_mic {
        parts.push(format!(
            "two mics merged (delay {:.1} samples, mic 2 gain {:+.1} dB, one-mic cells {:.1} %)",
            r.mic_delay_samples.unwrap_or(0.0),
            r.mic_gain_db.unwrap_or(0.0),
            100.0 * r.one_mic_share.unwrap_or(0.0)
        ));
    }
    if r.denoised {
        parts.push("noise reduced".into());
    }
    parts.push(format!("{} ms", r.millis));
    parts.join(", ")
}
