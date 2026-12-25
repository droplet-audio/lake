//! User edits: every one is a correction Lake records and learns from.
use std::path::Path;

use anyhow::{anyhow, bail, Result};

use serde_json::json;

use crate::engines::{RouteInput, Router};
use crate::events::{BY_USER, MEMORY_CHANGED, MEMORY_DELETED};
use crate::index::Index;
use crate::library::Library;
use crate::memory::Memory;
use crate::pipeline::refresh_outputs;

pub(crate) fn locate(lib: &Library, index: &Index, id: &str) -> Result<std::path::PathBuf> {
    if let Some(d) = index.dir_of(id)? {
        let p = Path::new(&d).to_path_buf();
        if p.join(crate::library::MEMORY_JSON).exists() {
            return Ok(p);
        }
    }
    lib.find_dir(id)
        .ok_or_else(|| anyhow!("memory {id} not found"))
}

/// Let the rules hear what was just logged, and hand the memory back as
/// they left it.
fn heard(lib: &Library, index: &Index, dir: &Path, m: Memory) -> Result<Memory> {
    if crate::rules::settle(lib, index) {
        Library::read_memory(dir)
    } else {
        Ok(m)
    }
}

fn after_edit(lib: &Library, index: &Index, dir: &Path, m: &mut Memory) -> Result<()> {
    let t = Library::read_transcript(dir)?;
    refresh_outputs(lib, index, dir, m, t.as_ref())
}

/// Turn a label on or off by hand (`Some`), or hand it back to Lake (`None`).
/// The router learns from it, so the next memory like this one comes sorted.
pub fn set_label(
    lib: &Library,
    index: &Index,
    router: Option<&dyn Router>,
    id: &str,
    label: &str,
    on: Option<bool>,
) -> Result<Memory> {
    let routed = crate::labels::def(label).is_some();
    if !routed
        && !crate::labels::all(&lib.config()?.labels)
            .iter()
            .any(|l| l.id == label)
    {
        bail!("unknown label {label}");
    }
    let dir = locate(lib, index, id)?;
    let mut m = Library::read_memory(&dir)?;
    // Asking for what is already so (a double click) changes nothing: no
    // second correction in the log, no second example for the router.
    if m.label_overrides.get(label).copied() == on {
        return Ok(m);
    }
    let was = m.labels.iter().any(|l| l == label);
    match on {
        Some(v) => {
            m.label_overrides.insert(label.to_string(), v);
        }
        None => {
            m.label_overrides.remove(label);
        }
    }
    m.settle_labels();
    index.record_correction(
        id,
        &format!("label:{label}"),
        Some(if was { "on" } else { "off" }),
        Some(match on {
            Some(true) => "on",
            Some(false) => "off",
            None => "lake",
        }),
    )?;
    // the router only knows its own labels
    let router = router.filter(|_| routed);
    if let (Some(router), Some(t)) = (router, Library::read_transcript(&dir)?) {
        let input = RouteInput {
            transcript: &t,
            duration_ms: m.duration_ms,
        };
        // Only a real disagreement is an example worth keeping: confirming
        // what Lake already said teaches nothing new.
        let lake_said = m.routing.iter().any(|s| s.label == label && s.on);
        let teach = on.filter(|v| *v != lake_said || m.routing.is_empty());
        router.teach(id, &input, label, teach)?;
        router.save()?;
    }
    after_edit(lib, index, &dir, &mut m)?;
    index.emit(
        MEMORY_CHANGED,
        Some(id),
        BY_USER,
        json!({ "field": "label", "label": label, "on": on }),
    )?;
    heard(lib, index, &dir, m)
}

/// After Lake dropped a label of the router's: every memory the router gave
/// it to is settled again without it, so it is what else it is, or a Memory.
/// What the person or a rule set stays in `memory.json` (the label is no
/// longer shown, and comes back with them if the person makes one of that
/// name). Says how many memories changed; a second call changes none.
pub fn settle_all(lib: &Library, index: &Index) -> Result<usize> {
    let known = |label: &str| crate::labels::def(label).is_some();
    let mut n = 0;
    for dir in lib.memory_dirs() {
        let Ok(mut m) = Library::read_memory(&dir) else {
            continue;
        };
        if m.routing.iter().all(|s| known(&s.label)) {
            continue;
        }
        m.routing.retain(|s| known(&s.label));
        m.settle_labels();
        after_edit(lib, index, &dir, &mut m)?;
        n += 1;
    }
    Ok(n)
}

