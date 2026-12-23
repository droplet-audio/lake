//! `memory.md`: the human-readable note, also the base of every export.
use crate::memory::{Consent, Memory};
use crate::transcript::{duration_text, hms, Transcript};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    /// Plain Markdown with a relative link to the audio.
    Markdown,
    /// Obsidian: wikilink embed for the audio.
    Obsidian,
}

fn yaml_str(s: &str) -> String {
    let needs = s.is_empty()
        || s.contains(|c: char| ":#[]{}&*!|>'\"%@`,".contains(c))
        || s.starts_with(' ')
        || s.ends_with(' ');
    if needs {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        s.to_string()
    }
}

fn yaml_list(items: &[String]) -> String {
    if items.is_empty() {
        return "[]".into();
    }
    format!(
        "[{}]",
        items
            .iter()
            .map(|s| yaml_str(s))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// The line in the transcript where the Droplet's button was pressed.
fn press_line(press_ms: u32) -> String {
    format!("`{}` _Button pressed_\n\n", hms(press_ms as u64))
}

/// Render the note. `audio` is the file name to reference (already placed
/// where the note expects it), or None for no audio line.
pub fn render(m: &Memory, t: Option<&Transcript>, audio: Option<&str>, flavor: Flavor) -> String {
    let mut out = String::new();
    out.push_str("---\n");
    out.push_str(&format!("lake_id: {}\n", m.id));
    out.push_str(&format!("title: {}\n", yaml_str(&m.title)));
    out.push_str(&format!("date: {}\n", m.when()));
    if m.start_estimated {
        out.push_str("date_estimated: true\n");
    }
    out.push_str(&format!("duration: {}\n", duration_text(m.duration_ms)));
    if let Some(press) = m.pressed_at() {
        out.push_str(&format!(
            "button_pressed: {}\n",
            duration_text(press as u64)
        ));
    }
    out.push_str(&format!("labels: {}\n", yaml_list(&m.labels)));
    let mut tags = vec!["lake".to_string()];
    for t in &m.tags {
        if !tags.contains(t) {
            tags.push(t.clone());
        }
    }
    out.push_str(&format!("tags: {}\n", yaml_list(&tags)));
    out.push_str(&format!("people: {}\n", yaml_list(&m.people)));
    if let Some(l) = &m.language {
        out.push_str(&format!("language: {}\n", yaml_str(l)));
    }
    out.push_str(&format!(
        "source: {}\n",
        yaml_str(&match (&m.source.kind[..], &m.source.original_name) {
            ("file", Some(n)) => format!("file: {n}"),
            ("droplet", _) => format!(
                "droplet {}",
                m.source.device_serial.clone().unwrap_or_default()
            ),
            (k, _) => k.to_string(),
        })
    ));
    out.push_str(&format!(
        "consent: {}\n",
        match m.consent {
            Consent::Unknown => "unknown",
            Consent::Announced => "announced",
            Consent::OneParty => "one-party",
        }
    ));
    if let Some(a) = audio {
        out.push_str(&format!("audio: {}\n", yaml_str(a)));
    }
    for (k, v) in &m.extra {
        let vs = match v {
            serde_json::Value::String(s) => yaml_str(s),
            other => yaml_str(&other.to_string()),
        };
        out.push_str(&format!("{k}: {vs}\n"));
    }
    out.push_str("---\n\n");
    out.push_str(&format!(
        "# {}\n\n",
        if m.title.is_empty() {
            "Untitled memory"
        } else {
            &m.title
        }
    ));
    if let Some(a) = audio {
        match flavor {
            Flavor::Obsidian => out.push_str(&format!("![[{a}]]\n\n")),
            Flavor::Markdown => out.push_str(&format!("[Audio]({})\n\n", a.replace(' ', "%20"))),
        }
    }
    if let Some(s) = &m.summary {
        if !s.trim().is_empty() {
            out.push_str(&format!("{}\n\n", s.trim()));
        }
    }
    let todos = m.todos();
    if !todos.is_empty() {
        out.push_str("## Actions\n\n");
        for a in todos {
            let tick = if m.is_done(a) { 'x' } else { ' ' };
            out.push_str(&format!("- [{tick}] {a}\n"));
        }
        out.push('\n');
    }
    out.push_str("## Transcript\n\n");
    match t {
        Some(t) if !t.segments.is_empty() => {
            let mut last_speaker: Option<&str> = None;
            // the press goes before the first thing said after it
            let mut press = m.pressed_at();
            for seg in &t.segments {
                let text = seg.text.trim();
                if text.is_empty() {
                    continue;
                }
                if press.is_some_and(|p| seg.start_ms >= p) {
                    out.push_str(&press_line(press.take().unwrap()));
                }
                let stamp = hms(seg.start_ms as u64);
                match seg.speaker.as_deref() {
                    Some(sp) if last_speaker != Some(sp) => {
                        out.push_str(&format!("**{sp}** `{stamp}` {text}\n\n"));
                        last_speaker = Some(sp);
                    }
                    _ => out.push_str(&format!("`{stamp}` {text}\n\n")),
                }
            }
            if let Some(p) = press {
                out.push_str(&press_line(p));
            }
        }
        _ => out.push_str("_No speech was recognised._\n"),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Source;
    use crate::transcript::Segment;

    fn said(start_ms: u32, text: &str) -> Segment {
        Segment {
            start_ms,
            end_ms: start_ms + 4_000,
            text: text.into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_note_says_where_the_button_was_pressed() {
        let mut m = Memory::new("01".into(), Source::default());
        m.duration_ms = 45_000;
        let mut t = Transcript::new("fake", "fake-model");
        t.segments = vec![
            said(2_000, "So that is how we got the dog."),
            said(31_000, "Tell it again from the start."),
        ];
        // a file: nothing about a button
        let plain = render(&m, Some(&t), None, Flavor::Markdown);
        assert!(!plain.contains("button_pressed") && !plain.contains("Button pressed"));
        // a recording: the press sits between what was kept and what came after
        m.source.press_ms = Some(29_200);
        let note = render(&m, Some(&t), None, Flavor::Markdown);
        assert!(note.contains("\nbutton_pressed: 0:29\n"));
        let body = &note[note.find("## Transcript").unwrap()..];
        assert_eq!(
            body,
            "## Transcript\n\n`00:00:02` So that is how we got the dog.\n\n\
             `00:00:29` _Button pressed_\n\n`00:00:31` Tell it again from the start.\n\n"
        );
        // a look-back save: everything was said before the press
        m.source.press_ms = Some(44_200);
        let note = render(&m, Some(&t), None, Flavor::Markdown);
        assert!(note.ends_with(
            "`00:00:31` Tell it again from the start.\n\n`00:00:44` _Button pressed_\n\n"
        ));
        // a stamp past the end of the recording is not shown
        m.source.press_ms = Some(60_000);
        let note = render(&m, Some(&t), None, Flavor::Markdown);
        assert!(!note.contains("button_pressed") && !note.contains("Button pressed"));
    }
}
