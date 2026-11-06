//! `lake`: everything the desktop app does, from a terminal.
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand};
use lake_core::engines::Engines;
use lake_core::transcript::duration_text;
use lake_core::{Index, Library};
use lake_ml::{BowClassifier, HeuristicEnricher, ModelManager};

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
    /// Re-run the stages a memory still needs (after a crash or a failure)
    Resume { id: String },
    /// List memories, newest first
    List {
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Show one memory (the note, or --json for the record)
    Show { id: String },
    /// Full-text search
    Search { query: String },
    /// Set the category of a memory (Lake learns from it)
    Category { id: String, category: String },
    /// Set the title of a memory
    Title { id: String, title: String },
    /// Export every memory to the configured notes folder (or --to DIR)
    Export {
        #[arg(long)]
        to: Option<PathBuf>,
        #[arg(long, default_value = "obsidian")]
        template: String,
    },
    /// Rebuild the index from the files in the library
    Reindex,
    /// Check the library, the models and the machine
    Doctor,
    /// Models: list, pull <id>, remove <id>
    Models {
        #[command(subcommand)]
        cmd: ModelsCmd,
    },
    /// Print the library folder
    Where,
}

#[derive(Subcommand)]
enum ModelsCmd {
    List,
    Pull { id: String },
    Remove { id: String },
}

fn open(cli: &Cli) -> Result<(Library, Index)> {
    let root = cli.library.clone().unwrap_or_else(Library::default_root);
    let lib = Library::open_or_create(&root)?;
    let index = Index::open(&lib)?;
    Ok((lib, index))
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

fn main() -> Result<()> {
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
    match &cli.cmd {
        Cmd::Where => {
            println!(
                "{}",
                cli.library
                    .clone()
                    .unwrap_or_else(Library::default_root)
                    .display()
            );
        }
        Cmd::Import { paths, model } => {
            let (lib, index) = open(&cli)?;
            let cfg = lib.config()?;
            let transcriber = load_transcriber(&lib, model.as_deref())?;
            let mut classifier = BowClassifier::open(&lib.learned_dir(), &cfg.categories)?;
            let enricher = HeuristicEnricher::new();
            let files = collect_files(paths);
            if files.is_empty() {
                bail!("nothing to import");
            }
            let mut failures = 0;
            for f in &files {
                let started = std::time::Instant::now();
                let mut engines = Engines {
                    transcriber: transcriber.as_ref(),
                    classifier: &mut classifier,
                    enricher: &enricher,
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
                            m.category.clone().unwrap_or_default(),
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
        Cmd::Resume { id } => {
            let (lib, index) = open(&cli)?;
            let cfg = lib.config()?;
            let dir = index
                .dir_of(id)?
                .map(PathBuf::from)
                .or_else(|| lib.find_dir(id))
                .ok_or_else(|| anyhow!("memory {id} not found"))?;
            let transcriber = load_transcriber(&lib, None)?;
            let mut classifier = BowClassifier::open(&lib.learned_dir(), &cfg.categories)?;
            let enricher = HeuristicEnricher::new();
            let mut engines = Engines {
                transcriber: transcriber.as_ref(),
                classifier: &mut classifier,
                enricher: &enricher,
            };
            let mut on =
                |p: lake_core::pipeline::Progress| eprintln!("  {} {}", p.stage, p.message);
            let m = lake_core::pipeline::process(&lib, &index, &mut engines, &dir, &mut on)?;
            println!("{} · {} · {}", m.id, m.title, m.status());
        }
        Cmd::List { limit } => {
            let (_lib, index) = open(&cli)?;
            let rows = index.list(*limit)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                for r in rows {
                    println!(
                        "{}  {}  {:>7}  {:<14} {}",
                        r.id,
                        r.when.get(..16).unwrap_or(&r.when),
                        duration_text(r.duration_ms),
                        r.category.unwrap_or_default(),
                        r.title
                    );
                }
            }
        }
        Cmd::Show { id } => {
            let (lib, index) = open(&cli)?;
            let dir = index
                .dir_of(id)?
                .map(PathBuf::from)
                .or_else(|| lib.find_dir(id))
                .ok_or_else(|| anyhow!("memory {id} not found"))?;
            if cli.json {
                let m = Library::read_memory(&dir)?;
                println!("{}", serde_json::to_string_pretty(&m)?);
            } else {
                print!(
                    "{}",
                    std::fs::read_to_string(dir.join(lake_core::library::MEMORY_MD))
                        .unwrap_or_else(|_| "(no note yet)\n".into())
                );
            }
        }
        Cmd::Search { query } => {
            let (_lib, index) = open(&cli)?;
            let hits = index.search(query, 30)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&hits)?);
            } else {
                for h in hits {
                    let title = index.get(&h.id)?.map(|m| m.title).unwrap_or_default();
                    println!("{}  {}\n    {}", h.id, title, h.snippet.replace('\n', " "));
                }
            }
        }
        Cmd::Category { id, category } => {
            let (lib, index) = open(&cli)?;
            let cfg = lib.config()?;
            let mut classifier = BowClassifier::open(&lib.learned_dir(), &cfg.categories)?;
            let m = lake_core::edit::set_category(&lib, &index, &mut classifier, id, category)?;
            println!(
                "{} · {} · {}",
                m.id,
                m.title,
                m.category.unwrap_or_default()
            );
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
                match lake_core::export::export_memory(&dir, &cfg.export, &m, t.as_ref()) {
                    Ok(rec) => {
                        println!("{}", rec.path);
                        m.exports.retain(|r| r.path != rec.path);
                        m.exports.push(rec);
                        m.mark("export", "done", None);
                        Library::write_memory(&dir, &m)?;
                        index.upsert(&dir, &m, t.as_ref())?;
                        n += 1;
                    }
                    Err(e) => eprintln!("{}: {e:#}", m.id),
                }
            }
            eprintln!("{n} notes written");
        }
        Cmd::Reindex => {
            let (lib, index) = open(&cli)?;
            let n = index.rebuild(&lib)?;
            println!("{n} memories indexed");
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
                let default = if s.spec.id == cfg.models.transcriber || s.spec.id == cfg.models.vad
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
                    let mut last = 0u64;
                    let mut on = |done: u64, total: u64| {
                        if done - last > 20_000_000 || done == total {
                            eprintln!("  {} / {} MB", done / 1_000_000, total / 1_000_000);
                            last = done;
                        }
                    };
                    let p = mm.pull(id, &mut on).context("download failed")?;
                    println!("{}", p.display());
                }
                ModelsCmd::Remove { id } => {
                    mm.remove(id)?;
                }
            }
        }
    }
    Ok(())
}

#[allow(dead_code)]
fn _unused(_: &Path) {}
