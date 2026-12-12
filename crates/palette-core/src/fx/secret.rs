//! `secret_get` / `secret_set`: the host keyring (Secret Service, Keychain).
//!
//! Plugin `p` stores `name` under service `magic-palette/<p>`, user `<name>`. Reads fall back to
//! the entries the original kaihuman palette wrote (`kaihuman-palette`, `lifosy-palette`, same
//! user names), read-only: nothing is moved or deleted, so both can run side by side.

use super::FxResult;

/// One keyring slot.
pub trait SecretStore {
    fn get(&self, service: &str, user: &str) -> Result<Option<String>, String>;
    fn set(&self, service: &str, user: &str, value: &str) -> Result<(), String>;
}

pub fn service(plugin: &str) -> String {
    format!("magic-palette/{plugin}")
}

/// `(service, user)` pairs to read, newest first.
pub fn read_slots(plugin: &str, name: &str) -> Vec<(String, String)> {
    let mut v = vec![(service(plugin), name.to_string())];
    if plugin == "kaihuman" {
        v.push(("kaihuman-palette".into(), name.to_string()));
        v.push(("lifosy-palette".into(), name.to_string()));
    }
    v
}

pub fn secret_get(store: &dyn SecretStore, plugin: &str, name: &str) -> FxResult<Option<String>> {
    let mut first_err = None;
    for (svc, user) in read_slots(plugin, name) {
        match store.get(&svc, &user) {
            Ok(Some(v)) => return Ok(Some(v)),
            Ok(None) => {}
            Err(e) => first_err = first_err.or(Some(e)),
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(None),
    }
}

pub fn secret_set(store: &dyn SecretStore, plugin: &str, name: &str, value: &str) -> FxResult<()> {
    store.set(&service(plugin), name, value)
}

/// In-memory store (`--mock`, tests): never touches the real keyring.
#[derive(Default)]
pub struct MemStore(std::sync::Mutex<std::collections::HashMap<(String, String), String>>);

impl SecretStore for MemStore {
    fn get(&self, service: &str, user: &str) -> Result<Option<String>, String> {
        let m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Ok(m.get(&(service.into(), user.into())).cloned())
    }

    fn set(&self, service: &str, user: &str, value: &str) -> Result<(), String> {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        m.insert((service.into(), user.into()), value.into());
        Ok(())
    }
}

/// The `secret_set` effect for a mode id. Built-in modes (no `.` in the id) are trusted and
/// bring the value from their own masked prompt step; a plugin mode (`plugin.mode`) needs
/// `name` in its granted `permissions.secrets` and, as the host masked prompt is not wired,
/// cannot supply a value yet.
pub fn secret_set_for(
    store: &dyn SecretStore,
    mode: &str,
    name: &str,
    value: Option<&str>,
    granted: &[String],
) -> FxResult<()> {
    let (plugin, is_plugin) = match mode.split_once('.') {
        Some((p, _)) => (p, true),
        None => (mode, false),
    };
    if is_plugin && !granted.iter().any(|g| g == name) {
        return Err("secret_set needs permission secrets".into());
    }
    match value {
        Some(v) if !is_plugin => secret_set(store, plugin, name, v),
        _ => Err("secret_set needs the host masked prompt (not available yet)".into()),
    }
}

/// The platform store; `None` without the `keyring` feature or on other systems.
pub fn os_store() -> Option<Box<dyn SecretStore>> {
    #[cfg(all(feature = "keyring", target_os = "linux"))]
    return Some(Box::new(ss::SecretServiceStore));
    #[cfg(all(feature = "keyring", target_os = "macos"))]
    return Some(Box::new(keychain::KeychainStore));
    #[allow(unreachable_code)]
    None
}

#[cfg(all(feature = "keyring", target_os = "linux"))]
mod ss {
    use std::collections::HashMap;
    use std::future::Future;
    use std::time::Duration;

    use secret_service::{EncryptionType, SecretService};

    use super::SecretStore;

    const TIMEOUT: Duration = Duration::from_secs(5);

    pub struct SecretServiceStore;

    /// Same attributes as the `keyring` crate the original palette used, so its entries are found.
    fn attrs<'a>(service: &'a str, user: &'a str) -> HashMap<&'a str, &'a str> {
        HashMap::from([
            ("service", service),
            ("username", user),
            ("application", "rust-keyring"),
        ])
    }

    async fn limit<T>(
        f: impl Future<Output = Result<T, secret_service::Error>>,
    ) -> Result<T, String> {
        match tokio::time::timeout(TIMEOUT, f).await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(secret_service::Error::Locked)) => Err("the keyring is locked".into()),
            Ok(Err(e)) => Err(format!(
                "the keyring is unavailable ({e}); is a Secret Service running?"
            )),
            Err(_) => Err("the keyring did not answer".into()),
        }
    }

    fn run<T>(f: impl Future<Output = Result<T, String>>) -> Result<T, String> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("runtime: {e}"))?
            .block_on(f)
    }

    impl SecretStore for SecretServiceStore {
        fn get(&self, service: &str, user: &str) -> Result<Option<String>, String> {
            run(async {
                let ss = limit(SecretService::connect(EncryptionType::Dh)).await?;
                let r = limit(ss.search_items(attrs(service, user))).await?;
                let Some(item) = r.unlocked.first() else {
                    return if r.locked.is_empty() {
                        Ok(None)
                    } else {
                        Err("the keyring is locked".into())
                    };
                };
                let v = limit(item.get_secret()).await?;
                String::from_utf8(v)
                    .map(Some)
                    .map_err(|_| "the keyring item is not text".into())
            })
        }

        fn set(&self, service: &str, user: &str, value: &str) -> Result<(), String> {
            run(async {
                let ss = limit(SecretService::connect(EncryptionType::Dh)).await?;
                let col = limit(ss.get_default_collection()).await?;
                if limit(col.is_locked()).await? {
                    limit(col.unlock()).await?;
                }
                let label = format!("{service} {user}");
                limit(col.create_item(
                    &label,
                    attrs(service, user),
                    value.as_bytes(),
                    true,
                    "text/plain",
                ))
                .await
                .map(|_| ())
            })
        }
    }
}

