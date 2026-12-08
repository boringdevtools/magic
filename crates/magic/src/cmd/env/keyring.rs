//! Kernel-keyring cache and OS keyring.
//!
//! Linux: the user keyring caches the key list (`magic-ee:<keyid>`, sliding
//! timeout); Secret Service holds the keyring slot. macOS: the Keychain is the
//! slot and the cache. Every error is a miss or a `Skip`; texts never carry
//! key material.
#![allow(dead_code)] // wired up by T7+

use std::collections::HashMap;

use age::secrecy::{ExposeSecret, SecretString};

use super::key;
#[cfg(any(target_os = "linux", test))]
use super::key::MasterKey;
use super::unlock::{KeyCache, KeySource, Outcome};

/// Item label and Keychain service.
const LABEL_PREFIX: &str = "magic ee key";
const KEYCHAIN_SERVICE: &str = "com.boringdevtools.magic.ee";

/// One OS keyring slot per key id. Errors are short texts without secrets.
pub trait SecretStore {
    fn get(&self, keyid: &str) -> Result<Option<SecretString>, String>;
    fn set(&self, keyid: &str, value: &SecretString) -> Result<(), String>;
    fn delete(&self, keyid: &str) -> Result<(), String>;
}

/// Kernel keyring description of the cached key list.
pub fn cache_desc(keyid: &str) -> String {
    format!("magic-ee:{keyid}")
}

/// Secret Service attributes of the slot item.
pub fn ss_attributes(keyid: &str) -> HashMap<&'static str, &str> {
    HashMap::from([
        ("application", "magic"),
        ("service", "ee"),
        ("keyid", keyid),
    ])
}

/// A locked collection is unlocked through its prompt only on a desktop.
pub fn should_prompt_unlock(display: Option<&str>, wayland: Option<&str>) -> bool {
    let set = |v: Option<&str>| v.is_some_and(|v| !v.is_empty());
    set(display) || set(wayland)
}

/// The OS keyring slot as a step of the unlock chain.
pub struct OsKeyringSource {
    store: Box<dyn SecretStore>,
    keyid: Option<String>,
}

impl OsKeyringSource {
    pub fn new(store: Box<dyn SecretStore>, keyid: Option<String>) -> Self {
        OsKeyringSource { store, keyid }
    }
}

impl KeySource for OsKeyringSource {
    fn name(&self) -> &'static str {
        "keyring"
    }
    fn get(&self) -> Outcome {
        let Some(id) = self.keyid.as_deref() else {
            return Outcome::Skip("keyring: no key id in config".into());
        };
        match self.store.get(id) {
            Err(e) => Outcome::Skip(format!("keyring: {e}")),
            Ok(None) => Outcome::Skip("keyring: no item".into()),
            Ok(Some(text)) => match key::parse_list(text.expose_secret()) {
                Ok(keys) if !keys.is_empty() => Outcome::Keys(keys),
                _ => Outcome::Skip("keyring: item is not a key list".into()),
            },
        }
    }
}

/// The platform slot store: Secret Service (Linux), Keychain (macOS); `None`
/// without the `keyring` feature.
pub fn os_store() -> Option<Box<dyn SecretStore>> {
    #[cfg(all(feature = "keyring", target_os = "linux"))]
    return Some(Box::new(ss::SecretServiceStore::from_env()));
    #[cfg(all(feature = "keyring", target_os = "macos"))]
    return Some(Box::new(keychain::KeychainStore));
    #[allow(unreachable_code)]
    None
}

/// Keyring steps of the unlock chain (empty without an OS store).
pub fn sources(keyid: Option<&str>) -> Vec<Box<dyn KeySource>> {
    os_store()
        .map(|s| Box::new(OsKeyringSource::new(s, keyid.map(str::to_owned))) as Box<dyn KeySource>)
        .into_iter()
        .collect()
}

