//! Text as word lists compare it: lower case, without accents or
//! punctuation, one space between words and one at each end. A phrase folded
//! the same way is then found as whole words by a plain substring search.

pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push(' ');
    for c in s.chars().flat_map(char::to_lowercase) {
        match c {
            // inside a word and never a boundary: don't, don’t and dont are one word
            '\'' | '\u{2019}' | '\u{0300}'..='\u{036f}' => {}
            c if c.is_ascii_alphanumeric() => out.push(c),
            c if c.is_alphanumeric() => match plain(c) {
                Some(base) => out.push_str(base),
                None => out.push(c),
            },
            _ if !out.ends_with(' ') => out.push(' '),
            _ => {}
        }
    }
    if !out.ends_with(' ') {
        out.push(' ');
    }
    out
}

/// A Latin letter without its accent. Letters of other scripts stay as they are.
fn plain(c: char) -> Option<&'static str> {
    Some(match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => "a",
        'æ' => "ae",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
        'ď' | 'đ' | 'ð' => "d",
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
        'ĥ' | 'ħ' => "h",
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
        'ĵ' => "j",
        'ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' => "n",
        'ò'..='ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => "o",
        'œ' => "oe",
        'ŕ' | 'ŗ' | 'ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' => "s",
        'ß' => "ss",
        'ţ' | 'ť' | 'ŧ' => "t",
        'þ' => "th",
        'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
        'ŵ' => "w",
        'ý' | 'ÿ' | 'ŷ' => "y",
        'ź' | 'ż' | 'ž' => "z",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::fold;

    #[test]
    fn case_accents_and_punctuation_do_not_matter() {
        assert_eq!(
            fold("Note to self: café, déjà vu!"),
            " note to self cafe deja vu "
        );
        assert_eq!(
            fold("  Don’t   forget\nthe Árvíztűrő gép. "),
            " dont forget the arvizturo gep "
        );
        assert_eq!(fold("e\u{301}t\u{e9}"), " ete ");
        assert_eq!(fold("Straße 12, Москва"), " strasse 12 москва ");
        assert_eq!(fold("?!"), " ");
        assert_eq!(fold(""), " ");
    }
}
