//! The key of a protected library and the files locked with it. The format is
//! docs/VAULT.md; nothing here touches a library that has no `vault.json`.
//!
//! A library has one key pair. The public half ([`Lock`]) can only lock, the
//! secret half ([`Key`]) opens. Every locked file is an age file
//! (<https://age-encryption.org/v1>) for that one key, so the `age` tool opens
//! it too. The secret half is kept nowhere bare: each way in (`vault.json`)
//! holds its own locked copy, and the 24 recovery words are the key itself.
use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::str::FromStr;

use age::secrecy::zeroize::Zeroizing;
use serde::{Deserialize, Serialize};

pub mod kept;
pub mod open;
pub mod pass;
pub mod switch;
mod words;
/// What a passphrase and the recovery words are handed around in: wiped
/// from memory when dropped, and not printed by accident.
pub use age::secrecy::{ExposeSecret, SecretString};
pub use words::WordsError;

pub const VAULT_FILE: &str = "vault.json";
/// The version of `vault.json` this Lake writes and the newest it reads.
pub const VAULT_VERSION: u32 = 1;
/// How every locked file begins: the first line of the age format.
pub const SEALED_START: &[u8] = b"age-encryption.org/v1\n";
/// A locked file as its reader hands it out: any place in it can be jumped
/// to without unlocking what comes before.
pub type Opened<R> = age::stream::StreamReader<R>;
/// A file being locked. Nothing is whole until [`finish`](age::stream::StreamWriter::finish)
/// has been called.
pub type Sealing<W> = age::stream::StreamWriter<W>;

/// The prefix of a post-quantum age identity, which is what a [`Key`] is.
const IDENTITY_PREFIX: &str = "age-secret-key-pq-";
/// How hard a passphrase is made to guess: scrypt with N = 2^18, the `age`
/// tool's own setting (about a second and 256 MB per try).
pub const PASSPHRASE_WORK: u8 = 18;

/// Fewer characters than this is not taken as a new passphrase.
pub const SHORTEST_PASSPHRASE: usize = 8;
/// How many of the 24 recovery words are asked back before anything is locked.
pub const WORDS_ASKED_BACK: usize = 3;

/// Which of the `of` recovery words are asked back: a few, at places nobody
/// can know beforehand, in order (counted from 0).
pub fn asked_back(of: usize) -> Vec<usize> {
    use std::hash::{BuildHasher, Hasher};
    let mut places: Vec<usize> = Vec::new();
    while places.len() < WORDS_ASKED_BACK.min(of) {
        // the system's random numbers, by way of the standard library
        let n = std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish() as usize
            % of;
        if !places.contains(&n) {
            places.push(n);
        }
    }
    places.sort();
    places
}
/// Gives the protected library at `root` another passphrase in place of the
/// one it has. `key` proves the caller has the library open (by the old
/// passphrase, the recovery words or a fingerprint: that is the caller's to
/// ask). Only `vault.json` is written: the key, the 24 recovery words and
/// every locked file stay as they are. `work` is how hard the passphrase is
/// made to guess ([`PASSPHRASE_WORK`]).
pub fn change_passphrase(
    root: &Path,
    key: &Key,
    passphrase: SecretString,
    work: u8,
) -> Result<(), VaultError> {
    let mut vault = Vault::load(root)?.ok_or(VaultError::NotProtected)?;
    if vault.state.is_some() {
        return Err(VaultError::Unfinished);
    }
    if passphrase.expose_secret().chars().count() < SHORTEST_PASSPHRASE {
        return Err(VaultError::ShortPassphrase);
    }
    vault.set_passphrase_at(key, passphrase, work)?;
    vault.save(root)
}

