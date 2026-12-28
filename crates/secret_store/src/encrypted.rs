//! Encrypted SQLite secret store: the degraded fallback used when the OS keyring
//! is unavailable (headless Linux without Secret Service, locked keychain, …).
//!
//! Secrets are encrypted with AES-256-GCM. The master key is a random 32 bytes
//! generated once and stored in a sidecar file in the app data dir. This is a
//! *fallback* — the keyring path ([`crate::SystemSecretStore`]) remains the
//! secure default; this keeps the app usable when it isn't available.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use agentacle_core::{AgentacleError, Result, SecretStore};
use async_trait::async_trait;
use base64::Engine;
use rand::RngCore;
use rusqlite::{params, Connection};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct EncryptedSqliteStore {
    connection: Arc<Mutex<Connection>>,
    cipher: Arc<Aes256Gcm>,
}

impl EncryptedSqliteStore {
    /// Open (or create) the encrypted store at `db_path`, deriving the master
    /// key from `key_path` (created with fresh random bytes if absent).
    pub fn open(db_path: &Path, key_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(io_err)?;
        }
        let key_bytes = load_or_create_key(key_path)?;
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key_bytes));

        let connection = Connection::open(db_path).map_err(storage_err)?;
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS secrets (
                   key_ref TEXT PRIMARY KEY,
                   encrypted_value TEXT NOT NULL,
                   nonce TEXT NOT NULL,
                   created_at TEXT NOT NULL,
                   updated_at TEXT NOT NULL
                 );",
            )
            .map_err(storage_err)?;

        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            cipher: Arc::new(cipher),
        })
    }

    /// In-memory variant for tests: random key, in-memory DB.
    pub fn in_memory() -> Result<Self> {
        let mut key_bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut key_bytes);
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key_bytes));
        let connection = Connection::open_in_memory().map_err(storage_err)?;
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS secrets (
                   key_ref TEXT PRIMARY KEY,
                   encrypted_value TEXT NOT NULL,
                   nonce TEXT NOT NULL,
                   created_at TEXT NOT NULL,
                   updated_at TEXT NOT NULL
                 );",
            )
            .map_err(storage_err)?;
        Ok(Self {
            connection: Arc::new(Mutex::new(connection)),
            cipher: Arc::new(cipher),
        })
    }
}

#[async_trait]
impl SecretStore for EncryptedSqliteStore {
    async fn set_secret(&self, reference: &str, value: &str) -> Result<()> {
        let mut nonce_bytes = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = self
            .cipher
            .encrypt(nonce, value.as_bytes())
            .map_err(|err| AgentacleError::Secret(format!("encrypt failed: {err}")))?;

        let b64 = base64::engine::general_purpose::STANDARD;
        let enc = b64.encode(ciphertext);
        let nonce_b64 = b64.encode(nonce_bytes);
        let now = chrono::Utc::now().to_rfc3339();

        let conn = self.connection.lock().map_err(lock_err)?;
        conn.execute(
            "INSERT INTO secrets (key_ref, encrypted_value, nonce, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT(key_ref) DO UPDATE SET
               encrypted_value = excluded.encrypted_value,
               nonce = excluded.nonce,
               updated_at = excluded.updated_at",
            params![reference, enc, nonce_b64, now],
        )
        .map_err(storage_err)?;
        Ok(())
    }

    async fn get_secret(&self, reference: &str) -> Result<String> {
        let conn = self.connection.lock().map_err(lock_err)?;
        let (enc, nonce_b64): (String, String) = conn
            .query_row(
                "SELECT encrypted_value, nonce FROM secrets WHERE key_ref = ?1",
                params![reference],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|err| match err {
                rusqlite::Error::QueryReturnedNoRows => {
                    AgentacleError::Secret(format!("secret reference not found: {reference}"))
                }
                other => storage_err(other),
            })?;
        drop(conn);

        let b64 = base64::engine::general_purpose::STANDARD;
        let ciphertext = b64
            .decode(enc)
            .map_err(|err| AgentacleError::Secret(format!("decode failed: {err}")))?;
        let nonce_bytes = b64
            .decode(nonce_b64)
            .map_err(|err| AgentacleError::Secret(format!("nonce decode failed: {err}")))?;
        let nonce = Nonce::from_slice(&nonce_bytes);
        let plaintext = self
            .cipher
            .decrypt(nonce, ciphertext.as_ref())
            .map_err(|err| AgentacleError::Secret(format!("decrypt failed: {err}")))?;
        String::from_utf8(plaintext)
            .map_err(|err| AgentacleError::Secret(format!("utf8 failed: {err}")))
    }

