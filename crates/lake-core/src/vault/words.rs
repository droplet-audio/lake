//! A library key written as 24 words a person can copy onto paper: the 32
//! bytes cut into 24 groups of 11 bits, each naming one of the 2048 words of
//! the BIP-39 English list, the last 8 bits being a checksum (the first byte
//! of the SHA-256 of the 32 bytes). It is BIP-39's encoding and nothing else
//! of BIP-39: the words are the key, no seed is derived from them.
use age::secrecy::zeroize::Zeroizing;
use sha2::{Digest, Sha256};

/// The BIP-39 English word list (MIT), one word per line, sorted.
const ENGLISH: &str = include_str!("english.txt");
pub const COUNT: usize = 24;
const BITS: usize = 11;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum WordsError {
    #[error("a recovery key is {COUNT} words, and this has {0}")]
    Count(usize),
    #[error("word {at} (\"{word}\") is not one a recovery key can hold")]
    Unknown { at: usize, word: String },
    #[error("these words do not fit together: one of them is wrong or out of place")]
    Checksum,
}

fn list() -> Vec<&'static str> {
    ENGLISH.lines().collect()
}

/// The 24 words for 32 bytes, separated by spaces.
pub fn encode(bytes: &[u8; 32]) -> Zeroizing<String> {
    let list = list();
    let mut all = Zeroizing::new([0u8; 33]);
    all[..32].copy_from_slice(bytes);
    all[32] = Sha256::digest(bytes)[0];
    let mut out = Zeroizing::new(String::with_capacity(COUNT * 9));
    for n in 0..COUNT {
        let mut index = 0usize;
        for bit in n * BITS..(n + 1) * BITS {
            index = (index << 1) | ((all[bit / 8] >> (7 - bit % 8)) & 1) as usize;
        }
        if n > 0 {
            out.push(' ');
        }
        out.push_str(list[index]);
    }
    out
}

/// The 32 bytes behind 24 words. Capitals, line breaks, commas and the
/// numbers of a numbered list are ignored, so the words can be typed back
/// the way they were written down.
pub fn decode(text: &str) -> Result<Zeroizing<[u8; 32]>, WordsError> {
    let list = list();
    let lower = Zeroizing::new(text.to_lowercase());
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| !w.is_empty())
        .collect();
    if words.len() != COUNT {
        return Err(WordsError::Count(words.len()));
    }
    let mut all = Zeroizing::new([0u8; 33]);
    for (n, word) in words.iter().enumerate() {
        let index = list.binary_search(word).map_err(|_| WordsError::Unknown {
            at: n + 1,
            word: word.to_string(),
        })?;
        for b in 0..BITS {
            if (index >> (BITS - 1 - b)) & 1 == 1 {
                let bit = n * BITS + b;
                all[bit / 8] |= 1 << (7 - bit % 8);
            }
        }
    }
    let mut bytes = Zeroizing::new([0u8; 32]);
    bytes.copy_from_slice(&all[..32]);
    if Sha256::digest(&bytes[..])[0] != all[32] {
        return Err(WordsError::Checksum);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex32: &str) -> [u8; 32] {
        hex::decode(hex32).unwrap().try_into().unwrap()
    }

    /// The 256-bit English test vectors of BIP-39's reference implementation
    /// (github.com/trezor/python-mnemonic, vectors.json).
    const VECTORS: &[(&str, &str)] = &[
        (
            "0000000000000000000000000000000000000000000000000000000000000000",
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art",
        ),
        (
            "7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f7f",
            "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title",
        ),
        (
            "8080808080808080808080808080808080808080808080808080808080808080",
            "letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor acoustic bless",
        ),
        (
            "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo vote",
        ),
        (
            "68a79eaca2324873eacc50cb9c6eca8cc68ea5d936f98787c60c7ebc74e6ce7c",
            "hamster diagram private dutch cause delay private meat slide toddler razor book happy fancy gospel tennis maple dilemma loan word shrug inflict delay length",
        ),
        (
            "f585c11aec520db57dd353c69554b21a89b20fb0650966fa0a9d6f74fd989d8f",
            "void come effort suffer camp survey warrior heavy shoot primary clutch crush open amazing screen patrol group space point ten exist slush involve unfold",
        ),
    ];

    #[test]
    fn the_word_list_is_the_bip39_english_one() {
        let list = list();
        assert_eq!(list.len(), 2048);
        assert!(list.windows(2).all(|w| w[0] < w[1]), "sorted, no repeats");
        assert_eq!(
            crate::library::sha256_bytes(ENGLISH.as_bytes()),
            "2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda"
        );
    }

    #[test]
    fn bytes_become_the_words_bip39_gives_them_and_come_back() {
        for (hex32, words) in VECTORS {
            let b = bytes(hex32);
            assert_eq!(encode(&b).as_str(), *words);
            assert_eq!(*decode(words).unwrap(), b);
        }
    }

    #[test]
    fn words_can_be_typed_back_the_way_they_were_written_down() {
        let (hex32, words) = VECTORS[4];
        let numbered: String = words
            .split(' ')
            .enumerate()
            .map(|(n, w)| format!("{}. {}\n", n + 1, w.to_uppercase()))
            .collect();
        assert_eq!(*decode(&numbered).unwrap(), bytes(hex32));
        assert_eq!(*decode(&words.replace(' ', ",  ")).unwrap(), bytes(hex32));
    }

    #[test]
    fn a_wrong_word_is_caught() {
        let words = VECTORS[4].1;
        // a word of the list in the wrong place: only the checksum can tell
        // (it catches 255 of 256 such slips; this one is among them)
        assert_eq!(
            decode(&words.replacen("diagram", "zoo", 1)).unwrap_err(),
            WordsError::Checksum
        );
        // two words swapped
        assert_eq!(
            decode(&words.replacen("hamster diagram", "diagram hamster", 1)).unwrap_err(),
            WordsError::Checksum
        );
        assert_eq!(
            decode(&words.replacen("diagram", "diagrem", 1)).unwrap_err(),
            WordsError::Unknown {
                at: 2,
                word: "diagrem".into()
            }
        );
        let short = words.rsplit_once(' ').unwrap().0;
        assert_eq!(decode(short).unwrap_err(), WordsError::Count(23));
        assert_eq!(decode("").unwrap_err(), WordsError::Count(0));
    }
}
