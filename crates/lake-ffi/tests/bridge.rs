//! The bridge end to end, as the iOS app drives it: a clip in the Droplet's
//! own format, a host recogniser behind the C callback, and Lake's pipeline
//! in between.
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};

use lake_core::engines::{Engines, Transcriber};
use lake_core::transcript::Transcript;
use lake_core::{Index, Library};
use serde_json::{json, Value};

const SAID: &str = r#"{"language":"en","segments":[{"start_ms":400,"end_ms":2900,
  "text":"Remind me to call the dentist tomorrow.",
  "words":[{"start_ms":400,"end_ms":800,"text":"Remind","confidence":0.9},
           {"start_ms":800,"end_ms":1000,"text":"me"},
           {"start_ms":1000,"end_ms":1200,"text":"to"},
           {"start_ms":1200,"end_ms":1500,"text":"call"},
           {"start_ms":1500,"end_ms":1700,"text":"the"},
           {"start_ms":1700,"end_ms":2300,"text":"dentist"},
           {"start_ms":2300,"end_ms":2900,"text":"tomorrow."}]}]}"#;

/// What the recogniser was handed, per call.
#[derive(Default)]
struct Heard {
    samples: Vec<usize>,
    answer: Option<&'static str>,
}

unsafe extern "C" fn recogniser(ctx: *mut c_void, pcm: *const f32, n: usize) -> *mut c_char {
    let heard = &mut *(ctx as *mut Heard);
    assert!(!pcm.is_null());
    assert!(std::slice::from_raw_parts(pcm, n)
        .iter()
        .all(|x| x.is_finite()));
    heard.samples.push(n);
    match heard.answer {
        // from malloc, as lake_ffi.h asks: Lake frees it
        Some(json) => libc::strdup(CString::new(json).unwrap().as_ptr()),
        None => std::ptr::null_mut(),
    }
}

/// Through the C functions, as Swift calls them.
fn call(method: &str, args: Value, heard: Option<&mut Heard>) -> Result<Value, String> {
    let (m, a) = (
        CString::new(method).unwrap(),
        CString::new(args.to_string()).unwrap(),
    );
    let (f, ctx): (Option<lake_ffi::TranscribeFn>, *mut c_void) = match heard {
        Some(h) => (Some(recogniser), h as *mut Heard as *mut c_void),
        None => (None, std::ptr::null_mut()),
    };
    let answer: Value = unsafe {
        let raw = lake_ffi::lake_call(m.as_ptr(), a.as_ptr(), f, ctx);
        let v = serde_json::from_str(CStr::from_ptr(raw).to_str().unwrap()).unwrap();
        lake_ffi::lake_free(raw);
        v
    };
    match answer.get("error") {
        Some(e) => Err(e.as_str().unwrap().to_string()),
        None => Ok(answer["ok"].clone()),
    }
}

const BOOT_ID: u32 = 7;
const BOOT_MS: u64 = 123_456;
/// 2026-12-20 11:44:34 UTC.
const START: u32 = 1_797_767_074;

fn stamp() -> Vec<u8> {
    let mut v = vec![0, 0, 32, 0];
    v.extend_from_slice(b"DCM1");
    v.extend_from_slice(&BOOT_ID.to_le_bytes());
    v.extend_from_slice(&BOOT_MS.to_le_bytes());
    for x in [START - 60, 0u32, 0, 2_500] {
        v.extend_from_slice(&x.to_le_bytes());
    }
    v
}

/// A clip as the firmware stores it (two tones, 4 s), and its left
/// microphone as READ_CHANNEL sends it.
fn clip() -> (Vec<u8>, Vec<u8>) {
    let mut enc = [(); 2].map(|_| {
        let mut e =
            opus::Encoder::new(16_000, opus::Channels::Mono, opus::Application::LowDelay).unwrap();
        e.set_bitrate(opus::Bitrate::Bits(40_000)).unwrap();
        e
    });
    let (mut whole, mut left) = (stamp(), stamp());
    for frame in 0..200 {
        let tone = |hz: f32| -> Vec<i16> {
            (0..320)
                .map(|i| {
                    let t = (frame * 320 + i) as f32 / 16_000.0;
                    (3000.0 * (2.0 * std::f32::consts::PI * hz * t).sin()) as i16
                })
                .collect()
        };
        let l = enc[0].encode_vec(&tone(440.0), 400).unwrap();
        let r = enc[1].encode_vec(&tone(660.0), 400).unwrap();
        whole.extend_from_slice(&(l.len() as u16).to_le_bytes());
        whole.extend_from_slice(&(r.len() as u16).to_le_bytes());
        whole.extend_from_slice(&l);
        whole.extend_from_slice(&r);
        left.extend_from_slice(&(l.len() as u16).to_le_bytes());
        left.extend_from_slice(&[0, 0]);
        left.extend_from_slice(&l);
    }
    (whole, left)
}

