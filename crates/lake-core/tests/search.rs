//! Search end to end, against a real library on disk: a result is a moment.
use lake_core::index::Index;
use lake_core::memory::{Memory, Source};
use lake_core::transcript::{Segment, Transcript, Word};
use lake_core::Library;

struct Lake {
    _tmp: tempfile::TempDir,
    lib: Library,
    index: Index,
}

fn lake() -> Lake {
    let tmp = tempfile::tempdir().unwrap();
    let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
    let index = Index::open(&lib).unwrap();
    Lake {
        _tmp: tmp,
        lib,
        index,
    }
}

/// A segment whose words are one second apart, the first at `start_s`.
fn said(speaker: &str, start_s: u32, text: &str) -> Segment {
    let words: Vec<Word> = text
        .split_whitespace()
        .enumerate()
        .map(|(i, w)| Word {
            start_ms: (start_s + i as u32) * 1000,
            end_ms: (start_s + i as u32) * 1000 + 900,
            text: w.into(),
            confidence: None,
        })
        .collect();
    Segment {
        start_ms: start_s * 1000,
        end_ms: words.last().map(|w| w.end_ms).unwrap_or(start_s * 1000),
        text: text.into(),
        speaker: Some(speaker.into()),
        speaker_id: None,
        words,
    }
}

/// `n` words nobody will search for, as one segment.
fn filler(start_s: u32, n: usize) -> Segment {
    let text: Vec<String> = (0..n).map(|i| format!("filler{}", i % 7)).collect();
    said("Me", start_s, &text.join(" "))
}

impl Lake {
    fn memory(&self, title: &str, segments: Vec<Segment>) -> String {
        let id = ulid::Ulid::generate().to_string();
        let dir = self.lib.new_memory_dir(&id).unwrap();
        let mut m = Memory::new(
            id.clone(),
            Source {
                kind: "file".into(),
                ..Default::default()
            },
        );
        m.title = title.into();
        let mut t = Transcript::new("test", "test");
        t.segments = segments;
        Library::write_memory(&dir, &m).unwrap();
        Library::write_transcript(&dir, &t).unwrap();
        self.index.upsert(&dir, &m, Some(&t)).unwrap();
        id
    }
}

#[test]
fn a_result_is_the_moment_the_words_were_said() {
    let l = lake();
    let id = l.memory(
        "Lunch",
        vec![
            filler(0, 200),
            said(
                "Santiago",
                200,
                "So the lease runs through August and they want more",
            ),
            filler(210, 200),
        ],
    );
    let hits = l.index.search("lease", 10).unwrap();
    assert_eq!(hits.len(), 1);
    let hit = &hits[0];
    assert_eq!(hit.id, id);
    // "lease" is the third word of a segment that starts at 200 s: the quote
    // starts on the sentence, and holds the word
    assert_eq!(hit.moment.start_ms, 200_000);
    assert!(hit.moment.end_ms > 202_000, "{:?}", hit.moment);
    assert!(
        hit.moment.snippet.contains("the [lease] runs"),
        "{}",
        hit.moment.snippet
    );
    assert_eq!(hit.moment.speaker.as_deref(), Some("Santiago"));
    assert!(hit.moment.all_words);
    assert!(!hit.moment.in_title);
    assert_eq!(hit.rank, -hit.moment.score);
}

#[test]
fn a_word_need_not_be_spelled_as_it_was_said() {
    let l = lake();
    let id = l.memory(
        "Call",
        vec![said("Me", 0, "I promised her the keys by Friday")],
    );
    for q in ["promise", "promises", "KEY"] {
        let hits = l.index.search(q, 10).unwrap();
        assert_eq!(hits.len(), 1, "{q}");
        assert_eq!(hits[0].id, id);
    }
}

