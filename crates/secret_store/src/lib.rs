use agentacle_core::{AgentacleError, Result, SecretStore};
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

mod encrypted;
pub use encrypted::{default_paths, EncryptedSqliteStore};

#[derive(Debug, Clone, Default)]
pub struct MemorySecretStore {
    values: Arc<Mutex<HashMap<String, String>>>,
}

#[async_trait]
impl SecretStore for MemorySecretStore {
    async fn set_secret(&self, reference: &str, value: &str) -> Result<()> {
        self.values
            .lock()
            .map_err(lock_err)?
            .insert(reference.to_string(), value.to_string());
        Ok(())
    }

    async fn get_secret(&self, reference: &str) -> Result<String> {
        self.values
            .lock()
            .map_err(lock_err)?
            .get(reference)
            .cloned()
            .ok_or_else(|| {
                AgentacleError::Secret(format!("secret reference not found: {reference}"))
            })
    }

    async fn delete_secret(&self, reference: &str) -> Result<()> {
        self.values.lock().map_err(lock_err)?.remove(reference);
        Ok(())
    }
}

#[cfg(feature = "keyring-store")]
#[derive(Debug, Clone)]
pub struct SystemSecretStore {
    service: String,
}

#[cfg(feature = "keyring-store")]
impl Default for SystemSecretStore {
    fn default() -> Self {
        Self {
            service: "Agentacle".into(),
        }
    }
}

#[cfg(feature = "keyring-store")]
#[async_trait]
impl SecretStore for SystemSecretStore {
    async fn set_secret(&self, reference: &str, value: &str) -> Result<()> {
        let entry = keyring::Entry::new(&self.service, reference).map_err(secret_err)?;
        entry.set_password(value).map_err(secret_err)
    }

    async fn get_secret(&self, reference: &str) -> Result<String> {
        let entry = keyring::Entry::new(&self.service, reference).map_err(secret_err)?;
        match entry.get_password() {
            Ok(value) => Ok(value),
            Err(err) => {
                // Keys saved before the rename sit under the old service name.
                // Found there, the key is re-saved under the current name so
                // the next read is direct; the old entry is left untouched.
                let legacy = LEGACY_KEYRING_SERVICES.iter().find_map(|service| {
                    keyring::Entry::new(service, reference)
                        .ok()?
                        .get_password()
                        .ok()
                });
                match legacy {
                    Some(value) => {
                        let _ = entry.set_password(&value);
                        Ok(value)
                    }
                    None => Err(secret_err(err)),
                }
            }
        }
    }

    async fn delete_secret(&self, reference: &str) -> Result<()> {
        // A deleted key must not come back through the old-name fallback.
        for service in LEGACY_KEYRING_SERVICES {
            if let Ok(entry) = keyring::Entry::new(service, reference) {
                let _ = entry.delete_credential();
            }
        }
        let entry = keyring::Entry::new(&self.service, reference).map_err(secret_err)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(secret_err(err)),
        }
    }
}

/// Keyring service names used under the product's earlier names.
#[cfg(feature = "keyring-store")]
const LEGACY_KEYRING_SERVICES: &[&str] = &["RuntimeDeck"];

fn lock_err<T>(err: std::sync::PoisonError<T>) -> AgentacleError {
    AgentacleError::Secret(err.to_string())
}

#[cfg(feature = "keyring-store")]
fn secret_err<E: std::fmt::Display>(err: E) -> AgentacleError {
    AgentacleError::Secret(err.to_string())
}

/// A secret store that prefers the OS keyring and automatically degrades to an
/// encrypted SQLite store when the keyring is unavailable.
///
/// The keyring is probed once at construction; if that probe fails (e.g. no
/// Secret Service on a headless Linux box), every operation routes to the
/// encrypted fallback. Per spec §14: `System Keyring ↓ Encrypted SQLite`.
#[cfg(feature = "keyring-store")]
#[derive(Clone)]
pub struct ResilientSecretStore {
    keyring: Option<SystemSecretStore>,
    fallback: EncryptedSqliteStore,
}

