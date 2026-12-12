//! GitHub token chain: `KAIHUMAN_GITHUB_TOKEN` > OS keyring (service `kaihuman-palette`, user
//! `github-token`; the old `lifosy-palette` entry is moved over the first time it is missed).
//! Nothing ever writes the token to a file. Port of REF `config.rs` (`token`, `store_token`,
//! `forget_token`, `stored_secret`).
//!
//! The keyring entry is written the way the kaihuman palette (keyring-rs 3) wrote it, so an
//! existing login is found: Secret Service attributes `service` + `username` (plus `target`,
//! `application` on create), macOS generic password service/account.

use std::collections::BTreeMap;
use std::sync::Mutex;

pub const SERVICE: &str = "kaihuman-palette";
pub const OLD_SERVICE: &str = "lifosy-palette";
pub const USER: &str = "github-token";

pub const NOT_LOGGED_IN: &str = "Not logged in: run \"Log in with the kaihuman console\" or \
                                 `magic palette plugin run kaihuman -- login`";

/// A keyring: `(service, user)` → secret.
pub trait SecretStore: Send + Sync {
    fn get(&self, service: &str, user: &str) -> Result<Option<String>, String>;
    fn set(&self, service: &str, user: &str, value: &str) -> Result<(), String>;
    /// Missing is fine.
    fn delete(&self, service: &str, user: &str) -> Result<(), String>;
}

/// In-memory store (tests, and the fallback where no OS keyring is built in).
#[derive(Default)]
pub struct MemStore(Mutex<BTreeMap<(String, String), String>>);

impl MemStore {
    pub fn with(entries: &[(&str, &str, &str)]) -> Self {
        let m = MemStore::default();
        for (s, u, v) in entries {
            m.set(s, u, v).unwrap();
        }
        m
    }
}

impl SecretStore for MemStore {
    fn get(&self, service: &str, user: &str) -> Result<Option<String>, String> {
        let m = self.0.lock().map_err(|_| "poisoned")?;
        Ok(m.get(&(service.into(), user.into())).cloned())
    }
    fn set(&self, service: &str, user: &str, value: &str) -> Result<(), String> {
        let mut m = self.0.lock().map_err(|_| "poisoned")?;
        m.insert((service.into(), user.into()), value.into());
        Ok(())
    }
    fn delete(&self, service: &str, user: &str) -> Result<(), String> {
        let mut m = self.0.lock().map_err(|_| "poisoned")?;
        m.remove(&(service.into(), user.into()));
        Ok(())
    }
}

/// A store that always fails (no keyring on this platform).
pub struct NoStore;

impl SecretStore for NoStore {
    fn get(&self, _: &str, _: &str) -> Result<Option<String>, String> {
        Err("no OS keyring on this platform".into())
    }
    fn set(&self, _: &str, _: &str, _: &str) -> Result<(), String> {
        Err("no OS keyring on this platform".into())
    }
    fn delete(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
}

/// The OS keyring (Secret Service on Linux, Keychain on macOS).
pub fn os_store() -> Box<dyn SecretStore> {
    #[cfg(target_os = "linux")]
    {
        Box::new(ss::SecretServiceStore)
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(keychain::KeychainStore)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Box::new(NoStore)
    }
}

/// The secret for `user`, moved from the old service name the first time it is missing.
pub fn stored_secret(store: &dyn SecretStore, user: &str) -> Result<Option<String>, String> {
    if let Some(v) = store.get(SERVICE, user)? {
        return Ok(Some(v));
    }
    let Some(old) = store.get(OLD_SERVICE, user)? else {
        return Ok(None);
    };
    store.set(SERVICE, user, &old)?;
    // Stored under the new name, so a stale copy left behind is harmless.
    let _ = store.delete(OLD_SERVICE, user);
    Ok(Some(old))
}

/// `env_token` (from `KAIHUMAN_GITHUB_TOKEN`) if set, else the keyring.
pub fn token(env_token: Option<&str>, store: &dyn SecretStore) -> Result<String, String> {
    if let Some(t) = env_token.filter(|t| !t.is_empty()) {
        return Ok(t.to_string());
    }
    match stored_secret(store, USER) {
        Ok(Some(t)) if !t.is_empty() => Ok(t),
        Ok(_) => Err(NOT_LOGGED_IN.into()),
        Err(e) => Err(format!(
            "Could not read the token from the keyring ({e}). Is a Secret Service \
             (gnome-keyring, KeePassXC) running?"
        )),
    }
}

pub fn store_token(store: &dyn SecretStore, token: &str) -> Result<(), String> {
    store.set(SERVICE, USER, token).map_err(|e| {
        format!(
            "Could not store the token in the keyring ({e}). Is a Secret Service \
             (gnome-keyring, KeePassXC) running?"
        )
    })
}

/// Removes the token, the old service's copy too (or the next lookup would move it back).
pub fn forget_token(store: &dyn SecretStore) -> Result<(), String> {
    for service in [SERVICE, OLD_SERVICE] {
        store
            .delete(service, USER)
            .map_err(|e| format!("could not remove the token: {e}"))?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
mod ss {
    use super::SecretStore;
    use secret_service::{EncryptionType, SecretService};
    use std::collections::HashMap;
    use std::future::Future;
    use std::time::Duration;

    const TIMEOUT: Duration = Duration::from_secs(3);
    const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);

    pub struct SecretServiceStore;

    fn attrs<'a>(service: &'a str, user: &'a str) -> HashMap<&'a str, &'a str> {
        HashMap::from([("service", service), ("username", user)])
    }

    async fn limit<T>(
        d: Duration,
        f: impl Future<Output = Result<T, secret_service::Error>>,
    ) -> Result<T, String> {
        match tokio::time::timeout(d, f).await {
            Ok(r) => r.map_err(|e| format!("secret service: {e}")),
            Err(_) => Err(format!("timed out after {} s", d.as_secs())),
        }
    }

    fn run<T>(f: impl Future<Output = Result<T, String>>) -> Result<T, String> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("runtime: {e}"))?
            .block_on(f)
    }

    async fn connect() -> Result<SecretService<'static>, String> {
        limit(TIMEOUT, SecretService::connect(EncryptionType::Dh)).await
    }

    impl SecretStore for SecretServiceStore {
        fn get(&self, service: &str, user: &str) -> Result<Option<String>, String> {
            run(async {
                let ss = connect().await?;
                let mut r = limit(TIMEOUT, ss.search_items(attrs(service, user))).await?;
                if r.unlocked.is_empty() && !r.locked.is_empty() {
                    let col = limit(TIMEOUT, ss.get_default_collection()).await?;
                    limit(PROMPT_TIMEOUT, col.unlock()).await?;
                    r = limit(TIMEOUT, ss.search_items(attrs(service, user))).await?;
                }
                let Some(item) = r.unlocked.first() else {
                    return Ok(None);
                };
                let v = limit(TIMEOUT, item.get_secret()).await?;
                String::from_utf8(v)
                    .map(Some)
                    .map_err(|_| "item is not text".into())
            })
        }

        fn set(&self, service: &str, user: &str, value: &str) -> Result<(), String> {
            run(async {
                let ss = connect().await?;
                let col = limit(TIMEOUT, ss.get_default_collection()).await?;
                if limit(TIMEOUT, col.is_locked()).await? {
                    limit(PROMPT_TIMEOUT, col.unlock()).await?;
                }
                let mut a = attrs(service, user);
                a.insert("target", "default");
                a.insert("application", "rust-keyring");
                let label = format!("{user} @ {service}");
                let create = col.create_item(&label, a, value.as_bytes(), true, "text/plain");
                limit(TIMEOUT, create).await.map(|_| ())
            })
        }

        fn delete(&self, service: &str, user: &str) -> Result<(), String> {
            run(async {
                let ss = connect().await?;
                let r = limit(TIMEOUT, ss.search_items(attrs(service, user))).await?;
                for item in r.unlocked.iter().chain(r.locked.iter()) {
                    limit(TIMEOUT, item.delete()).await?;
                }
                Ok(())
            })
        }
    }
}