#[test]
fn a_memory_that_holds_only_some_of_the_words_is_still_found_after_one_that_holds_all() {
    let l = lake();
    let both = l.memory(
        "One",
        vec![said("Me", 0, "the landlord sent the lease on Thursday")],
    );
    let one = l.memory(
        "Two",
        vec![said("Me", 0, "we talked about the lease again")],
    );
    l.memory(
        "Three",
        vec![said("Me", 0, "nothing of the kind was said here")],
    );
    let hits = l.index.search("landlord lease", 10).unwrap();
    let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, [both.as_str(), one.as_str()]);
    assert!(hits[0].moment.all_words);
    assert!(!hits[1].moment.all_words);
    // a word nobody said, and nothing like it, finds nothing rather than everything
    assert!(l.index.search("zzzzqqq", 10).unwrap().is_empty());
    assert!(l.index.search("  ", 10).unwrap().is_empty());
}

#[test]
fn a_word_of_the_title_counts_for_every_moment_of_its_memory() {
    let l = lake();
    let lunch = l.memory(
        "Lunch with Santiago",
        vec![
            filler(0, 120),
            said("Speaker 2", 120, "the lease runs through August"),
        ],
    );
    let other = l.memory(
        "Call about the flat",
        vec![said("Me", 0, "is the lease signed yet or not")],
    );
    let hits = l.index.search("santiago lease", 10).unwrap();
    assert_eq!(hits[0].id, lunch);
    assert!(hits[0].moment.all_words);
    assert_eq!(hits[0].moment.start_ms, 120_000);
    assert_eq!(hits[1].id, other);
    // the title alone finds the memory too, and says that it is the title
    let hits = l.index.search("santiago", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].moment.in_title);
    assert_eq!(hits[0].moment.snippet, "Lunch with [Santiago]");
}

#[test]
fn other_moments_of_a_memory_are_listed_under_its_best_one() {
    let l = lake();
    l.memory(
        "Long talk",
        vec![
            said("Me", 0, "the lease and the landlord came up first"),
            filler(10, 300),
            said("Me", 310, "then the lease again much later"),
            filler(320, 300),
        ],
    );
    let hits = l.index.search("lease landlord", 10).unwrap();
    assert_eq!(hits.len(), 1, "one entry per memory");
    assert_eq!(hits[0].moment.start_ms, 0);
    assert_eq!(hits[0].more.len(), 1, "{:?}", hits[0].more);
    assert_eq!(hits[0].more[0].start_ms, 310_000);
}

#[test]
fn a_word_being_typed_finds_the_words_that_start_with_it() {
    let l = lake();
    l.memory(
        "Idea",
        vec![said("Me", 0, "a moulded silicone gasket for the shell")],
    );
    assert_eq!(l.index.search("gask", 10).unwrap().len(), 1);
    // a finished word (a space after it) is looked up whole: nobody said
    // "gask", so the nearest spelling stands in and says so
    let hits = l.index.search("gask ", 10).unwrap();
    assert_eq!(hits[0].moment.near, ["gasket"]);
}

#[test]
fn passages_follow_the_memory() {
    let l = lake();
    let id = l.memory(
        "Lunch",
        vec![said("Me", 0, "the lease runs through August")],
    );
    let dir = std::path::PathBuf::from(l.index.dir_of(&id).unwrap().unwrap());

    // an update that brings no transcript keeps what was said, and takes the new title
    let mut m = Library::read_memory(&dir).unwrap();
    m.title = "Lunch with Santiago".into();
    l.index.upsert(&dir, &m, None).unwrap();
    assert_eq!(l.index.search("lease", 10).unwrap().len(), 1);
    assert_eq!(l.index.search("santiago", 10).unwrap().len(), 1);
    assert!(l.index.search("lunch", 10).unwrap()[0].moment.in_title);

    // reindex rebuilds it from the files
    Library::write_memory(&dir, &m).unwrap();
    l.index.rebuild(&l.lib).unwrap();
    assert_eq!(l.index.search("santiago lease", 10).unwrap().len(), 1);
    assert!(l.index.without_passages().unwrap().is_empty());

    l.index.remove(&id).unwrap();
    assert!(l.index.search("lease", 10).unwrap().is_empty());
}