fn clip_args(bytes: usize) -> Value {
    json!({ "id": 3, "start": START, "duration_ms": 4000, "bytes": bytes, "flags": 0 })
}

struct Fixture {
    _tmp: tempfile::TempDir,
    library: PathBuf,
    scratch: PathBuf,
    raw: PathBuf,
    channel: PathBuf,
    bytes: usize,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let (whole, left) = clip();
    let raw = tmp.path().join("arrived.drp");
    let channel = tmp.path().join("arrived.ch0");
    std::fs::write(&raw, &whole).unwrap();
    std::fs::write(&channel, &left).unwrap();
    Fixture {
        library: tmp.path().join("Lake"),
        scratch: tmp.path().join("preview"),
        raw,
        channel,
        bytes: whole.len(),
        _tmp: tmp,
    }
}

fn import_clip(f: &Fixture, heard: &mut Heard) -> Result<Value, String> {
    call(
        "clip.import",
        json!({
            "library": f.library, "path": f.raw, "serial": "2CE413F1A9BF090D",
            "clip": clip_args(f.bytes), "now_unix": START + 30,
            "engine": "fluidaudio", "model": "parakeet-tdt-0.6b-v3-coreml",
        }),
        Some(heard),
    )
}

#[test]
fn a_clip_becomes_a_memory_with_the_rules_labels() {
    let f = fixture();
    let mut heard = Heard {
        answer: Some(SAID),
        ..Default::default()
    };
    let opened = call("library.open", json!({ "library": f.library }), None).unwrap();
    assert_eq!(opened["memories"], 0);

    let out = import_clip(&f, &mut heard).unwrap();
    assert_eq!(out["duplicate"], false);
    assert_eq!(out["whole"], true);
    let m = &out["memory"];
    assert_eq!(m["source"], "droplet");
    assert_eq!(m["text"], "Remind me to call the dentist tomorrow.");
    // the default rule "remind me" gives the label; no router ran
    assert_eq!(m["labels"], json!(["reminder"]));
    assert_eq!(m["when"], "2026-12-20T11:44:34Z");
    assert_eq!(m["status"], "done");
    // the recogniser heard the clip once, at 16 kHz (4 s less the 80 ms head)
    assert_eq!(heard.samples, vec![62_720]);
    assert!(out["timings"]["recogniser_ms"].as_f64().unwrap() >= 0.0);
    assert!(out["timings"]["stages_ms"]["transcribe"].is_number());

    // kept as the desktop keeps a synced clip
    let dir = f.library.join("droplet").join("2CE413F1A9BF090D");
    let raw = dir
        .join("raw")
        .join(format!("{START}_3_{BOOT_ID}_{BOOT_MS}.drp"));
    assert_eq!(
        std::fs::read(&raw).unwrap(),
        std::fs::read(&f.raw).unwrap(),
        "the device's bytes are kept untouched"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("synced.txt")).unwrap(),
        format!("v2 {START} 3 {} {BOOT_ID} {BOOT_MS}\n", f.bytes)
    );
    let flac = PathBuf::from(out["flac"].as_str().unwrap());
    let note = lake_core::clip_note::ClipNote::read(&flac).unwrap();
    assert_eq!(note.press_ms, Some(2_500));
    assert_eq!(note.raw_sha256, out["raw_sha256"].as_str().unwrap());

    // the library holds it now, and says so
    let held = call(
        "clip.held",
        json!({ "library": f.library, "serial": "2CE413F1A9BF090D", "clips": [
            { "id": 3, "start": START, "bytes": f.bytes, "stamp": { "boot_id": BOOT_ID, "boot_ms": BOOT_MS } },
            // the same number after the device restarted: another clip
            { "id": 3, "start": START, "bytes": f.bytes, "stamp": { "boot_id": BOOT_ID + 1, "boot_ms": 9 } },
            // being recorded
            { "id": 3, "start": START, "bytes": f.bytes, "flags": 4, "stamp": { "boot_id": BOOT_ID, "boot_ms": BOOT_MS } },
        ]}),
        None,
    )
    .unwrap();
    assert_eq!(held, json!([true, false, false]));

    // the same clip again is the same memory, and is not transcribed again
    let again = import_clip(&f, &mut heard).unwrap();
    assert_eq!(again["duplicate"], true);
    assert_eq!(again["memory"]["id"], m["id"]);
    assert_eq!(heard.samples.len(), 1);

    let list = call("memories.list", json!({ "library": f.library }), None).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["id"], m["id"]);

    let got = call(
        "memory.get",
        json!({ "library": f.library, "id": m["id"] }),
        None,
    )
    .unwrap();
    assert!(Path::new(got["audio"].as_str().unwrap()).exists());
    assert_eq!(got["transcript"]["engine"], "fluidaudio");
    assert_eq!(
        got["transcript"]["segments"][0]["words"][5]["text"],
        "dentist"
    );
    assert_eq!(got["memory"]["stages"]["route"]["state"], "pending");
    assert!(got["peaks"].is_object() || got["peaks"].is_array());

    // the person's edits go through Lake's own edit path
    let renamed = call(
        "memory.set_title",
        json!({ "library": f.library, "id": m["id"], "title": "Dentist" }),
        None,
    )
    .unwrap();
    assert_eq!(renamed["title"], "Dentist");
    let off = call(
        "memory.set_label",
        json!({ "library": f.library, "id": m["id"], "label": "reminder", "on": false }),
        None,
    )
    .unwrap();
    assert_eq!(off["labels"], json!(["memory"]));
    call(
        "memory.delete",
        json!({ "library": f.library, "id": m["id"] }),
        None,
    )
    .unwrap();
    let list = call("memories.list", json!({ "library": f.library }), None).unwrap();
    assert!(list.as_array().unwrap().is_empty());
    // deleting a memory never touches the device's bytes
    assert!(raw.exists());
}

