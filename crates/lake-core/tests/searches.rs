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
        })
        .collect()
}

fn opened(id: &str) -> Option<Opened> {
    Some(Opened {
        id: id.into(),
        start_ms: 1000,
        end_ms: 9000,
        rank: 1,
        moment: 0,
        played: true,
    })
}

#[test]
fn a_search_and_the_result_opened_are_kept_in_order() {
    let (_tmp, lib) = library();
    assert!(searches::note(&lib, "  santiago lease ", &shown(&["a", "b"]), None).unwrap());
    assert!(searches::note(&lib, "santiago lease", &shown(&["a", "b"]), opened("b")).unwrap());

    let all = searches::list(&lib).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].query, "santiago lease");
    assert_eq!(all[0].opened, None);
    assert_eq!(all[1].opened.as_ref().unwrap().id, "b");
    assert!(all[1].opened.as_ref().unwrap().played);
    // one JSON object per line, in a file of the library
    let text = std::fs::read_to_string(lib.root.join("searches.jsonl")).unwrap();
    assert_eq!(text.lines().count(), 2);
}

#[test]
fn a_line_names_at_most_the_first_ten_results() {
    let (_tmp, lib) = library();
    let many: Vec<String> = (0..25).map(|i| format!("m{i}")).collect();
    let refs: Vec<&str> = many.iter().map(String::as_str).collect();
    searches::note(&lib, "boards", &shown(&refs), None).unwrap();
    assert_eq!(searches::list(&lib).unwrap()[0].shown.len(), 10);
}

#[test]
fn nothing_is_kept_while_remembering_is_off() {
    let (_tmp, lib) = library();
    let mut cfg = lib.config().unwrap();
    assert!(cfg.search.remember, "on unless the person says otherwise");
    cfg.search.remember = false;
    cfg.save(&lib.config_path()).unwrap();

    assert!(!searches::note(&lib, "lease", &shown(&["a"]), opened("a")).unwrap());
    assert!(searches::list(&lib).unwrap().is_empty());
    assert!(!lib.root.join("searches.jsonl").exists());
}

#[test]
fn clearing_forgets_everything() {
    let (_tmp, lib) = library();
    searches::note(&lib, "lease", &shown(&["a"]), None).unwrap();
    searches::note(&lib, "rent", &shown(&["a"]), opened("a")).unwrap();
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

    searches::note(&lib, "lease", &shown(&[&gone, "other"]), opened(&gone)).unwrap();
    searches::note(&lib, "rent", &shown(&[&gone, "other"]), opened("other")).unwrap();
    searches::note(&lib, "march", &shown(&["other"]), None).unwrap();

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
