//! A pass: what lets `lake`, run by a program Lake itself started in a
//! protected library, open that library without asking for the passphrase.
//! A hook that tags a memory with `lake label`, or a plugin's program that
//! runs `lake connect call`, works in a plain library because `lake` opens
//! it unasked; with a pass the same holds for a protected one that is
//! unlocked.
//!
//! A pass is two halves that are useless apart. One is a file beside the
//! plain copy the program works on (`crate::working`): the library's key,
//! locked with a key made for this one run. The other is that one-time key,
//! in the program's environment as `LAKE_PASS` together with the file's
//! path. When the program has ended Lake removes the file, and what the
//! environment held opens nothing any more.
use std::path::{Path, PathBuf};
use std::str::FromStr;

use age::secrecy::ExposeSecret;

use super::{Key, Vault, VaultError};

/// The name the pass has in the environment of a program Lake starts.
pub const ENV: &str = "LAKE_PASS";
/// The file of a pass, in the folder it was issued into.
const FILE: &str = "pass";

/// Writes a pass for `key` into `folder`, which must be nobody else's, and
/// returns what the program's environment is given under [`ENV`]. The pass
/// is good for as long as the file is there.
pub fn issue(key: &Key, folder: &Path) -> Result<String, VaultError> {
    let once = Key::generate();
    let sealed = once
        .lock()
        .seal(key.age_identity().expose_secret().as_bytes())?;
    let file = folder.join(FILE);
    write_private(&file, &sealed)
        .map_err(|e| VaultError::Damaged(format!("write {}: {e}", file.display())))?;
    Ok(format!(
        "{}:{}",
        once.age_identity().expose_secret(),
        file.display()
    ))
}

/// The key of `vault` from the pass in `value`, if it is a pass for this
/// library that is still good. Anything else is no pass: whoever asked goes
/// on as if there were none.
pub fn redeem(vault: &Vault, value: &str) -> Option<Key> {
    let (once, file) = value.split_once(':')?;
    let once = Key::from_age_identity(once).ok()?;
    let sealed = std::fs::read(PathBuf::from(file)).ok()?;
    let identity = age::secrecy::zeroize::Zeroizing::new(once.open(&sealed).ok()?);
    let key = Key::from_age_identity(std::str::from_utf8(&identity).ok()?).ok()?;
    (vault.lock().ok()? == key.lock()).then_some(key)
}

/// [`redeem`] with the pass this program was started with, if any.
pub fn from_env(vault: &Vault) -> Option<Key> {
    let value = age::secrecy::zeroize::Zeroizing::new(std::env::var(ENV).ok()?);
    redeem(vault, &value)
}

impl Key {
    /// The key a line of an age identity file stands for
    /// ([`age_identity`](Key::age_identity)).
    fn from_age_identity(line: &str) -> Result<Key, VaultError> {
        age::pq::Identity::from_str(line.trim())
            .map(Key)
            .map_err(|e| VaultError::Damaged(format!("not a key ({e})")))
    }
}

/// A new file only this account can read.
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_opens_its_library_until_its_file_is_gone_and_no_other() {
        let tmp = tempfile::tempdir().unwrap();
        let key = Key::generate();
        let vault = Vault::new(&key);
        let value = issue(&key, tmp.path()).unwrap();

        // neither half holds the key as it is written anywhere else
        let file = std::fs::read(tmp.path().join(FILE)).unwrap();
        assert!(super::super::is_sealed(&file));
        assert!(!value.contains(key.age_identity().expose_secret()));

        assert!(redeem(&vault, &value).is_some_and(|k| k.lock() == key.lock()));
        // another library's vault, a pass cut short, a pass for another file
        assert!(redeem(&Vault::new(&Key::generate()), &value).is_none());
        assert!(redeem(&vault, value.split_once(':').unwrap().0).is_none());
        let other = tempfile::tempdir().unwrap();
        let theirs = issue(&key, other.path()).unwrap();
        let mixed = format!(
            "{}:{}",
            theirs.split_once(':').unwrap().0,
            tmp.path().join(FILE).display()
        );
        assert!(redeem(&vault, &mixed).is_none());

        std::fs::remove_file(tmp.path().join(FILE)).unwrap();
        assert!(redeem(&vault, &value).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn the_file_of_a_pass_is_this_accounts_alone() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        issue(&Key::generate(), tmp.path()).unwrap();
        let mode = std::fs::metadata(tmp.path().join(FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0);
    }
}
