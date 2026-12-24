//! Asking the person at the computer for their fingerprint: Touch ID on a
//! Mac. Lake asks before it takes a protected library's key from the Keychain
//! (docs/VAULT.md). Nothing else here: no password fallback, because Lake's
//! own passphrase screen is the other way in.
//!
//! Other systems have no such check in Lake yet: `available` is false there.

/// Whether a fingerprint can be asked for now: the computer has the reader
/// and a finger is enrolled.
pub fn available() -> bool {
    imp::available()
}

/// Asks for the fingerprint, saying "Lake is trying to `reason`." Waits
/// for the answer: call it from a thread that may wait. `Err` is a sentence
/// (cancelled, not recognised, no reader).
pub fn check(reason: &str) -> Result<(), String> {
    imp::check(reason)
}

#[cfg(target_os = "macos")]
mod imp {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSError, NSString};
    use objc2_local_authentication::{LAContext, LAPolicy};

    const POLICY: LAPolicy = LAPolicy::DeviceOwnerAuthenticationWithBiometrics;

    pub fn available() -> bool {
        let context = unsafe { LAContext::new() };
        unsafe { context.canEvaluatePolicy_error(POLICY) }.is_ok()
    }

    pub fn check(reason: &str) -> Result<(), String> {
        let context = unsafe { LAContext::new() };
        let (answer, answered) = std::sync::mpsc::channel::<Result<(), String>>();
        // called once, on a queue of the system's own
        let reply = RcBlock::new(move |ok: Bool, error: *mut NSError| {
            let said = if ok.as_bool() {
                Ok(())
            } else {
                // SAFETY: the system hands over a valid error or null
                let why = unsafe { error.as_ref() }
                    .map(|e| e.localizedDescription().to_string())
                    .unwrap_or_else(|| "The fingerprint was not accepted.".into());
                Err(why)
            };
            let _ = answer.send(said);
        });
        unsafe {
            context.evaluatePolicy_localizedReason_reply(
                POLICY,
                &NSString::from_str(reason),
                &reply,
            );
        }
        answered
            .recv()
            .unwrap_or_else(|_| Err("Touch ID did not answer.".into()))
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    pub fn available() -> bool {
        false
    }

    pub fn check(_reason: &str) -> Result<(), String> {
        Err("This computer has no fingerprint check that Lake can use.".into())
    }
}