pub fn set_title(lib: &Library, index: &Index, id: &str, title: &str) -> Result<Memory> {
    let dir = locate(lib, index, id)?;
    let mut m = Library::read_memory(&dir)?;
    let title = title.trim();
    if m.title == title {
        return Ok(m); // saved twice, or left as it was: not a correction
    }
    index.record_correction(id, "title", Some(&m.title), Some(title))?;
    m.title = title.to_string();
    m.title_by = Some("user".into());
    after_edit(lib, index, &dir, &mut m)?;
    index.emit(
        MEMORY_CHANGED,
        Some(id),
        BY_USER,
        json!({ "field": "title" }),
    )?;
    heard(lib, index, &dir, m)
}

pub fn set_tags(lib: &Library, index: &Index, id: &str, tags: Vec<String>) -> Result<Memory> {
    let dir = locate(lib, index, id)?;
    let mut m = Library::read_memory(&dir)?;
    index.record_correction(id, "tags", Some(&m.tags.join(",")), Some(&tags.join(",")))?;
    m.tags = tags;
    after_edit(lib, index, &dir, &mut m)?;
    index.emit(
        MEMORY_CHANGED,
        Some(id),
        BY_USER,
        json!({ "field": "tags" }),
    )?;
    heard(lib, index, &dir, m)
}

/// Tick one of a memory's to-dos off, or untick it. `todo` is its text, or
/// its number in the list (1 is the first).
pub fn set_done(lib: &Library, index: &Index, id: &str, todo: &str, done: bool) -> Result<Memory> {
    let dir = locate(lib, index, id)?;
    let mut m = Library::read_memory(&dir)?;
    let todo = todo.trim();
    let todos = m.todos();
    let text = match todo.parse::<usize>() {
        Ok(n) => n.checked_sub(1).and_then(|i| todos.get(i)),
        Err(_) => todos.iter().find(|a| **a == todo),
    };
    let Some(text) = text.map(|a| a.to_string()) else {
        bail!("memory {id} has no to-do {todo:?}");
    };
    if m.is_done(&text) == done {
        return Ok(m); // ticked twice: nothing changed
    }
    if done {
        m.done.insert(text.clone(), crate::now_rfc3339());
    } else {
        m.done.remove(&text);
    }
    after_edit(lib, index, &dir, &mut m)?;
    index.emit(
        MEMORY_CHANGED,
        Some(id),
        BY_USER,
        json!({ "field": "done", "todo": text, "done": done }),
    )?;
    heard(lib, index, &dir, m)
}

/// Remove a memory from the library. Its directory goes to `trash/`, where
/// it stays for `trash::KEEP_DAYS` days, and the other copies Lake made of
/// its recording go at once (`trash::remove_copies`).
/// Deleting one that is already gone succeeds: the outcome asked for holds.
pub fn delete(lib: &Library, index: &Index, id: &str) -> Result<()> {
    delete_from(lib, index, id, crate::trash::playback_cache().as_deref())
}

/// `delete`, naming the folder the player's copies are in.
pub fn delete_from(lib: &Library, index: &Index, id: &str, playback: Option<&Path>) -> Result<()> {
    let warn = |what: &Path| tracing::warn!("still there: {}", what.display());
    let Ok(dir) = locate(lib, index, id) else {
        // gone from disk (a second click, or removed by hand): drop the index row too
        index.remove(id)?;
        crate::trash::remove_playback(id, playback, &mut |p| {
            if std::fs::remove_file(p).is_err() && p.exists() {
                warn(p)
            }
        });
        return Ok(());
    };
    let memory = Library::read_memory(&dir).ok();
    let trash = crate::trash::dir(lib);
    std::fs::create_dir_all(&trash)?;
    let name = dir
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    let kept = trash.join(name);
    std::fs::rename(&dir, &kept)?;
    if let Err(e) = crate::trash::mark(&kept) {
        // without the note its thirty days start when Lake next looks
        tracing::warn!("{}: {e:#}", kept.display());
    }
    index.remove(id)?;
    if let Err(e) = crate::searches::forget_memory(lib, id) {
        tracing::warn!("search history still names {id}: {e}");
    }
    if let Some(m) = &memory {
        for problem in crate::trash::remove_copies(lib, index, m, &kept, playback) {
            tracing::warn!("a copy of {id} is still there: {problem}");
        }
    }
    index.emit(MEMORY_DELETED, Some(id), BY_USER, json!({}))?;
    crate::rules::settle(lib, index);
    if let Err(e) = crate::trash::sweep(lib) {
        tracing::warn!("emptying the trash: {e:#}");
    }
    Ok(())
}