/// Kernel user keyring on Linux, `NoCache` elsewhere or when `ttl_min` is 0.
/// `ttl_min` (the store's `cache_ttl_min`) is the timeout a hit refreshes to.
pub fn cache(ttl_min: u32) -> Box<dyn KeyCache> {
    if ttl_min == 0 {
        return Box::new(super::unlock::NoCache);
    }
    #[cfg(target_os = "linux")]
    return Box::new(KernelCache { ttl_min });
    #[cfg(not(target_os = "linux"))]
    Box::new(super::unlock::NoCache)
}

#[cfg(target_os = "linux")]
pub use kernel::KernelCache;

#[cfg(target_os = "linux")]
mod kernel {
    use super::*;
    use linux_keyutils::{KeyRing, KeyRingIdentifier};
    use zeroize::Zeroizing;

    /// Cache in the kernel user keyring (`@u`), key type `user`. The timeout
    /// slides: every hit refreshes it. Every error is a miss.
    pub struct KernelCache {
        /// Timeout refreshed on a hit (`put` uses its own argument).
        pub ttl_min: u32,
    }

    fn ring() -> Option<KeyRing> {
        KeyRing::from_special_id(KeyRingIdentifier::User, false).ok()
    }

    fn secs(ttl_min: u32) -> usize {
        ttl_min as usize * 60
    }

    impl KeyCache for KernelCache {
        fn get(&self, keyid: &str) -> Option<Vec<MasterKey>> {
            let k = ring()?.search(&cache_desc(keyid)).ok()?;
            let v = Zeroizing::new(k.read_to_vec().ok()?);
            k.set_timeout(secs(self.ttl_min)).ok()?;
            let keys = key::parse_list(std::str::from_utf8(&v).ok()?).ok()?;
            (!keys.is_empty()).then_some(keys)
        }

        fn put(&self, keyid: &str, keys: &[MasterKey], ttl_min: u32) {
            let Some(ring) = ring() else { return };
            // Placeholder first: without possession (a session keyring
            // without `@u`) the timeout fails and the key must not stay.
            let Ok(k) = ring.add_key(&cache_desc(keyid), b"-") else {
                return;
            };
            if k.set_timeout(secs(ttl_min)).is_err() {
                let _ = ring.unlink_key(k);
                return;
            }
            let payload = key::format_list(keys);
            if k.update(&payload.expose_secret().as_bytes()).is_err() {
                let _ = ring.unlink_key(k);
            }
        }

        fn clear(&self, keyid: &str) {
            if let Some(k) = ring().and_then(|r| r.search(&cache_desc(keyid)).ok()) {
                let _ = k.invalidate();
            }
        }
    }
}

#[cfg(all(feature = "keyring", target_os = "linux"))]
mod ss {
    use super::*;
    use secret_service::{Collection, EncryptionType, SecretService};
    use std::future::Future;
    use std::time::Duration;
    use zeroize::Zeroizing;