/// The most work a `vault.json` may ask of this computer before a passphrase
/// is even checked (N = 2^22, about 16 times [`PASSPHRASE_WORK`]).
const PASSPHRASE_WORK_MOST: u8 = 22;

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("that passphrase does not open this library")]
    WrongPassphrase,
    #[error("{0}")]
    Words(#[from] WordsError),
    #[error("this is the key of another library, not of this one")]
    AnotherLibrary,
    #[error("this library has no passphrase to open it with")]
    NoPassphrase,
    #[error("a passphrase cannot be empty")]
    EmptyPassphrase,
    #[error("a passphrase needs at least {SHORTEST_PASSPHRASE} characters")]
    ShortPassphrase,
    #[error("protecting this library, or unprotecting it, was started and not finished")]
    Unfinished,
    #[error("the file is not locked with this library's key, or it is damaged")]
    CannotOpen,
    #[error("this library is locked")]
    Locked,
    #[error("this library is not a protected one")]
    NotProtected,
    #[error(
        "{VAULT_FILE} was written by a newer Lake (version {0}); update Lake to open this library"
    )]
    Newer(u32),
    #[error("{VAULT_FILE} cannot be read: {0}")]
    Damaged(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Whether a file that begins with `start` is a locked one.
pub fn is_sealed(start: &[u8]) -> bool {
    start.starts_with(SEALED_START)
}

/// The public half of a library's key: it locks, and cannot open.
#[derive(Clone, PartialEq, Eq)]
pub struct Lock(age::pq::Recipient);

impl Lock {
    /// Locks `plain` in memory.
    pub fn seal(&self, plain: &[u8]) -> Result<Vec<u8>, VaultError> {
        let mut out = Vec::with_capacity(plain.len() + 2048);
        let mut w = self.sealing(&mut out)?;
        w.write_all(plain)?;
        w.finish()?;
        Ok(out)
    }

    /// Locks what is written to the answer into `out`, 64 KiB at a time, so a
    /// recording never has to be in memory whole.
    pub fn sealing<W: Write>(&self, out: W) -> Result<Sealing<W>, VaultError> {
        let to = std::iter::once(&self.0 as &dyn age::Recipient);
        let encryptor = age::Encryptor::with_recipients(to)
            .map_err(|e| VaultError::Io(std::io::Error::other(e)))?;
        Ok(encryptor.wrap_output(out)?)
    }
}

impl std::fmt::Display for Lock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::fmt::Debug for Lock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for Lock {
    type Err = VaultError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        age::pq::Recipient::from_str(s)
            .map(Lock)
            .map_err(|e| VaultError::Damaged(format!("its lock is not a key ({e})")))
    }
}

/// The secret half of a library's key. It is wiped from memory when dropped.
#[derive(Clone)]
pub struct Key(age::pq::Identity);

impl Key {
    /// A new key, from the system's random numbers.
    pub fn generate() -> Key {
        Key(age::pq::Identity::generate())
    }

    pub fn lock(&self) -> Lock {
        Lock(self.0.to_public())
    }

    /// The key as 24 words to write on paper ([`words`](self::words)).
    pub fn recovery_words(&self) -> SecretString {
        let text = self.0.to_string();
        let (_, bytes) = bech32::decode(text.expose_secret()).expect("age wrote it");
        let bytes = Zeroizing::new(bytes);
        let bytes: &[u8; 32] = bytes[..].try_into().expect("an identity is 32 bytes");
        SecretString::from(words::encode(bytes).as_str())
    }

    /// The key the 24 words stand for. Whether it is a given library's is for
    /// [`Vault::unlock_with_recovery_words`] to say.
    pub fn from_recovery_words(text: &str) -> Result<Key, VaultError> {
        let bytes = words::decode(text)?;
        let hrp = bech32::Hrp::parse(IDENTITY_PREFIX).expect("a valid prefix");
        let identity = Zeroizing::new(
            bech32::encode_upper::<bech32::Bech32>(hrp, &bytes[..]).expect("short enough"),
        );
        age::pq::Identity::from_str(&identity)
            .map(Key)
            .map_err(|e| VaultError::Damaged(format!("the words do not make a key ({e})")))
    }