/// Names a speaker of one memory ("me" for the wearer). Lake remembers the
/// voice: other memories where the same voice speaks unnamed are labelled
/// too, and so are later recordings. An empty name makes the speaker
/// anonymous again in this memory. Returns how many other memories changed.
pub fn name_speaker(
    lib: &Library,
    index: &Index,
    dir: &Path,
    speaker: &str,
    name: &str,
) -> Result<usize> {
    use crate::speakers::{VoiceBook, ME};
    let _book = crate::speakers::book_lock();
    let mut sp = crate::speakers::Speakers::read(dir)?
        .ok_or_else(|| anyhow!("this memory has no speaker labels yet"))?;
    let i = sp
        .speakers
        .iter()
        .position(|s| s.id.eq_ignore_ascii_case(speaker))
        .ok_or_else(|| anyhow!("no speaker {speaker} in this memory"))?;
    let name = name.trim();
    let mut m = Library::read_memory(dir)?;
    let old = sp.speakers[i].label.clone();
    let mut book = VoiceBook::load(&lib.root)?;
    let voice_id = if name.is_empty() {
        None
    } else if name.eq_ignore_ascii_case("me") {
        Some(ME.to_string())
    } else {
        book.voices
            .iter()
            .find(|v| v.id != ME && v.name.eq_ignore_ascii_case(name))
            .map(|v| v.id.clone())
            .or(Some(String::new()))
    };
    let label = match &voice_id {
        None => String::new(),
        Some(v) if v == ME => "Me".to_string(),
        Some(_) => name.to_string(),
    };
    // Whatever this speaker taught before is taken back: a "Me" from the
    // microphones the user now corrects, or an earlier name for it (a typo,
    // the wrong person). Naming it the same again teaches it once, not twice.
    let from = crate::speakers::taught_key(&m.id, &sp.speakers[i].id);
    if let Some(was) = sp.speakers[i].voice_id.clone() {
        book.unlearn(&was, &from);
    }
    if let Some(v) = &voice_id {
        let print = sp.speakers[i].print.clone();
        let learned = book.learn_from(
            if v.is_empty() { None } else { Some(v.as_str()) },
            &label,
            &from,
            &print,
            sp.speakers[i].print_seconds(),
        );
        // only one Me per recording
        if learned == ME {
            for (j, s) in sp.speakers.iter_mut().enumerate() {
                if j != i && s.voice_id.as_deref() == Some(ME) {
                    book.unlearn(ME, &crate::speakers::taught_key(&m.id, &s.id));
                    s.voice_id = None;
                    s.source = String::new();
                    s.confidence = None;
                }
            }
        }
        let s = &mut sp.speakers[i];
        s.voice_id = Some(learned);
        s.label = label.clone();
        s.source = "user".into();
        s.confidence = None;
    } else {
        let s = &mut sp.speakers[i];
        s.voice_id = None;
        s.source = String::new();
        s.confidence = None;
    }
    renumber(&mut sp);
    book.save(&lib.root)?;
    save_speakers(lib, index, dir, &mut m, &sp)?;
    index.record_correction(&m.id, "speaker", Some(&old), Some(&sp.speakers[i].label))?;
    index.emit(
        MEMORY_CHANGED,
        Some(&m.id),
        BY_USER,
        json!({ "field": "speaker", "speaker": sp.speakers[i].id }),
    )?;
    // teach the rest of the library
    let mut changed = 0;
    for other in lib.memory_dirs() {
        if other == dir {
            continue;
        }
        if relabel_with_book(lib, index, &other, &book)? {
            changed += 1;
        }
    }
    crate::rules::settle(lib, index);
    Ok(changed)
}

/// Forgets a remembered voice: memories that named it by voice alone go back
/// to "Speaker n"; names you typed into a memory stay in that memory. The
/// person's voice print goes from every memory that carried it, the deleted
/// ones still in `trash/` included, so no file of the library holds it.
pub fn forget_voice(lib: &Library, index: &Index, voice_id: &str) -> Result<()> {
    use crate::speakers::VoiceBook;
    let _book = crate::speakers::book_lock();
    let mut book = VoiceBook::load(&lib.root)?;
    let before = book.voices.len();
    book.voices.retain(|v| v.id != voice_id);
    if book.voices.len() == before {
        return Err(anyhow!("no remembered voice {voice_id}"));
    }
    book.save(&lib.root)?;
    for dir in lib.memory_dirs() {
        // first, while the speakers still say whose voice each is
        drop_prints(&dir, voice_id)?;
        relabel_with_book(lib, index, &dir, &book)?;
    }
    let trashed = std::fs::read_dir(lib.root.join("trash"))
        .into_iter()
        .flatten()
        .flatten();
    for entry in trashed {
        if let Err(e) = drop_prints(&entry.path(), voice_id) {
            tracing::warn!("{}: {e:#}", entry.path().display());
        }
    }
    Ok(())
}

/// Takes the voice print away from every speaker of the memory in `dir`
/// that is the voice `voice_id`, however it came by the name. The speaker
/// and its turns stay. True if a print was removed.
fn drop_prints(dir: &Path, voice_id: &str) -> Result<bool> {
    let Some(mut sp) = crate::speakers::Speakers::read(dir)? else {
        return Ok(false);
    };
    let mut dropped = false;
    for s in sp.speakers.iter_mut() {
        if s.voice_id.as_deref() == Some(voice_id) && !s.print.is_empty() {
            // the seconds of speech it was made from stand in the talk time
            s.print = Vec::new();
            s.print_s = 0.0;
            dropped = true;
        }
    }
    if dropped {
        sp.write(dir)?;
    }
    Ok(dropped)
}