#[test]
fn a_library_indexed_by_an_older_lake_gets_its_passages() {
    let l = lake();
    let id = l.memory(
        "Lunch",
        vec![said("Me", 0, "the lease runs through August")],
    );
    // what an older Lake left: the memory in the index, no passages
    let conn = rusqlite::Connection::open(l.lib.index_path()).unwrap();
    conn.execute_batch("DELETE FROM passages; DELETE FROM passage_fts; DELETE FROM passage_tri;")
        .unwrap();
    assert!(l.index.search("lease", 10).unwrap().is_empty());
    assert_eq!(l.index.without_passages().unwrap().len(), 1);
    assert_eq!(lake_core::pipeline::backfill_passages(&l.index).unwrap(), 1);
    assert_eq!(lake_core::pipeline::backfill_passages(&l.index).unwrap(), 0);
    assert_eq!(l.index.search("lease", 10).unwrap()[0].id, id);
}

#[test]
fn a_transcript_without_word_times_still_lands_near_the_word() {
    let l = lake();
    let mut seg = said("Me", 0, "");
    seg.text = "one two three four five six seven eight nine lease".into();
    seg.start_ms = 10_000;
    seg.end_ms = 20_000;
    l.memory("Old", vec![filler(0, 5), seg]);
    let hits = l.index.search("lease", 10).unwrap();
    // the segment's ten words are spread over its ten seconds
    assert_eq!(hits[0].moment.start_ms, 17_000, "{:?}", hits[0].moment);
}

#[test]
fn a_word_nobody_said_as_typed_finds_its_near_spellings() {
    let l = lake();
    let lease = l.memory(
        "Walk home",
        vec![
            filler(0, 90),
            said("Me", 90, "call Santi ago about the lease before the first"),
        ],
    );
    l.memory(
        "Other",
        vec![said("Me", 0, "nothing of the kind was said here")],
    );
    // a slip of the finger
    let hits = l.index.search("laese", 10).unwrap();
    assert_eq!(hits[0].id, lease);
    assert_eq!(hits[0].moment.near, ["lease"]);
    assert!(
        hits[0].moment.snippet.contains("[lease]"),
        "{}",
        hits[0].moment.snippet
    );
    assert!(!hits[0].moment.all_words, "a near spelling is not the word");
    // a name the recogniser split in two
    let hits = l.index.search("santiago", 10).unwrap();
    assert_eq!(hits[0].id, lease);
    assert_eq!(hits[0].moment.near, ["Santi ago"]);
    assert!(
        hits[0].moment.snippet.contains("[Santi] [ago]"),
        "{}",
        hits[0].moment.snippet
    );
    assert_eq!(hits[0].moment.start_ms, 90_000);
    // a word that was said is never looked up by its letters
    let hits = l.index.search("lease", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].moment.near.is_empty());
    assert!(hits[0].moment.all_words);
    // and letters nothing shares find nothing
    assert!(l.index.search("zzzzqqq", 10).unwrap().is_empty());
    // nor does a word that only shares a few letters with what was said
    assert!(l.index.search("restaurant", 10).unwrap().is_empty());
}

#[test]
fn near_spellings_follow_the_memory() {
    let l = lake();
    let id = l.memory("Walk", vec![said("Me", 0, "ask about the lease")]);
    l.index.rebuild(&l.lib).unwrap();
    assert_eq!(l.index.search("laese", 10).unwrap().len(), 1);
    l.index.remove(&id).unwrap();
    assert!(l.index.search("laese", 10).unwrap().is_empty());
}

#[test]
fn everyday_words_are_not_marked_beside_a_rare_one() {
    let l = lake();
    for i in 0..25 {
        l.memory(
            "Any",
            vec![said("Me", 0, &format!("the weather and the news {i}"))],
        );
    }
    l.memory("Lunch", vec![said("Me", 0, "the lease and the landlord")]);
    let hits = l.index.search("the lease", 10).unwrap();
    assert_eq!(hits[0].moment.snippet, "the [lease] and the landlord");
    // alone, an everyday word is what was asked for
    let hits = l.index.search("the", 10).unwrap();
    assert!(
        hits[0].moment.snippet.contains("[the]"),
        "{}",
        hits[0].moment.snippet
    );
    // one entry in the JSON a script reads, not two
    let json = serde_json::to_string(&hits[0]).unwrap();
    assert_eq!(json.matches("\"snippet\"").count(), 1, "{json}");
}