    /// The key as the line the `age` tool reads from an identity file
    /// (`AGE-SECRET-KEY-PQ-1…`), for opening a library's files without Lake.
    pub fn age_identity(&self) -> SecretString {
        self.0.to_string()
    }

    /// 32 bytes made from the key for one purpose, such as locking the index
    /// (HKDF-SHA256, no salt, `purpose` as the info). The same key and
    /// purpose always give the same bytes, and they say nothing about the key
    /// or about the bytes of another purpose.
    pub fn derived(&self, purpose: &str) -> Zeroizing<[u8; 32]> {
        let text = self.0.to_string();
        let (_, bytes) = bech32::decode(text.expose_secret()).expect("age wrote it");
        let bytes = Zeroizing::new(bytes);
        let mut out = Zeroizing::new([0u8; 32]);
        hkdf::Hkdf::<sha2::Sha256>::new(None, &bytes)
            .expand(purpose.as_bytes(), &mut out[..])
            .expect("32 bytes is a length HKDF gives");
        out
    }

    /// Opens what [`Lock::seal`] locked.
    pub fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, VaultError> {
        let mut out = Vec::with_capacity(sealed.len());
        self.opened(sealed)?
            .read_to_end(&mut out)
            .map_err(|_| VaultError::CannotOpen)?;
        Ok(out)
    }

    /// A reader of the plain bytes of a locked file. When `sealed` can seek,
    /// so can the answer, and a jump costs one 64 KiB piece.
    pub fn opened<R: BufRead>(&self, sealed: R) -> Result<Opened<R>, VaultError> {
        age::Decryptor::new_buffered(sealed)
            .and_then(|d| d.decrypt(std::iter::once(&self.0 as &dyn age::Identity)))
            .map_err(|e| match e {
                age::DecryptError::Io(e) => VaultError::Io(e),
                _ => VaultError::CannotOpen,
            })
    }
}

/// One way to get at the key. A kind this Lake does not know is kept as it is
/// when the file is written again.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WayIn {
    pub kind: String,
    /// When it was set, RFC 3339.
    pub added: String,
    /// `passphrase`: the key as an age file locked with the passphrase,
    /// in age's text form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(flatten)]
    pub more: BTreeMap<String, serde_json::Value>,
}

pub const PASSPHRASE: &str = "passphrase";

/// `<library>/vault.json`: which key a protected library is locked with and
/// the ways in. Nothing in it is secret.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Vault {
    /// [`VAULT_VERSION`].
    pub vault: u32,
    /// A name for this key that never changes, so a key store can file it.
    pub id: String,
    /// The public half of the key.
    pub lock: String,
    /// When the key was made, RFC 3339.
    pub made: String,
    #[serde(default)]
    pub ways_in: Vec<WayIn>,
    /// Absent once every file is locked. [`switch::TURNING_ON`] or
    /// [`switch::TURNING_OFF`] while the library is on its way from plain to
    /// protected or back, and holds files of both kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(flatten)]
    pub more: BTreeMap<String, serde_json::Value>,
}

impl Vault {
    /// The description of a library locked with `key`, with no way in yet
    /// but the recovery words.
    pub fn new(key: &Key) -> Vault {
        Vault {
            vault: VAULT_VERSION,
            id: ulid::Ulid::generate().to_string(),
            lock: key.lock().to_string(),
            made: crate::now_rfc3339(),
            ways_in: Vec::new(),
            state: None,
            more: BTreeMap::new(),
        }
    }

    /// `None` for a library that is not protected.
    pub fn load(root: &Path) -> Result<Option<Vault>, VaultError> {
        let text = match std::fs::read_to_string(root.join(VAULT_FILE)) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        #[derive(Deserialize)]
        struct Version {
            vault: u32,
        }
        let v: Version =
            serde_json::from_str(&text).map_err(|e| VaultError::Damaged(e.to_string()))?;
        if v.vault > VAULT_VERSION {
            return Err(VaultError::Newer(v.vault));
        }
        let vault: Vault =
            serde_json::from_str(&text).map_err(|e| VaultError::Damaged(e.to_string()))?;
        vault.lock()?;
        Ok(Some(vault))
    }