    const TIMEOUT: Duration = Duration::from_secs(3);
    /// A human answers the unlock prompt.
    const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);

    /// Secret Service through the async API on a current-thread runtime per call.
    pub struct SecretServiceStore {
        prompt: bool,
    }

    impl SecretServiceStore {
        pub fn from_env() -> Self {
            let var = |k| std::env::var(k).ok();
            SecretServiceStore {
                prompt: should_prompt_unlock(
                    var("DISPLAY").as_deref(),
                    var("WAYLAND_DISPLAY").as_deref(),
                ),
            }
        }
    }

    fn err(e: secret_service::Error) -> String {
        match e {
            secret_service::Error::Locked => "locked".into(),
            e => format!("secret service: {e}"),
        }
    }

    async fn limit<T>(
        d: Duration,
        f: impl Future<Output = Result<T, secret_service::Error>>,
    ) -> Result<T, String> {
        match tokio::time::timeout(d, f).await {
            Ok(r) => r.map_err(err),
            Err(_) => Err(format!("timed out after {} s", d.as_secs())),
        }
    }

    fn run<T>(f: impl Future<Output = Result<T, String>>) -> Result<T, String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("runtime: {e}"))?;
        rt.block_on(f)
    }

    impl SecretServiceStore {
        /// Unlocks `col` through its prompt when allowed, else "locked".
        async fn unlock(&self, col: &Collection<'_>) -> Result<(), String> {
            if !self.prompt {
                return Err("locked".into());
            }
            limit(PROMPT_TIMEOUT, col.unlock()).await
        }

        async fn connect(&self) -> Result<SecretService<'static>, String> {
            limit(TIMEOUT, SecretService::connect(EncryptionType::Dh)).await
        }
    }

    impl SecretStore for SecretServiceStore {
        fn get(&self, keyid: &str) -> Result<Option<SecretString>, String> {
            run(async {
                let ss = self.connect().await?;
                let attrs = ss_attributes(keyid);
                let mut r = limit(TIMEOUT, ss.search_items(attrs.clone())).await?;
                if r.unlocked.is_empty() && !r.locked.is_empty() {
                    let col = limit(TIMEOUT, ss.get_default_collection()).await?;
                    self.unlock(&col).await?;
                    r = limit(TIMEOUT, ss.search_items(attrs)).await?;
                }
                let Some(item) = r.unlocked.first() else {
                    return if r.locked.is_empty() {
                        Ok(None)
                    } else {
                        Err("locked".into())
                    };
                };
                let v = Zeroizing::new(limit(TIMEOUT, item.get_secret()).await?);
                let text = std::str::from_utf8(&v).map_err(|_| "item is not text")?;
                Ok(Some(SecretString::from(text.to_owned())))
            })
        }

        fn set(&self, keyid: &str, value: &SecretString) -> Result<(), String> {
            run(async {
                let ss = self.connect().await?;
                let col = limit(TIMEOUT, ss.get_default_collection()).await?;
                if limit(TIMEOUT, col.is_locked()).await? {
                    self.unlock(&col).await?;
                }
                let label = format!("{LABEL_PREFIX} {keyid}");
                let secret = value.expose_secret().as_bytes();
                let create =
                    col.create_item(&label, ss_attributes(keyid), secret, true, "text/plain");
                limit(TIMEOUT, create).await.map(|_| ())
            })
        }

        fn delete(&self, keyid: &str) -> Result<(), String> {
            run(async {
                let ss = self.connect().await?;
                let col = limit(TIMEOUT, ss.get_default_collection()).await?;
                if limit(TIMEOUT, col.is_locked()).await? {
                    self.unlock(&col).await?;
                }
                for item in limit(TIMEOUT, col.search_items(ss_attributes(keyid))).await? {
                    limit(TIMEOUT, item.delete()).await?;
                }
                Ok(())
            })
        }
    }
}

