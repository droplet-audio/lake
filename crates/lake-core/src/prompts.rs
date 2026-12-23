//! My prompts: texts the person keeps to start a rule's prompt from, one
//! Markdown file each in `<library>/prompts/`. A rule copies a prompt in;
//! changing the file later changes no rule.
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::Serialize;

use crate::Library;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Prompt {
    pub name: String,
    pub text: String,
}

pub fn dir(lib: &Library) -> PathBuf {
    lib.root.join("prompts")
}

/// The file of a prompt. A name is what the person reads, so nearly
/// anything goes, except what would leave the folder or hide the file.
fn file(lib: &Library, name: &str) -> Result<PathBuf> {
    let name = name.trim();
    let bad = name.is_empty()
        || name.len() > 80
        || name.starts_with('.')
        || name.contains(['/', '\\', ':', '\0'])
        || name.chars().any(char::is_control);
    anyhow::ensure!(
        !bad,
        "a prompt's name is up to 80 characters, without / \\ or : and not starting with a dot"
    );
    Ok(dir(lib).join(format!("{name}.md")))
}

/// Every saved prompt, by name.
pub fn list(lib: &Library) -> Result<Vec<Prompt>> {
    let mut all = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir(lib)) else {
        return Ok(all);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_stem().and_then(|s| s.to_str());
        let (Some(name), true) = (name, path.extension().is_some_and(|e| e == "md")) else {
            continue;
        };
        if let Ok(text) = std::fs::read_to_string(&path) {
            all.push(Prompt {
                name: name.to_string(),
                text,
            });
        }
    }
    all.sort_by_key(|p| p.name.to_lowercase());
    Ok(all)
}

pub fn show(lib: &Library, name: &str) -> Result<Prompt> {
    let path = file(lib, name)?;
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("there is no prompt named {}", name.trim()))?;
    Ok(Prompt {
        name: name.trim().to_string(),
        text,
    })
}

/// Keep a prompt under a name, in place of the one that had it.
pub fn save(lib: &Library, name: &str, text: &str) -> Result<Prompt> {
    anyhow::ensure!(!text.trim().is_empty(), "the prompt is empty");
    let path = file(lib, name)?;
    std::fs::create_dir_all(dir(lib))?;
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    show(lib, name)
}

pub fn remove(lib: &Library, name: &str) -> Result<()> {
    let path = file(lib, name)?;
    std::fs::remove_file(&path).with_context(|| format!("there is no prompt named {}", name.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_are_kept_by_name_as_files_and_stay_in_their_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::open_or_create(tmp.path().join("Lake")).unwrap();
        assert_eq!(list(&lib).unwrap(), []);
        save(&lib, " Deal hunt ", "Find the best deals.\n").unwrap();
        save(&lib, "apartment search", "Find flats.").unwrap();
        save(&lib, "Deal hunt", "Find the three best deals.").unwrap();
        let names: Vec<String> = list(&lib).unwrap().into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["apartment search", "Deal hunt"]);
        assert_eq!(
            show(&lib, "Deal hunt").unwrap().text,
            "Find the three best deals."
        );
        assert!(dir(&lib).join("Deal hunt.md").is_file());
        for name in ["../lake", "a/b", ".hidden", " ", "c:\\x"] {
            assert!(save(&lib, name, "x").is_err(), "{name}");
        }
        assert!(save(&lib, "Empty", " \n").is_err());
        remove(&lib, "Deal hunt").unwrap();
        assert!(show(&lib, "Deal hunt").is_err() && remove(&lib, "Deal hunt").is_err());
    }
}