    async fn delete_secret(&self, reference: &str) -> Result<()> {
        let conn = self.connection.lock().map_err(lock_err)?;
        conn.execute("DELETE FROM secrets WHERE key_ref = ?1", params![reference])
            .map_err(storage_err)?;
        Ok(())
    }
}

/// Load the 32-byte master key from `key_path`, creating it with fresh random
/// bytes (base64) if absent.
fn load_or_create_key(key_path: &Path) -> Result<[u8; 32]> {
    let b64 = base64::engine::general_purpose::STANDARD;
    if key_path.exists() {
        let raw = std::fs::read_to_string(key_path).map_err(io_err)?;
        let bytes = b64
            .decode(raw.trim())
            .map_err(|err| AgentacleError::Secret(format!("key decode failed: {err}")))?;
        if bytes.len() != 32 {
            return Err(AgentacleError::Secret("master key has wrong length".into()));
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&bytes);
        return Ok(key);
    }
    let mut key = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut key);
    if let Some(parent) = key_path.parent() {
        std::fs::create_dir_all(parent).map_err(io_err)?;
    }
    std::fs::write(key_path, b64.encode(key)).map_err(io_err)?;
    Ok(key)
}

/// Default location of the encrypted secrets DB and its master key.
pub fn default_paths() -> Result<(PathBuf, PathBuf)> {
    let base = dirs::data_dir()
        .ok_or_else(|| AgentacleError::Io("system data directory not found".into()))?
        .join("Agentacle");
    Ok((base.join("secrets.sqlite3"), base.join("secrets.key")))
}

fn lock_err<T>(err: std::sync::PoisonError<T>) -> AgentacleError {
    AgentacleError::Secret(err.to_string())
}

fn storage_err<E: std::fmt::Display>(err: E) -> AgentacleError {
    AgentacleError::Storage(err.to_string())
}

fn io_err<E: std::fmt::Display>(err: E) -> AgentacleError {
    AgentacleError::Io(err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn round_trips_encrypted_secret() {
        let store = EncryptedSqliteStore::in_memory().unwrap();
        store
            .set_secret("instance:1:api_key", "sk-secret")
            .await
            .unwrap();
        assert_eq!(
            store.get_secret("instance:1:api_key").await.unwrap(),
            "sk-secret"
        );
        store.delete_secret("instance:1:api_key").await.unwrap();
        assert!(store.get_secret("instance:1:api_key").await.is_err());
    }

    #[tokio::test]
    async fn persists_across_reopen_with_same_key() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("secrets.sqlite3");
        let key = dir.path().join("secrets.key");

        {
            let store = EncryptedSqliteStore::open(&db, &key).unwrap();
            store.set_secret("k", "v").await.unwrap();
        }
        // Reopen with the same key file → secret still decryptable.
        let store = EncryptedSqliteStore::open(&db, &key).unwrap();
        assert_eq!(store.get_secret("k").await.unwrap(), "v");
    }

    #[tokio::test]
    async fn stored_value_is_not_plaintext() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("secrets.sqlite3");
        let key = dir.path().join("secrets.key");
        let store = EncryptedSqliteStore::open(&db, &key).unwrap();
        store.set_secret("k", "PLAINTEXT_SECRET").await.unwrap();

        // The raw DB bytes must not contain the plaintext.
        let raw = std::fs::read(&db).unwrap();
        let needle = b"PLAINTEXT_SECRET";
        assert!(
            !raw.windows(needle.len()).any(|w| w == needle),
            "plaintext secret leaked into the DB file"
        );
    }
}