#[cfg(all(feature = "keyring", target_os = "macos"))]
mod keychain {
    use super::*;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };
    use zeroize::Zeroizing;

    /// `errSecItemNotFound`.
    const NOT_FOUND: i32 = -25300;

    /// Generic password, service `com.boringdevtools.magic.ee`, account = key id.
    pub struct KeychainStore;

    fn err(e: security_framework::base::Error) -> String {
        format!("keychain: error {}", e.code())
    }

    impl SecretStore for KeychainStore {
        fn get(&self, keyid: &str) -> Result<Option<SecretString>, String> {
            match get_generic_password(KEYCHAIN_SERVICE, keyid) {
                Ok(v) => {
                    let v = Zeroizing::new(v);
                    let text = std::str::from_utf8(&v).map_err(|_| "item is not text")?;
                    Ok(Some(SecretString::from(text.to_owned())))
                }
                Err(e) if e.code() == NOT_FOUND => Ok(None),
                Err(e) => Err(err(e)),
            }
        }

        fn set(&self, keyid: &str, value: &SecretString) -> Result<(), String> {
            set_generic_password(KEYCHAIN_SERVICE, keyid, value.expose_secret().as_bytes())
                .map_err(err)
        }

        fn delete(&self, keyid: &str) -> Result<(), String> {
            match delete_generic_password(KEYCHAIN_SERVICE, keyid) {
                Err(e) if e.code() != NOT_FOUND => Err(err(e)),
                _ => Ok(()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::env::key;
    use age::secrecy::ExposeSecret;
    use std::cell::RefCell;

    const TEST_KEY: &str = "EEK1A4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DQOBYHA4DUXMDP";
    const MARKER: &str = "EE_TEST_PLAINTEXT_MARKER";

    #[derive(Default)]
    struct MemStore {
        items: RefCell<HashMap<String, String>>,
        err: Option<&'static str>,
    }

    impl SecretStore for MemStore {
        fn get(&self, keyid: &str) -> Result<Option<SecretString>, String> {
            if let Some(e) = self.err {
                return Err(e.into());
            }
            Ok(self
                .items
                .borrow()
                .get(keyid)
                .map(|v| SecretString::from(v.clone())))
        }
        fn set(&self, keyid: &str, value: &SecretString) -> Result<(), String> {
            self.items
                .borrow_mut()
                .insert(keyid.into(), value.expose_secret().into());
            Ok(())
        }
        fn delete(&self, keyid: &str) -> Result<(), String> {
            self.items.borrow_mut().remove(keyid);
            Ok(())
        }
    }

    fn src(store: MemStore) -> OsKeyringSource {
        OsKeyringSource::new(Box::new(store), Some("f2766e98".into()))
    }

    fn skip(o: Outcome) -> String {
        match o {
            Outcome::Skip(r) => r,
            Outcome::Keys(_) => panic!("expected Skip, got Keys"),
            Outcome::Stop(r) => panic!("expected Skip, got Stop({r})"),
        }
    }

    #[test]
    fn desc_format() {
        assert_eq!(cache_desc("f2766e98"), "magic-ee:f2766e98");
    }

    #[test]
    fn ss_attributes_map() {
        let a = ss_attributes("f2766e98");
        let want = HashMap::from([
            ("application", "magic"),
            ("service", "ee"),
            ("keyid", "f2766e98"),
        ]);
        assert_eq!(a, want);
    }

    #[test]
    fn should_prompt_unlock_needs_display() {
        assert!(!should_prompt_unlock(None, None));
        assert!(should_prompt_unlock(Some(":0"), None));
        assert!(should_prompt_unlock(None, Some("wayland-1")));
        assert!(!should_prompt_unlock(Some(""), Some("")));
    }

    #[test]
    fn os_source_over_fake_store() {
        let store = MemStore::default();
        store
            .set("f2766e98", &SecretString::from(format!("{TEST_KEY}\n")))
            .unwrap();
        let s = src(store);
        assert!(!s.fills_cache());
        match s.get() {
            Outcome::Keys(keys) => {
                assert_eq!(keys.len(), 1);
                assert!(keys[0].ct_eq(&MasterKey::from_bytes([7; 32])));
            }
            _ => panic!("expected Keys"),
        }

        let locked = MemStore {
            err: Some("locked"),
            ..MemStore::default()
        };
        assert_eq!(skip(src(locked).get()), "keyring: locked");
        assert_eq!(skip(src(MemStore::default()).get()), "keyring: no item");

        let bad = MemStore::default();
        bad.items
            .borrow_mut()
            .insert("f2766e98".into(), MARKER.into());
        let r = skip(src(bad).get());
        assert!(!r.contains(MARKER), "{r}");

        let r = skip(OsKeyringSource::new(Box::new(MemStore::default()), None).get());
        assert!(r.starts_with("keyring: "), "{r}");
    }

    #[test]
    fn sources_without_keyid_still_named() {
        for s in sources(None).iter().chain(sources(Some("f2766e98")).iter()) {
            assert_eq!(s.name(), "keyring");
        }
    }

    /// Put, get, clear on the real user keyring. Run by hand:
    /// `cargo test -p magic kernel_cache_real -- --ignored`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn kernel_cache_real() {
        let c = KernelCache { ttl_min: 1 };
        let id = "test0000";
        c.clear(id);
        assert!(c.get(id).is_none());
        c.put(id, &[MasterKey::from_bytes([7; 32])], 1);
        let keys = c.get(id).expect("cached");
        assert!(keys[0].ct_eq(&key::parse_list(TEST_KEY).unwrap()[0]));
        c.clear(id);
        assert!(c.get(id).is_none());
    }
}