#[cfg(target_os = "macos")]
mod keychain {
    use super::SecretStore;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    const NOT_FOUND: i32 = -25300;

    pub struct KeychainStore;

    impl SecretStore for KeychainStore {
        fn get(&self, service: &str, user: &str) -> Result<Option<String>, String> {
            match get_generic_password(service, user) {
                Ok(v) => String::from_utf8(v)
                    .map(Some)
                    .map_err(|_| "item is not text".into()),
                Err(e) if e.code() == NOT_FOUND => Ok(None),
                Err(e) => Err(format!("keychain: error {}", e.code())),
            }
        }
        fn set(&self, service: &str, user: &str, value: &str) -> Result<(), String> {
            set_generic_password(service, user, value.as_bytes())
                .map_err(|e| format!("keychain: error {}", e.code()))
        }
        fn delete(&self, service: &str, user: &str) -> Result<(), String> {
            match delete_generic_password(service, user) {
                Err(e) if e.code() != NOT_FOUND => Err(format!("keychain: error {}", e.code())),
                _ => Ok(()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_wins_then_keyring_then_not_logged_in() {
        let s = MemStore::with(&[(SERVICE, USER, "ring")]);
        assert_eq!(token(Some("env"), &s).unwrap(), "env");
        assert_eq!(token(Some(""), &s).unwrap(), "ring");
        assert_eq!(token(None, &s).unwrap(), "ring");
        assert_eq!(
            token(None, &MemStore::default()).unwrap_err(),
            NOT_LOGGED_IN
        );
        assert!(
            token(None, &NoStore)
                .unwrap_err()
                .contains("Secret Service")
        );
    }

    #[test]
    fn old_service_entry_is_moved_once() {
        let s = MemStore::with(&[(OLD_SERVICE, USER, "old")]);
        assert_eq!(token(None, &s).unwrap(), "old");
        assert_eq!(s.get(SERVICE, USER).unwrap().as_deref(), Some("old"));
        assert_eq!(s.get(OLD_SERVICE, USER).unwrap(), None);
    }

    #[test]
    fn store_and_forget_cover_both_services() {
        let s = MemStore::with(&[(OLD_SERVICE, USER, "old")]);
        store_token(&s, "new").unwrap();
        assert_eq!(token(None, &s).unwrap(), "new");
        forget_token(&s).unwrap();
        assert_eq!(s.get(SERVICE, USER).unwrap(), None);
        assert_eq!(s.get(OLD_SERVICE, USER).unwrap(), None);
        assert!(store_token(&NoStore, "x").unwrap_err().contains("keyring"));
    }
}
