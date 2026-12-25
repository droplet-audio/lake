//! Where a connection's key lives: the system keychain, and nowhere else.
//! Not `lake.toml`, not the library, not a log, an event or an error.
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use anyhow::Result;

use crate::library::Library;

pub trait KeyStore: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>>;
    fn set(&self, account: &str, key: &str) -> Result<()>;
    /// Removing a key that is not there is not an error.
    fn delete(&self, account: &str) -> Result<()>;
}

/// The name Lake's entries go by in the keychain.
const SERVICE: &str = "Lake";

/// The system keychain: Keychain Services on macOS, the Credential Manager
/// on Windows, the Secret Service on Linux.
struct Keychain;

fn entry(account: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(SERVICE, account).map_err(|e| {
        anyhow::anyhow!("this computer's keychain cannot be reached, so Lake has nowhere safe to keep a key: {e}")
    })
}

impl KeyStore for Keychain {
    fn get(&self, account: &str) -> Result<Option<String>> {
        match entry(account)?.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => anyhow::bail!("the keychain did not hand over the key: {e}"),
        }
    }

    fn set(&self, account: &str, key: &str) -> Result<()> {
        entry(account)?
            .set_password(key)
            .map_err(|e| anyhow::anyhow!("the keychain did not take the key: {e}"))
    }

    fn delete(&self, account: &str) -> Result<()> {
        match entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => anyhow::bail!("the keychain did not remove the key: {e}"),
        }
    }
}

/// Keys held in this process only. For tests: nothing is kept.
#[derive(Default)]
pub struct InMemory(Mutex<BTreeMap<String, String>>);

impl KeyStore for InMemory {
    fn get(&self, account: &str) -> Result<Option<String>> {
        Ok(self.0.lock().unwrap().get(account).cloned())
    }

    fn set(&self, account: &str, key: &str) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .insert(account.to_string(), key.to_string());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<()> {
        self.0.lock().unwrap().remove(account);
        Ok(())
    }
}

static STORE: OnceLock<Box<dyn KeyStore>> = OnceLock::new();

/// Keep keys in this process instead of the keychain, for tests. It has to
/// be called before the first key is read or written, and holds from then on.
pub fn use_memory_for_tests() {
    let _ = STORE.set(Box::<InMemory>::default());
}

/// The system keychain, or what `use_memory_for_tests` put in its place.
pub fn store() -> &'static dyn KeyStore {
    STORE.get_or_init(|| Box::new(Keychain)).as_ref()
}

/// The keychain account of a connection's key. It names the library, so a
/// scratch library never reads or replaces the key of the real one.
pub(crate) fn account(lib: &Library, connection: &str) -> String {
    format!("{connection} · {}", lib.root.display())
}
