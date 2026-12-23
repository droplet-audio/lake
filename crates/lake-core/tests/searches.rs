//! Past searches are kept in the library, can be switched off and cleared,
//! and a deleted memory leaves them.
use lake_core::index::Index;
use lake_core::memory::{Memory, Source};
use lake_core::searches::{self, Opened, Shown};
use lake_core::Library;

fn library() -> (tempfile::TempDir, Library) {
    let tmp = tempfile::tempdir().unwrap();
    let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
    (tmp, lib)
}

fn shown(ids: &[&str]) -> Vec<Shown> {
    ids.iter()
        .map(|id| Shown {
            id: id.to_string(),
            start_ms: 1000,
            end_ms: 9000,
            in_title: false,
        })
        .collect()
}

fn opened(id: &str) -> Opened {
    Opened {
        at: "2026-12-22T10:00:05Z".into(),
        id: id.into(),
        start_ms: 1000,
        end_ms: 9000,
        rank: 1,
        moment: 0,
        played: true,
    }
}

const T1: &str = "2026-12-22T10:00:00Z";
const T2: &str = "2026-12-22T10:01:00Z";
const T3: &str = "2026-12-22T10:02:00Z";

#[test]
fn a_search_is_one_line_however_many_results_are_opened() {
    let (_tmp, lib) = library();
    assert!(searches::note(&lib, T1, "march", &shown(&["a"]), &[], true, None).unwrap());
    // the same search, noted again as results are opened, replaces its line
    assert!(searches::note(
        &lib,
        T2,
        "  santiago lease ",
        &shown(&["a", "b"]),
        &[opened("a")],
        false,
        None,
    )
    .unwrap());
    assert!(searches::note(
        &lib,
        T2,
        "santiago lease",
        &shown(&["a", "b"]),
        &[opened("a"), opened("b")],
        false,
        None,
    )
    .unwrap());

    let all = searches::list(&lib).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].query, "march");
    assert!(all[0].opened.is_empty());
    assert!(all[0].by_words);
    assert_eq!(all[1].query, "santiago lease");
    assert_eq!(all[1].lake, lake_core::LAKE_VERSION);
    assert_eq!(
        all[1]
            .opened
            .iter()
            .map(|o| o.id.as_str())
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert!(all[1].opened[1].played);
    // one JSON object per line, in a file of the library
    let text = std::fs::read_to_string(lib.root.join("searches.jsonl")).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(!text.lines().nth(1).unwrap().contains("by_words"));
    assert!(!text.contains("in_title"));
    assert!(!text.contains("since"));
    // a search kept to a period says so
    searches::note(
        &lib,
        T3,
        "rent",
        &shown(&["a"]),
        &[],
        false,
        Some("2026-12-15T08:00:00Z"),
    )
    .unwrap();
    assert_eq!(
        searches::list(&lib).unwrap()[2].since.as_deref(),
        Some("2026-12-15T08:00:00Z")
    );
}

#[test]
fn a_line_names_at_most_the_first_ten_results() {
    let (_tmp, lib) = library();
    let many: Vec<String> = (0..25).map(|i| format!("m{i}")).collect();
    let refs: Vec<&str> = many.iter().map(String::as_str).collect();
    searches::note(&lib, T1, "boards", &shown(&refs), &[], false, None).unwrap();
    assert_eq!(searches::list(&lib).unwrap()[0].shown.len(), 10);
}

#[test]
fn nothing_is_kept_while_remembering_is_off() {
    let (_tmp, lib) = library();
    let mut cfg = lib.config().unwrap();
    assert!(cfg.search.remember, "on unless the person says otherwise");
    cfg.search.remember = false;
    cfg.save(&lib.config_path()).unwrap();

    assert!(!searches::note(
        &lib,
        T1,
        "lease",
        &shown(&["a"]),
        &[opened("a")],
        false,
        None
    )
    .unwrap());
    assert!(searches::list(&lib).unwrap().is_empty());
    assert!(!lib.root.join("searches.jsonl").exists());
}

#[test]
fn clearing_forgets_everything() {
    let (_tmp, lib) = library();
    searches::note(&lib, T1, "lease", &shown(&["a"]), &[], false, None).unwrap();
    searches::note(
        &lib,
        T2,
        "rent",
        &shown(&["a"]),
        &[opened("a")],
        false,
        None,
    )
    .unwrap();
    assert_eq!(searches::clear(&lib).unwrap(), 2);
    assert!(searches::list(&lib).unwrap().is_empty());
    assert!(!lib.root.join("searches.jsonl").exists());
    assert_eq!(searches::clear(&lib).unwrap(), 0);
}

#[test]
fn a_deleted_memory_leaves_the_history() {
    let (_tmp, lib) = library();
    let index = Index::open(&lib).unwrap();
    let id = ulid::Ulid::generate().to_string();
    let mut m = Memory::new(id.clone(), Source::default());
    m.title = "Lunch".into();
    let dir = lib.new_memory_dir(&id).unwrap();
    Library::write_memory(&dir, &m).unwrap();
    index.upsert(&dir, &m, None).unwrap();
    let gone = id;

    searches::note(
        &lib,
        T1,
        "lease",
        &shown(&[&gone, "other"]),
        &[opened(&gone)],
        false,
        None,
    )
    .unwrap();
    searches::note(
        &lib,
        T2,
        "rent",
        &shown(&[&gone, "other"]),
        &[opened(&gone), opened("other")],
        false,
        None,
    )
    .unwrap();
    searches::note(&lib, T3, "march", &shown(&["other"]), &[], false, None).unwrap();

    lake_core::edit::delete(&lib, &index, &gone).unwrap();

    let left = searches::list(&lib).unwrap();
    assert_eq!(
        left.iter().map(|e| e.query.as_str()).collect::<Vec<_>>(),
        ["rent", "march"]
    );
    assert!(left.iter().all(|e| e.shown.iter().all(|s| s.id != gone)));
    assert!(!std::fs::read_to_string(lib.root.join("searches.jsonl"))
        .unwrap()
        .contains(&gone));
}