    pub fn save(&self, root: &Path) -> Result<(), VaultError> {
        let text = serde_json::to_string_pretty(self).expect("plain data");
        crate::library::write_atomic(&root.join(VAULT_FILE), text.as_bytes())
            .map_err(|e| VaultError::Io(std::io::Error::other(e)))
    }

    pub fn lock(&self) -> Result<Lock, VaultError> {
        self.lock.parse()
    }

    /// Whether `key` is this library's.
    fn check(&self, key: &Key) -> Result<(), VaultError> {
        if key.lock() == self.lock()? {
            Ok(())
        } else {
            Err(VaultError::AnotherLibrary)
        }
    }

    /// Sets the passphrase that opens this library, in place of the one
    /// before. `key` proves the caller has the library open.
    pub fn set_passphrase(
        &mut self,
        key: &Key,
        passphrase: SecretString,
    ) -> Result<(), VaultError> {
        self.set_passphrase_at(key, passphrase, PASSPHRASE_WORK)
    }

    /// [`set_passphrase`](Self::set_passphrase) with the work a guess costs
    /// given as scrypt's log2(N). Lake uses [`PASSPHRASE_WORK`]; tests use
    /// less, to be quick.
    pub fn set_passphrase_at(
        &mut self,
        key: &Key,
        passphrase: SecretString,
        work: u8,
    ) -> Result<(), VaultError> {
        self.check(key)?;
        if passphrase.expose_secret().is_empty() {
            return Err(VaultError::EmptyPassphrase);
        }
        let mut to = age::scrypt::Recipient::new(passphrase);
        to.set_work_factor(work);
        let encryptor =
            age::Encryptor::with_recipients(std::iter::once(&to as &dyn age::Recipient))
                .map_err(|e| VaultError::Io(std::io::Error::other(e)))?;
        let armor =
            age::armor::ArmoredWriter::wrap_output(Vec::new(), age::armor::Format::AsciiArmor)?;
        let mut w = encryptor.wrap_output(armor)?;
        w.write_all(key.age_identity().expose_secret().as_bytes())?;
        let text = String::from_utf8(w.finish()?.finish()?).expect("armor is ASCII");
        self.ways_in.retain(|w| w.kind != PASSPHRASE);
        self.ways_in.push(WayIn {
            kind: PASSPHRASE.into(),
            added: crate::now_rfc3339(),
            key: Some(text),
            more: BTreeMap::new(),
        });
        Ok(())
    }

    pub fn has_passphrase(&self) -> bool {
        self.ways_in.iter().any(|w| w.kind == PASSPHRASE)
    }

    pub fn unlock_with_passphrase(&self, passphrase: SecretString) -> Result<Key, VaultError> {
        let sealed = self
            .ways_in
            .iter()
            .find(|w| w.kind == PASSPHRASE)
            .and_then(|w| w.key.as_deref())
            .ok_or(VaultError::NoPassphrase)?;
        let mut with = age::scrypt::Identity::new(passphrase);
        with.set_max_work_factor(PASSPHRASE_WORK_MOST);
        let damaged = |what: &str| VaultError::Damaged(format!("its passphrase entry {what}"));
        let mut identity = Zeroizing::new(String::new());
        age::Decryptor::new_buffered(age::armor::ArmoredReader::new(sealed.as_bytes()))
            .map_err(|_| damaged("is not an age file"))?
            .decrypt(std::iter::once(&with as &dyn age::Identity))
            .map_err(|e| match e {
                age::DecryptError::DecryptionFailed
                | age::DecryptError::KeyDecryptionFailed
                | age::DecryptError::NoMatchingKeys => VaultError::WrongPassphrase,
                age::DecryptError::ExcessiveWork { .. } => damaged("asks for too much work"),
                _ => damaged("cannot be read"),
            })?
            .read_to_string(&mut identity)
            .map_err(|_| damaged("is cut short"))?;
        let key = age::pq::Identity::from_str(identity.trim())
            .map(Key)
            .map_err(|_| damaged("does not hold a key"))?;
        // an entry swapped for one that opens with the same passphrase but
        // holds someone else's key must not pass for this library's
        self.check(&key)?;
        Ok(key)
    }