/// Renames a remembered person everywhere ("Anna" becomes "Anna Kovacs").
pub fn rename_voice(lib: &Library, index: &Index, voice_id: &str, name: &str) -> Result<usize> {
    use crate::speakers::{VoiceBook, ME};
    let name = name.trim();
    if name.is_empty() {
        return Err(anyhow!("a name cannot be empty"));
    }
    if voice_id == ME {
        return Err(anyhow!("the wearer is always \"Me\""));
    }
    let _book = crate::speakers::book_lock();
    let mut book = VoiceBook::load(&lib.root)?;
    let v = book
        .voices
        .iter_mut()
        .find(|v| v.id == voice_id)
        .ok_or_else(|| anyhow!("no remembered voice {voice_id}"))?;
    v.name = name.to_string();
    book.save(&lib.root)?;
    let mut changed = 0;
    for dir in lib.memory_dirs() {
        if relabel_with_book(lib, index, &dir, &book)? {
            changed += 1;
        }
    }
    Ok(changed)
}

/// Brings one memory's labels in line with the voice book: voices Lake no
/// longer knows lose the name it had recognised, renamed voices take their
/// new name, unnamed voices that now match a remembered one take
/// its name. Names typed into this memory are left alone. True if changed.
pub fn relabel_with_book(
    lib: &Library,
    index: &Index,
    dir: &Path,
    book: &crate::speakers::VoiceBook,
) -> Result<bool> {
    use crate::speakers::{cosine, match_threshold, recognise, ME};
    let Some(mut sp) = crate::speakers::Speakers::read(dir)? else {
        return Ok(false);
    };
    let mut touched = false;
    // a voice Lake no longer knows (forgotten, or its only recording was
    // renamed): memories that had only recognised it go back to "Speaker n",
    for s in sp.speakers.iter_mut() {
        if s.source != "voice" {
            continue;
        }
        // ... or a voice that, after a correction, no longer sounds like this
        // (judged as if it were the only voice known: a name once given does
        // not go away because Lake has learned more people since)
        let still = s
            .voice_id
            .as_deref()
            .and_then(|id| book.get(id))
            .is_some_and(|v| {
                cosine(&v.print, &s.print) >= match_threshold(s.print_seconds(), v.seconds(), 1)
            });
        if !still {
            s.voice_id = None;
            s.source = String::new();
            s.confidence = None;
            touched = true;
        }
    }
    // renamed voices
    for s in sp.speakers.iter_mut() {
        if let Some(v) = s.voice_id.as_deref().and_then(|id| book.get(id)) {
            let want = if v.id == ME { "Me" } else { v.name.as_str() };
            if s.label != want {
                s.label = want.to_string();
                touched = true;
            }
        }
    }
    // newly known voices
    for s in sp.speakers.iter_mut() {
        if s.voice_id.is_some() {
            continue;
        }
        if let Some((k, sim)) = recognise(book, &s.print, s.print_seconds()) {
            let v = &book.voices[k];
            s.voice_id = Some(v.id.clone());
            s.label = if v.id == ME {
                "Me".into()
            } else {
                v.name.clone()
            };
            s.source = "voice".into();
            s.confidence = Some(sim);
            touched = true;
        }
    }
    // two speakers that are now the same person become one
    let folded = sp.merge_same_voice();
    if touched {
        renumber(&mut sp);
        let mut m = Library::read_memory(dir)?;
        if !folded.is_empty() {
            if let Some(mut t) = Library::read_transcript(dir)? {
                crate::speakers::rename_speaker_ids(&mut t, &folded);
                Library::write_transcript(dir, &t)?;
            }
        }
        save_speakers(lib, index, dir, &mut m, &sp)?;
    }
    Ok(touched)
}

/// "Speaker n" for the unnamed, numbered in order of first speech.
fn renumber(sp: &mut crate::speakers::Speakers) {
    let mut n = 0;
    for s in sp.speakers.iter_mut() {
        if s.voice_id.is_none() {
            n += 1;
            s.label = format!("Speaker {n}");
        }
    }
}

fn save_speakers(
    lib: &Library,
    index: &Index,
    dir: &Path,
    m: &mut Memory,
    sp: &crate::speakers::Speakers,
) -> Result<()> {
    sp.write(dir)?;
    if let Some(mut t) = Library::read_transcript(dir)? {
        crate::speakers::relabel(&mut t, sp);
        Library::write_transcript(dir, &t)?;
    }
    after_edit(lib, index, dir, m)
}