/// The same transcript through Lake's own import, with no bridge.
struct Fixed;

impl Transcriber for Fixed {
    fn id(&self) -> &str {
        "fluidaudio"
    }
    fn model(&self) -> &str {
        "parakeet-tdt-0.6b-v3-coreml"
    }
    fn transcribe(
        &self,
        _pcm: &[f32],
        _language: Option<&str>,
        _progress: &mut dyn FnMut(f32),
    ) -> anyhow::Result<Transcript> {
        let v: Value = serde_json::from_str(SAID)?;
        let mut t = Transcript::new(self.id(), self.model());
        t.language = Some("en".into());
        t.segments = serde_json::from_value(v["segments"].clone())?;
        Ok(t)
    }
}

/// `memory.json` without what differs between any two imports of one file:
/// its id, the clock, where the file came from and how long the work took.
fn comparable(dir: &Path) -> Value {
    let mut v: Value =
        serde_json::from_slice(&std::fs::read(dir.join("memory.json")).unwrap()).unwrap();
    let m = v.as_object_mut().unwrap();
    for key in ["id", "created_at", "updated_at"] {
        m.remove(key);
    }
    m["source"].as_object_mut().unwrap().remove("original_path");
    let p = m["provenance"].as_object_mut().unwrap();
    for key in ["transcribe_seconds", "route_ms", "diarize_seconds"] {
        p.remove(key);
    }
    if let Some(prep) = p.get_mut("audio_prep").and_then(|a| a.as_object_mut()) {
        prep.remove("millis");
    }
    for (_, stage) in m["stages"].as_object_mut().unwrap() {
        stage.as_object_mut().unwrap().remove("at");
    }
    for (_, run) in m
        .get_mut("runs")
        .and_then(|r| r.as_object_mut())
        .into_iter()
        .flatten()
    {
        if let Some(run) = run.as_object_mut() {
            run.remove("at");
            run.remove("event");
        }
    }
    v
}

#[test]
fn the_bridge_writes_the_memory_lakes_own_import_writes() {
    let f = fixture();
    let mut heard = Heard {
        answer: Some(SAID),
        ..Default::default()
    };
    let out = import_clip(&f, &mut heard).unwrap();
    let lib = Library::open_or_create(&f.library).unwrap();
    let via_bridge = lib.find_dir(out["memory"]["id"].as_str().unwrap()).unwrap();

    // the FLAC and note the bridge wrote, imported by the core alone into
    // another library
    let other = Library::open_or_create(f.library.with_file_name("Other")).unwrap();
    let index = Index::open(&other).unwrap();
    let enricher = lake_ml::HeuristicEnricher::new();
    let mut engines = Engines {
        transcriber: &Fixed,
        router: None,
        enricher: &enricher,
        diarizer: None,
    };
    let m = lake_core::pipeline::import_file(
        &other,
        &index,
        &mut engines,
        Path::new(out["flac"].as_str().unwrap()),
        &mut |_| {},
    )
    .unwrap();
    let direct = other.find_dir(&m.id).unwrap();
    assert_eq!(comparable(&via_bridge), comparable(&direct));
    assert_eq!(
        std::fs::read(via_bridge.join("transcript.json")).unwrap(),
        std::fs::read(direct.join("transcript.json")).unwrap()
    );
    assert_eq!(
        std::fs::read(via_bridge.join("source.flac")).unwrap(),
        std::fs::read(direct.join("source.flac")).unwrap()
    );
}