    pub fn unlock_with_recovery_words(&self, text: &str) -> Result<Key, VaultError> {
        let key = Key::from_recovery_words(text)?;
        self.check(&key)?;
        Ok(key)
    }

    /// Opens with what a person typed where Lake asks for the passphrase:
    /// the passphrase, or the 24 recovery words. 24 words are tried as the
    /// recovery words first, and as a passphrase when they are not those.
    pub fn unlock_with(&self, typed: &SecretString) -> Result<Key, VaultError> {
        let text = typed.expose_secret();
        if text.split_whitespace().count() == words::COUNT {
            if let Ok(key) = self.unlock_with_recovery_words(text) {
                return Ok(key);
            }
        }
        self.unlock_with_passphrase(SecretString::from(text.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom};

    /// Quick enough for a test; Lake itself uses [`PASSPHRASE_WORK`].
    const QUICK: u8 = 4;

    fn secret(s: &str) -> SecretString {
        SecretString::from(s)
    }

    #[test]
    fn the_recovery_words_are_the_key() {
        let key = Key::generate();
        let words = key.recovery_words();
        assert_eq!(words.expose_secret().split(' ').count(), 24);
        let again = Key::from_recovery_words(words.expose_secret()).unwrap();
        assert_eq!(again.lock(), key.lock());
        let sealed = key.lock().seal(b"said on a walk").unwrap();
        assert_eq!(again.open(&sealed).unwrap(), b"said on a walk");
    }

    /// Not a secret: the fifth 24-word test vector of BIP-39's reference
    /// implementation. The two files in `testdata` are locked with it.
    const TEST_WORDS: &str = "hamster diagram private dutch cause delay private meat slide \
        toddler razor book happy fancy gospel tennis maple dilemma loan word shrug inflict \
        delay length";

    #[test]
    fn a_key_made_for_a_purpose_is_always_the_same_and_only_for_it() {
        let key = Key::from_recovery_words(TEST_WORDS).unwrap();
        // HKDF-SHA256 of the key's 32 bytes, worked out with another tool
        assert_eq!(
            hex::encode(&key.derived("lake index 1")[..]),
            "b654ddc675814a25bb8dee5122e6b846722204c0fd91e4baf4f09a0d6ff67fce"
        );
        assert_eq!(
            hex::encode(&key.derived("lake index 2")[..]),
            "1fa751268af9d4d247d5586d230d1744522512916a037a3a07b3522e26af34ff"
        );
        assert_ne!(
            Key::generate().derived("lake index 1")[..],
            key.derived("lake index 1")[..]
        );
    }

    #[test]
    fn files_locked_long_ago_and_by_the_age_tool_still_open() {
        let key = Key::from_recovery_words(TEST_WORDS).unwrap();
        // written by the reference tool (`age -R`, version 1.3.1): Lake's
        // files are age files and not merely something like them
        let by_age = include_bytes!("testdata/locked-by-age-1.3.1.age");
        assert_eq!(
            key.open(by_age).unwrap(),
            b"Locked by age, opened by Lake.\n"
        );
        // written by `Lock::seal` when this format was new: a later Lake
        // that could not open it could not open anyone's library
        let by_lake = include_bytes!("testdata/locked-by-lake.age");
        assert_eq!(
            key.open(by_lake).unwrap(),
            b"Locked by Lake, opened by age.\n"
        );
        assert!(key
            .age_identity()
            .expose_secret()
            .starts_with("AGE-SECRET-KEY-PQ-1"));
        assert!(key.lock().to_string().starts_with("age1pq1"));
    }

    #[test]
    fn a_locked_file_opens_with_its_key_and_no_other() {
        let key = Key::generate();
        let plain = b"{\"title\": \"Lunch with Santiago\"}".to_vec();
        let sealed = key.lock().seal(&plain).unwrap();
        assert!(is_sealed(&sealed));
        assert!(!is_sealed(&plain));
        assert!(
            !sealed.windows(8).any(|w| w == b"Santiago"),
            "the words must not be readable in the locked file"
        );
        assert_eq!(key.open(&sealed).unwrap(), plain);
        assert!(matches!(
            Key::generate().open(&sealed),
            Err(VaultError::CannotOpen)
        ));
        // nothing but the locked bytes as they were written opens
        for at in [sealed.len() - 1, sealed.len() - 20, sealed.len() / 2] {
            let mut bent = sealed.clone();
            bent[at] ^= 1;
            assert!(
                matches!(key.open(&bent), Err(VaultError::CannotOpen)),
                "{at}"
            );
        }
        assert!(matches!(
            key.open(&sealed[..sealed.len() - 3]),
            Err(VaultError::CannotOpen)
        ));
        assert!(matches!(key.open(&plain), Err(VaultError::CannotOpen)));
        // an empty file is a file too
        assert_eq!(key.open(&key.lock().seal(b"").unwrap()).unwrap(), b"");
    }

    #[test]
    fn a_long_recording_is_locked_in_pieces_and_any_place_in_it_can_be_read() {
        let key = Key::generate();
        // 300 KB that never repeats: more than four 64 KiB pieces
        let plain: Vec<u8> = (0..300_000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let mut sealed = Vec::new();
        let mut w = key.lock().sealing(&mut sealed).unwrap();
        for part in plain.chunks(7_001) {
            w.write_all(part).unwrap();
        }
        w.finish().unwrap();
        assert!(sealed.len() < plain.len() + 4096, "{}", sealed.len());

        let mut r = key.opened(std::io::Cursor::new(&sealed)).unwrap();
        for (at, len) in [
            (250_000usize, 4096usize),
            (10, 100),
            (65_530, 20),
            (299_990, 10),
        ] {
            r.seek(SeekFrom::Start(at as u64)).unwrap();
            let mut got = vec![0u8; len];
            r.read_exact(&mut got).unwrap();
            assert_eq!(got, plain[at..at + len], "at {at}");
        }
        assert_eq!(r.seek(SeekFrom::End(0)).unwrap(), plain.len() as u64);
        r.seek(SeekFrom::Start(0)).unwrap();
        let mut all = Vec::new();
        r.read_to_end(&mut all).unwrap();
        assert!(all == plain);
    }

    #[test]
    fn what_is_typed_opens_as_the_passphrase_or_as_the_recovery_words() {
        let key = Key::generate();
        let mut vault = Vault::new(&key);
        vault
            .set_passphrase_at(&key, secret("correct horse battery"), QUICK)
            .unwrap();
        let typed = |text: &str| vault.unlock_with(&secret(text)).map(|k| k.lock());
        assert_eq!(typed("correct horse battery").unwrap(), key.lock());
        assert_eq!(
            typed(key.recovery_words().expose_secret()).unwrap(),
            key.lock()
        );
        assert!(matches!(
            typed("correct horse batterx"),
            Err(VaultError::WrongPassphrase)
        ));
        // 24 words that are not the recovery words are a wrong passphrase,
        // and the recovery words of another library do not open this one
        let other = Key::generate();
        assert!(matches!(
            typed(other.recovery_words().expose_secret()),
            Err(VaultError::WrongPassphrase)
        ));
        // a passphrase of 24 words is still a passphrase
        let long = ["word"; words::COUNT].join(" ");
        vault.set_passphrase_at(&key, secret(&long), QUICK).unwrap();
        assert_eq!(
            vault.unlock_with(&secret(&long)).unwrap().lock(),
            key.lock()
        );
    }

    #[test]
    fn a_library_opens_with_its_passphrase_and_with_its_recovery_words() {
        let key = Key::generate();
        let mut vault = Vault::new(&key);
        assert!(!vault.has_passphrase());
        assert!(matches!(
            vault.unlock_with_passphrase(secret("anything")),
            Err(VaultError::NoPassphrase)
        ));
        vault
            .set_passphrase_at(&key, secret("correct horse battery"), QUICK)
            .unwrap();
        assert!(vault.has_passphrase());
        let opened = vault
            .unlock_with_passphrase(secret("correct horse battery"))
            .unwrap();
        assert_eq!(opened.lock(), key.lock());
        assert!(matches!(
            vault.unlock_with_passphrase(secret("correct horse batterx")),
            Err(VaultError::WrongPassphrase)
        ));
        let words = key.recovery_words();
        let opened = vault
            .unlock_with_recovery_words(words.expose_secret())
            .unwrap();
        assert_eq!(opened.lock(), key.lock());
        // the key is not in the file in any readable form
        let text = serde_json::to_string(&vault).unwrap();
        assert!(!text
            .to_lowercase()
            .contains(&key.age_identity().expose_secret().to_lowercase()));
    }

    #[test]
    fn a_new_passphrase_takes_the_place_of_the_old_one() {
        let key = Key::generate();
        let mut vault = Vault::new(&key);
        vault
            .set_passphrase_at(&key, secret("first"), QUICK)
            .unwrap();
        vault
            .set_passphrase_at(&key, secret("second"), QUICK)
            .unwrap();
        assert_eq!(vault.ways_in.len(), 1);
        assert!(vault.unlock_with_passphrase(secret("second")).is_ok());
        assert!(matches!(
            vault.unlock_with_passphrase(secret("first")),
            Err(VaultError::WrongPassphrase)
        ));
        assert!(matches!(
            vault.set_passphrase_at(&key, secret(""), QUICK),
            Err(VaultError::EmptyPassphrase)
        ));
        assert!(vault.unlock_with_passphrase(secret("second")).is_ok());
    }

    #[test]
    fn a_librarys_passphrase_is_changed_in_its_vault_file_and_nothing_else() {
        let tmp = tempfile::tempdir().unwrap();
        let key = Key::generate();
        let mut vault = Vault::new(&key);
        vault
            .set_passphrase_at(&key, secret("the first one"), QUICK)
            .unwrap();
        vault.save(tmp.path()).unwrap();
        let change = |key: &Key, to: &str| change_passphrase(tmp.path(), key, secret(to), QUICK);

        // not with another library's key, not to one too short
        assert!(matches!(
            change(&Key::generate(), "the second one"),
            Err(VaultError::AnotherLibrary)
        ));
        assert!(matches!(
            change(&key, "short"),
            Err(VaultError::ShortPassphrase)
        ));
        let kept = Vault::load(tmp.path()).unwrap().unwrap();
        assert!(kept.unlock_with_passphrase(secret("the first one")).is_ok());

        change(&key, "the second one").unwrap();
        let changed = Vault::load(tmp.path()).unwrap().unwrap();
        assert!(matches!(
            changed.unlock_with_passphrase(secret("the first one")),
            Err(VaultError::WrongPassphrase)
        ));
        assert!(changed
            .unlock_with_passphrase(secret("the second one"))
            .is_ok());
        // the key and the words that are the key stay
        assert_eq!((&changed.id, &changed.lock), (&kept.id, &kept.lock));
        assert!(changed
            .unlock_with_recovery_words(key.recovery_words().expose_secret())
            .is_ok());

        // not while protection is being turned on or off, and not in a
        // folder that is no protected library
        let mut half = changed.clone();
        half.state = Some(switch::TURNING_OFF.into());
        half.save(tmp.path()).unwrap();
        assert!(matches!(
            change(&key, "the third one"),
            Err(VaultError::Unfinished)
        ));
        let plain = tempfile::tempdir().unwrap();
        assert!(matches!(
            change_passphrase(plain.path(), &key, secret("the third one"), QUICK),
            Err(VaultError::NotProtected)
        ));
    }

    #[test]
    fn the_key_of_another_library_is_refused() {
        let key = Key::generate();
        let other = Key::generate();
        let mut vault = Vault::new(&key);
        vault
            .set_passphrase_at(&key, secret("mine"), QUICK)
            .unwrap();
        assert!(matches!(
            vault.unlock_with_recovery_words(other.recovery_words().expose_secret()),
            Err(VaultError::AnotherLibrary)
        ));
        assert!(matches!(
            vault.set_passphrase_at(&other, secret("theirs"), QUICK),
            Err(VaultError::AnotherLibrary)
        ));
        // a passphrase entry carried over from another library opens with
        // its passphrase and is still not this library's key
        let mut theirs = Vault::new(&other);
        theirs
            .set_passphrase_at(&other, secret("mine"), QUICK)
            .unwrap();
        vault.ways_in = theirs.ways_in.clone();
        assert!(matches!(
            vault.unlock_with_passphrase(secret("mine")),
            Err(VaultError::AnotherLibrary)
        ));
        assert!(matches!(
            vault.unlock_with_recovery_words("lake lake lake"),
            Err(VaultError::Words(WordsError::Count(3)))
        ));
    }

    #[test]
    fn vault_json_comes_back_as_it_was_saved_with_what_this_lake_does_not_know() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(Vault::load(tmp.path()).unwrap().is_none());
        let key = Key::generate();
        let mut vault = Vault::new(&key);
        vault
            .set_passphrase_at(&key, secret("pass"), QUICK)
            .unwrap();
        vault.save(tmp.path()).unwrap();
        assert_eq!(Vault::load(tmp.path()).unwrap().unwrap(), vault);

        // a later Lake of the same version adds a field and a way in
        let path = tmp.path().join(VAULT_FILE);
        let mut json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        json["note"] = "kept".into();
        json["ways_in"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "kind": "key-store", "added": "2027-01-01T00:00:00Z", "item": "abc"
            }));
        std::fs::write(&path, json.to_string()).unwrap();
        let mut loaded = Vault::load(tmp.path()).unwrap().unwrap();
        loaded
            .set_passphrase_at(&key, secret("new"), QUICK)
            .unwrap();
        loaded.save(tmp.path()).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["note"], "kept");
        let ways = json["ways_in"].as_array().unwrap();
        assert_eq!(ways.len(), 2);
        assert!(ways
            .iter()
            .any(|w| w["kind"] == "key-store" && w["item"] == "abc"));
    }

    #[test]
    fn a_vault_json_this_lake_cannot_trust_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(VAULT_FILE);
        let key = Key::generate();
        let mut json = serde_json::to_value(Vault::new(&key)).unwrap();

        json["vault"] = (VAULT_VERSION + 1).into();
        std::fs::write(&path, json.to_string()).unwrap();
        let e = Vault::load(tmp.path()).unwrap_err();
        assert!(matches!(e, VaultError::Newer(v) if v == VAULT_VERSION + 1));
        assert!(e.to_string().contains("newer Lake"), "{e}");

        json["vault"] = VAULT_VERSION.into();
        json["lock"] = "age1pq1notakey".into();
        std::fs::write(&path, json.to_string()).unwrap();
        assert!(matches!(
            Vault::load(tmp.path()),
            Err(VaultError::Damaged(_))
        ));

        std::fs::write(&path, "{ half a file").unwrap();
        assert!(matches!(
            Vault::load(tmp.path()),
            Err(VaultError::Damaged(_))
        ));
    }
}