#[cfg(feature = "keyring-store")]
impl ResilientSecretStore {
    /// Build the resilient store, probing the keyring for availability.
    pub fn new(db_path: &std::path::Path, key_path: &std::path::Path) -> Result<Self> {
        let fallback = EncryptedSqliteStore::open(db_path, key_path)?;
        let keyring = if keyring_available() {
            Some(SystemSecretStore::default())
        } else {
            None
        };
        Ok(Self { keyring, fallback })
    }

    /// Build using the default data-dir paths for the fallback store.
    pub fn with_defaults() -> Result<Self> {
        let (db, key) = default_paths()?;
        Self::new(&db, &key)
    }

    /// Whether the primary keyring path is active (false = degraded to SQLite).
    pub fn using_keyring(&self) -> bool {
        self.keyring.is_some()
    }
}

#[cfg(feature = "keyring-store")]
#[async_trait]
impl SecretStore for ResilientSecretStore {
    async fn set_secret(&self, reference: &str, value: &str) -> Result<()> {
        if let Some(keyring) = &self.keyring {
            // Trust but verify: some keyring backends report success without
            // actually persisting (e.g. an in-memory mock when no OS backend is
            // compiled in). Read the value back; only treat the keyring as the
            // source of truth if it round-trips. Otherwise fall through to the
            // encrypted SQLite fallback so the secret is never silently lost.
            if keyring.set_secret(reference, value).await.is_ok()
                && matches!(keyring.get_secret(reference).await, Ok(v) if v == value)
            {
                return Ok(());
            }
        }
        self.fallback.set_secret(reference, value).await
    }

    async fn get_secret(&self, reference: &str) -> Result<String> {
        if let Some(keyring) = &self.keyring {
            if let Ok(value) = keyring.get_secret(reference).await {
                return Ok(value);
            }
        }
        self.fallback.get_secret(reference).await
    }

    async fn delete_secret(&self, reference: &str) -> Result<()> {
        if let Some(keyring) = &self.keyring {
            let _ = keyring.delete_secret(reference).await;
        }
        // Always clear the fallback too, so a secret never lingers.
        self.fallback.delete_secret(reference).await
    }
}

/// Probe whether the OS keyring is usable by writing and reading back a marker.
#[cfg(feature = "keyring-store")]
fn keyring_available() -> bool {
    let probe = match keyring::Entry::new("Agentacle", "__probe__") {
        Ok(e) => e,
        Err(_) => return false,
    };
    if probe.set_password("ok").is_err() {
        return false;
    }
    let ok = probe.get_password().map(|v| v == "ok").unwrap_or(false);
    let _ = probe.delete_credential();
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn memory_store_round_trips_secret() {
        let store = MemorySecretStore::default();
        store
            .set_secret("account:test:api_key", "TEST_SECRET_VALUE")
            .await
            .unwrap();
        assert_eq!(
            store.get_secret("account:test:api_key").await.unwrap(),
            "TEST_SECRET_VALUE"
        );
        store.delete_secret("account:test:api_key").await.unwrap();
        assert!(store.get_secret("account:test:api_key").await.is_err());
    }

    #[tokio::test]
    async fn memory_delete_is_idempotent() {
        let store = MemorySecretStore::default();
        store
            .delete_secret("account:missing:api_key")
            .await
            .unwrap();
    }

    /// Regression: a secret written through the resilient store MUST be
    /// readable afterwards. This previously failed when the `keyring` crate had
    /// no OS backend enabled — `set_secret` reported success via the in-memory
    /// mock, but the value was never persisted and never fell back to the
    /// encrypted SQLite store.
    #[cfg(feature = "keyring-store")]
    #[tokio::test]
    async fn resilient_store_persists_and_reads_back() {
        let store = ResilientSecretStore::with_defaults().expect("open resilient store");
        let reference = "instance:regression:api_key";
        store
            .set_secret(reference, "regression-secret-123")
            .await
            .expect("set_secret");
        assert_eq!(
            store.get_secret(reference).await.expect("get_secret"),
            "regression-secret-123",
            "secret must round-trip; keyring backend or fallback not persisting"
        );
        let _ = store.delete_secret(reference).await;
    }
}