#[cfg(all(feature = "keyring", target_os = "macos"))]
mod keychain {
    use security_framework::passwords::{get_generic_password, set_generic_password};

    use super::SecretStore;

    const NOT_FOUND: i32 = -25300;

    pub struct KeychainStore;

    impl SecretStore for KeychainStore {
        fn get(&self, service: &str, user: &str) -> Result<Option<String>, String> {
            match get_generic_password(service, user) {
                Ok(v) => String::from_utf8(v)
                    .map(Some)
                    .map_err(|_| "the keychain item is not text".into()),
                Err(e) if e.code() == NOT_FOUND => Ok(None),
                Err(e) => Err(format!("keychain: error {}", e.code())),
            }
        }

        fn set(&self, service: &str, user: &str, value: &str) -> Result<(), String> {
            set_generic_password(service, user, value.as_bytes())
                .map_err(|e| format!("keychain: error {}", e.code()))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use super::*;

    #[derive(Default)]
    struct Fake(RefCell<HashMap<(String, String), String>>, bool);

    impl SecretStore for Fake {
        fn get(&self, s: &str, u: &str) -> Result<Option<String>, String> {
            if self.1 {
                return Err("the keyring is locked".into());
            }
            Ok(self.0.borrow().get(&(s.into(), u.into())).cloned())
        }
        fn set(&self, s: &str, u: &str, v: &str) -> Result<(), String> {
            self.0.borrow_mut().insert((s.into(), u.into()), v.into());
            Ok(())
        }
    }

    #[test]
    fn slots_and_round_trip() {
        assert_eq!(read_slots("acme", "k").len(), 1);
        assert_eq!(
            read_slots("kaihuman", "github-token")[1].0,
            "kaihuman-palette"
        );
        let f = Fake::default();
        assert_eq!(secret_get(&f, "acme", "k").unwrap(), None);
        secret_set(&f, "acme", "k", "v").unwrap();
        assert_eq!(secret_get(&f, "acme", "k").unwrap().as_deref(), Some("v"));
        assert_eq!(secret_get(&f, "other", "k").unwrap(), None, "per plugin");
        assert!(
            f.0.borrow()
                .contains_key(&("magic-palette/acme".into(), "k".into()))
        );
    }

    #[test]
    fn secret_set_roundtrip_mock() {
        let m = MemStore::default();
        secret_set_for(&m, "translate", "deepl-api-key", Some("k"), &[]).unwrap();
        assert_eq!(
            m.get("magic-palette/translate", "deepl-api-key").unwrap(),
            Some("k".into())
        );
        assert_eq!(
            secret_get(&m, "translate", "deepl-api-key")
                .unwrap()
                .as_deref(),
            Some("k")
        );
    }

    #[test]
    fn secret_set_needs_permission() {
        let m = MemStore::default();
        let e = secret_set_for(&m, "acme.view", "tok", Some("v"), &[]).unwrap_err();
        assert_eq!(e, "secret_set needs permission secrets");
        let g = ["tok".to_string()];
        let e = secret_set_for(&m, "acme.view", "tok", Some("v"), &g).unwrap_err();
        assert!(e.contains("host masked prompt"), "{e}");
        assert_eq!(m.get("magic-palette/acme", "tok").unwrap(), None);
    }

    #[test]
    fn kaihuman_reads_old_entries_and_prefers_new() {
        let f = Fake::default();
        f.set("lifosy-palette", "github-token", "old").unwrap();
        assert_eq!(
            secret_get(&f, "kaihuman", "github-token")
                .unwrap()
                .as_deref(),
            Some("old")
        );
        f.set("kaihuman-palette", "github-token", "mid").unwrap();
        assert_eq!(
            secret_get(&f, "kaihuman", "github-token")
                .unwrap()
                .as_deref(),
            Some("mid")
        );
        f.set("magic-palette/kaihuman", "github-token", "new")
            .unwrap();
        assert_eq!(
            secret_get(&f, "kaihuman", "github-token")
                .unwrap()
                .as_deref(),
            Some("new")
        );
        assert_eq!(f.0.borrow().len(), 3, "nothing moved or deleted");
        assert_eq!(
            secret_get(&f, "acme", "github-token").unwrap(),
            None,
            "legacy slots are kaihuman only"
        );
    }

    #[test]
    fn keyring_error_surfaces() {
        let f = Fake(RefCell::default(), true);
        assert_eq!(
            secret_get(&f, "a", "b").unwrap_err(),
            "the keyring is locked"
        );
    }
}
