//! A protected library's key kept in this computer's key store (the Keychain
//! on a Mac), so that the app can open the library without the passphrase
//! being typed: the app asks for a fingerprint first (docs/VAULT.md).
//!
//! The store hands the key to the program that put it there. On a Mac any
//! other program that asks for it makes macOS ask the person. The passphrase
//! and the recovery words open the library as before, with or without this.

use anyhow::{Context, Result};

use super::{ExposeSecret, Key, Vault};
use crate::connections::keys::{self, KeyStore};
use crate::library::Library;

/// The key store account of a library's key. It names the key, not the
/// folder: a library that moves keeps its entry, and a key made anew (the
/// library was unprotected and protected again) never finds the old one.
fn account(vault: &Vault) -> String {
    format!("library key · {}", vault.id)
}

/// Puts the key of `lib`, which must be protected and unlocked, into the
/// system's key store.
pub fn keep(lib: &Library) -> Result<()> {
    keep_in(keys::store(), lib)
}

/// [`keep`], into the store given.
pub fn keep_in(store: &dyn KeyStore, lib: &Library) -> Result<()> {
    let vault = lib
        .vault()?
        .context("this library is not a protected one")?;
    let key = super::open::key_of(&lib.root)?.context("this library is not a protected one")?;
    store.set(&account(&vault), key.recovery_words().expose_secret())
}

/// The key the system's key store holds for this library, if it holds one.
pub fn kept(vault: &Vault) -> Result<Option<Key>> {
    kept_in(keys::store(), vault)
}

/// [`kept`], from the store given. An entry that is not this library's key
/// is an error: it is never handed out.
pub fn kept_in(store: &dyn KeyStore, vault: &Vault) -> Result<Option<Key>> {
    let Some(words) = store.get(&account(vault))? else {
        return Ok(None);
    };
    let key = vault
        .unlock_with_recovery_words(&words)
        .context("what the key store holds for this library is not its key")?;
    Ok(Some(key))
}

/// Takes the library's key out of the system's key store again. Not an error
/// when none is there.
pub fn forget(vault: &Vault) -> Result<()> {
    forget_in(keys::store(), vault)
}

/// [`forget`], from the store given.
pub fn forget_in(store: &dyn KeyStore, vault: &Vault) -> Result<()> {
    store.delete(&account(vault))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connections::keys::InMemory;
    use crate::vault::switch;

    #[test]
    fn a_kept_key_opens_its_own_library_and_no_other() {
        let tmp = tempfile::tempdir().unwrap();
        let store = InMemory::default();
        let protect = |name: &str| {
            let lib = Library::open_or_create(tmp.path().join(name)).unwrap();
            let key = Key::generate();
            switch::turn_on_from(&lib, &key, Vault::new(&key), None, &mut |_| true).unwrap();
            (lib, key)
        };
        let (lib, key) = protect("Lake");
        let vault = lib.vault().unwrap().unwrap();
        assert!(kept_in(&store, &vault).unwrap().is_none());

        // only an unlocked, protected library has a key to keep
        lib.lock();
        assert!(keep_in(&store, &lib).is_err());
        let plain = Library::open_or_create(tmp.path().join("Plain")).unwrap();
        assert!(keep_in(&store, &plain).is_err());
        assert!(kept_in(&store, &vault).unwrap().is_none());

        lib.unlock(key.clone()).unwrap();
        keep_in(&store, &lib).unwrap();
        lib.lock();
        let found = kept_in(&store, &vault).unwrap().expect("the key");
        assert!(found.lock() == key.lock());
        lib.unlock(found).unwrap();

        // another library finds nothing, and is not opened by this one's entry
        let (other, _other_key) = protect("Other");
        let others = other.vault().unwrap().unwrap();
        assert!(kept_in(&store, &others).unwrap().is_none());
        store
            .set(&account(&others), key.recovery_words().expose_secret())
            .unwrap();
        assert!(kept_in(&store, &others).is_err());

        forget_in(&store, &vault).unwrap();
        assert!(kept_in(&store, &vault).unwrap().is_none());
        forget_in(&store, &vault).unwrap();
    }
}
