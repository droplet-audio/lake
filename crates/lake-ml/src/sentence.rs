//! Splitting a transcript into sentences, for the router and the enricher.
/// A full stop after one of these does not end a sentence ("Dr. Halloran",
/// "z.B. morgen"). Lower case, without the final stop; train.py holds the same
/// list.
const ABBREVIATIONS: &[&str] = &[
    "mr", "mrs", "ms", "dr", "prof", "st", "mt", "jr", "sr", "vs", "lt", "col", "gen", "sgt",
    "capt", "e.g", "i.e", "bzw", "z.b", "ca", "nr", "pl", "kb",
];

/// Whether `s` ends in an abbreviation and its stop.
fn ends_in_abbreviation(s: &str) -> bool {
    let last = s.split_whitespace().next_back().unwrap_or("");
    match last.strip_suffix('.') {
        Some(stem) => ABBREVIATIONS.contains(&stem.to_lowercase().as_str()),
        None => false,
    }
}

/// Sentences of `text` as byte ranges: lines, then a split after `.`, `!` or
/// `?` followed by white space, unless the stop belongs to an abbreviation.
/// Each range is trimmed.
pub fn sentences(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut line_start = 0;
    for line in text.split_inclusive('\n') {
        let base = line_start;
        line_start += line.len();
        let mut start = 0usize;
        let mut prev: Option<char> = None;
        let mut iter = line.char_indices().peekable();
        while let Some((i, c)) = iter.next() {
            if c.is_whitespace() && matches!(prev, Some('.' | '!' | '?')) {
                // the rest of the white space
                let mut j = i + c.len_utf8();
                while let Some(&(k, d)) = iter.peek() {
                    if d.is_whitespace() {
                        iter.next();
                        j = k + d.len_utf8();
                    } else {
                        break;
                    }
                }
                prev = None;
                if j < line.len() && ends_in_abbreviation(&line[start..i]) {
                    continue;
                }
                push_trimmed(&mut out, line, base, start, i);
                start = j;
                continue;
            }
            prev = Some(c);
        }
        push_trimmed(&mut out, line, base, start, line.len());
    }
    out
}

fn push_trimmed(out: &mut Vec<(usize, usize)>, line: &str, base: usize, a: usize, b: usize) {
    let s = &line[a..b];
    let lead = s.len() - s.trim_start().len();
    let t = s.trim();
    if !t.is_empty() {
        out.push((base + a + lead, base + a + lead + t.len()));
    }
}