#[test]
fn one_microphone_previews_the_memory_without_adding_it() {
    let f = fixture();
    let mut heard = Heard {
        answer: Some(SAID),
        ..Default::default()
    };
    // a rule of the person's own applies to the preview too
    std::fs::create_dir_all(f.library.join("rules")).unwrap();
    call("library.open", json!({ "library": f.library }), None).unwrap();
    std::fs::write(
        f.library.join("rules").join("mine.toml"),
        "[[rule]]\nid = \"teeth\"\nif = { text.any_of = [\"dentist\"] }\nthen = [{ action = \"tag.add\", tag = \"teeth\" }]\n",
    )
    .unwrap();
    let out = call(
        "clip.preview",
        json!({
            "library": f.library, "scratch": f.scratch, "path": f.channel,
            "clip": clip_args(f.bytes), "now_unix": START + 30,
            "engine": "fluidaudio", "model": "parakeet-tdt-0.6b-v3-coreml",
        }),
        Some(&mut heard),
    )
    .unwrap();
    assert_eq!(out["labels"], json!(["reminder"]));
    assert_eq!(out["tags"], json!(["teeth"]));
    assert_eq!(out["text"], "Remind me to call the dentist tomorrow.");
    assert_eq!(out["when"], "2026-12-20T11:44:34Z");
    assert_eq!(out["duration_ms"], 3_920);
    assert_eq!(heard.samples, vec![62_720]);
    // nothing reached the library, and the working folder is gone
    let list = call("memories.list", json!({ "library": f.library }), None).unwrap();
    assert!(list.as_array().unwrap().is_empty());
    assert!(!f.library.join("droplet").exists());
    assert!(!f.scratch.exists());

    // a working folder inside the library would be emptied: refused
    let bad = call(
        "clip.preview",
        json!({
            "library": f.library, "scratch": f.library.join("memories"), "path": f.channel,
            "clip": clip_args(f.bytes), "now_unix": START,
        }),
        Some(&mut heard),
    );
    assert!(bad.unwrap_err().contains("outside the library"));
    assert!(f.library.join("memories").exists());
}

#[test]
fn failures_are_answers_not_crashes() {
    let f = fixture();
    assert!(call("no.such", json!({}), None)
        .unwrap_err()
        .contains("unknown method"));
    // no recogniser given
    let mut none = Heard::default();
    let e = call(
        "clip.import",
        json!({ "library": f.library, "path": f.raw, "clip": clip_args(f.bytes), "now_unix": START }),
        None,
    )
    .unwrap_err();
    assert!(e.contains("speech recogniser"), "{e}");
    // the recogniser failed: the clip is kept and the memory says what failed
    let e = import_clip(&f, &mut none).unwrap_err();
    assert!(e.contains("gave no answer"), "{e}");
    let dir = f.library.join("droplet").join("2CE413F1A9BF090D");
    assert!(dir
        .join("raw")
        .join(format!("{START}_3_{BOOT_ID}_{BOOT_MS}.drp"))
        .exists());
    // and the next try, with a recogniser that works, finishes the same memory
    let mut heard = Heard {
        answer: Some(SAID),
        ..Default::default()
    };
    let out = import_clip(&f, &mut heard).unwrap();
    assert_eq!(out["duplicate"], true);
    assert_eq!(out["memory"]["status"], "done");
    assert_eq!(out["memory"]["labels"], json!(["reminder"]));
    // a clip cut short in transit is not kept as if it were whole
    std::fs::write(&f.raw, &std::fs::read(&f.raw).unwrap()[..1000]).unwrap();
    let e = import_clip(&f, &mut heard).unwrap_err();
    assert!(e.contains("got 1000 of"), "{e}");
    // arguments that are not JSON
    let (m, a) = (
        CString::new("library.open").unwrap(),
        CString::new("{").unwrap(),
    );
    unsafe {
        let raw = lake_ffi::lake_call(m.as_ptr(), a.as_ptr(), None, std::ptr::null_mut());
        assert!(CStr::from_ptr(raw).to_str().unwrap().contains("error"));
        lake_ffi::lake_free(raw);
        lake_ffi::lake_free(std::ptr::null_mut());
    }
}
