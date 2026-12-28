//! Carrying data over from the product's earlier names.
//!
//! The app was called AgentHub, then RuntimeDeck, and is now Agentacle. Each
//! rename moved the data directory, the home directory and the database file
//! names. This module is the one place that knows the old names, so the
//! desktop app and `agt` migrate identically and neither has to guess.

use std::fs;
use std::path::{Path, PathBuf};

/// Directory under the system data dir: `{data_dir}/Agentacle`.
pub const APP_DIR: &str = "Agentacle";
/// Directory under the user's home: `~/.agentacle`.
pub const HOME_DIR: &str = ".agentacle";
/// File-name stem of the databases: `agentacle_v2.sqlite3`.
pub const DB_STEM: &str = "agentacle";

/// One earlier name of the product.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LegacyName {
    pub app_dir: &'static str,
    pub home_dir: &'static str,
    pub db_stem: &'static str,
}

/// Earlier names, newest first. The newest one that left data behind wins.
pub const LEGACY_NAMES: &[LegacyName] = &[
    LegacyName {
        app_dir: "RuntimeDeck",
        home_dir: ".runtimedeck",
        db_stem: "runtimedeck",
    },
    LegacyName {
        app_dir: "AgentHub",
        home_dir: ".agenthub",
        db_stem: "agenthub",
    },
];

/// Where the operating system keeps things; callers pass `dirs::*()`.
#[derive(Debug, Clone, Default)]
pub struct Roots {
    pub data_dir: Option<PathBuf>,
    pub data_local_dir: Option<PathBuf>,
    pub home_dir: Option<PathBuf>,
}

/// Copy data left by an earlier name into the current locations.
///
/// Runs once per legacy name (a sentinel file in the new data directory marks
/// it done) and only ever copies: the old directories stay where they are, so
/// rolling back to the old build still works. Files that already exist in the
/// new location are kept, except a database that is smaller than the old one,
/// which is an empty database created before the migration got to run.
///
/// Returns the legacy name that was migrated, if any.
pub fn migrate(roots: &Roots) -> Option<LegacyName> {
    let data_dir = roots.data_dir.as_deref()?;
    let new_dir = data_dir.join(APP_DIR);
    let legacy = LEGACY_NAMES
        .iter()
        .copied()
        .find(|name| data_dir.join(name.app_dir).is_dir())?;
    let sentinel = new_dir.join(format!(".migrated_from_{}", legacy.db_stem));
    if sentinel.exists() {
        return None;
    }

    copy_tree(&data_dir.join(legacy.app_dir), &new_dir, legacy, &["logs"]);

    // Windows keeps a second, non-roaming directory.
    if let Some(local) = roots.data_local_dir.as_deref() {
        if local != data_dir && local.join(legacy.app_dir).is_dir() {
            copy_tree(
                &local.join(legacy.app_dir),
                &local.join(APP_DIR),
                legacy,
                &["logs"],
            );
        }
    }

    // Backups and integration snapshots live in the home directory. `bin`
    // holds the old shims and CLI, which the new install replaces.
    if let Some(home) = roots.home_dir.as_deref() {
        let old_home = home.join(legacy.home_dir);
        if old_home.is_dir() {
            copy_tree(&old_home, &home.join(HOME_DIR), legacy, &["bin"]);
        }
    }

    let _ = fs::create_dir_all(&new_dir);
    let _ = fs::write(&sentinel, "1");
    Some(legacy)
}

/// The database name under `legacy` that corresponds to a current file name,
/// e.g. `runtimedeck_v2.sqlite3-wal` for `agentacle_v2.sqlite3-wal`.
fn current_name(file_name: &str, legacy: LegacyName) -> String {
    for suffix in ["_v2.sqlite3", ".sqlite3"] {
        let old = format!("{}{suffix}", legacy.db_stem);
        if let Some(rest) = file_name.strip_prefix(&old) {
            // Only the database itself and its `-wal` / `-shm` sidecars.
            if rest.is_empty() || rest.starts_with('-') {
                return format!("{DB_STEM}{suffix}{rest}");
            }
        }
    }
    file_name.to_string()
}

fn is_database(file_name: &str) -> bool {
    file_name.ends_with(".sqlite3")
}

/// Best-effort recursive copy; errors on single files are skipped.
fn copy_tree(src: &Path, dst: &Path, legacy: LegacyName, skip_top_level: &[&str]) {
    let Ok(entries) = fs::read_dir(src) else {
        return;
    };
    let _ = fs::create_dir_all(dst);
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if skip_top_level.contains(&name.as_str()) {
            continue;
        }
        let from = entry.path();
        if from.is_dir() {
            copy_tree(&from, &dst.join(&name), legacy, &[]);
            continue;
        }
        let to = dst.join(current_name(&name, legacy));
        let replace_empty_database = is_database(&name) && to.exists() && len(&from) > len(&to);
        if !to.exists() || replace_empty_database {
            let _ = fs::copy(&from, &to);
        }
    }
}

/// Copy `src` to `dst` when `src` is a directory and `dst` does not exist yet.
/// Returns whether anything was copied. Used for folders that have no file
/// renames inside them, such as the WebView profile.
pub fn copy_dir_if_absent(src: &Path, dst: &Path) -> bool {
    if !src.is_dir() || dst.exists() {
        return false;
    }
    copy_plain(src, dst);
    true
}

fn copy_plain(src: &Path, dst: &Path) {
    let Ok(entries) = fs::read_dir(src) else {
        return;
    };
    let _ = fs::create_dir_all(dst);
    for entry in entries.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_plain(&from, &to);
        } else {
            let _ = fs::copy(&from, &to);
        }
    }
}

fn len(path: &Path) -> u64 {
    path.metadata().map(|meta| meta.len()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots(base: &Path) -> Roots {
        Roots {
            data_dir: Some(base.join("data")),
            data_local_dir: Some(base.join("local")),
            home_dir: Some(base.join("home")),
        }
    }

    fn write(path: &Path, content: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    #[test]
    fn carries_runtimedeck_data_over_and_renames_databases() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let old = base.join("data").join("RuntimeDeck");
        write(&old.join("runtimedeck_v2.sqlite3"), "database");
        write(&old.join("runtimedeck_v2.sqlite3-wal"), "wal");
        write(&old.join("secrets.key"), "key");
        write(&old.join("gateway.token"), "token");
        write(&old.join("logs").join("desktop.log"), "noise");
        write(
            &base
                .join("local")
                .join("RuntimeDeck")
                .join("cache")
                .join("state.json"),
            "{}",
        );
        write(
            &base
                .join("home")
                .join(".runtimedeck")
                .join("backups")
                .join("a.json"),
            "{}",
        );
        write(
            &base
                .join("home")
                .join(".runtimedeck")
                .join("bin")
                .join("rtd.cmd"),
            "old shim",
        );

        let migrated = migrate(&roots(base)).expect("migrates");
        assert_eq!(migrated.app_dir, "RuntimeDeck");

        let new = base.join("data").join("Agentacle");
        assert_eq!(
            fs::read_to_string(new.join("agentacle_v2.sqlite3")).unwrap(),
            "database"
        );
        assert_eq!(
            fs::read_to_string(new.join("agentacle_v2.sqlite3-wal")).unwrap(),
            "wal"
        );
        assert_eq!(
            fs::read_to_string(new.join("gateway.token")).unwrap(),
            "token"
        );
        assert!(new.join("secrets.key").exists());
        assert!(!new.join("logs").exists());
        assert!(base
            .join("local")
            .join("Agentacle")
            .join("cache")
            .join("state.json")
            .exists());
        assert!(base
            .join("home")
            .join(".agentacle")
            .join("backups")
            .join("a.json")
            .exists());
        assert!(!base.join("home").join(".agentacle").join("bin").exists());
        // The old data is left in place.
        assert!(old.join("runtimedeck_v2.sqlite3").exists());
    }

    #[test]
    fn runs_once_and_never_overwrites_newer_data() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let old = base.join("data").join("RuntimeDeck");
        write(&old.join("runtimedeck_v2.sqlite3"), "old database");
        write(&old.join("preferences.json"), "old");
        assert!(migrate(&roots(base)).is_some());

        let new = base.join("data").join("Agentacle");
        write(&new.join("preferences.json"), "edited after migration");
        write(
            &old.join("runtimedeck_v2.sqlite3"),
            "old database that kept growing",
        );
        assert!(migrate(&roots(base)).is_none());
        assert_eq!(
            fs::read_to_string(new.join("preferences.json")).unwrap(),
            "edited after migration"
        );
        assert_eq!(
            fs::read_to_string(new.join("agentacle_v2.sqlite3")).unwrap(),
            "old database"
        );
    }

    #[test]
    fn replaces_an_empty_database_created_before_migration() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        write(
            &base
                .join("data")
                .join("RuntimeDeck")
                .join("runtimedeck_v2.sqlite3"),
            "real data",
        );
        write(
            &base
                .join("data")
                .join("Agentacle")
                .join("agentacle_v2.sqlite3"),
            "",
        );
        write(
            &base.join("data").join("Agentacle").join("preferences.json"),
            "keep",
        );

        migrate(&roots(base));
        let new = base.join("data").join("Agentacle");
        assert_eq!(
            fs::read_to_string(new.join("agentacle_v2.sqlite3")).unwrap(),
            "real data"
        );
        assert_eq!(
            fs::read_to_string(new.join("preferences.json")).unwrap(),
            "keep"
        );
    }

    #[test]
    fn prefers_the_newest_legacy_name_and_falls_back_to_agenthub() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        write(
            &base
                .join("data")
                .join("AgentHub")
                .join("agenthub_v2.sqlite3"),
            "oldest",
        );
        assert_eq!(migrate(&roots(base)).unwrap().app_dir, "AgentHub");
        let new = base.join("data").join("Agentacle");
        assert_eq!(
            fs::read_to_string(new.join("agentacle_v2.sqlite3")).unwrap(),
            "oldest"
        );

        let other = tempfile::tempdir().unwrap();
        let base = other.path();
        write(
            &base
                .join("data")
                .join("AgentHub")
                .join("agenthub_v2.sqlite3"),
            "oldest",
        );
        write(
            &base
                .join("data")
                .join("RuntimeDeck")
                .join("runtimedeck_v2.sqlite3"),
            "newer",
        );
        assert_eq!(migrate(&roots(base)).unwrap().app_dir, "RuntimeDeck");
        let new = base.join("data").join("Agentacle");
        assert_eq!(
            fs::read_to_string(new.join("agentacle_v2.sqlite3")).unwrap(),
            "newer"
        );
    }

    #[test]
    fn copies_a_plain_directory_only_when_the_target_is_missing() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        write(
            &base
                .join("old")
                .join("EBWebView")
                .join("Local Storage")
                .join("db"),
            "names",
        );
        assert!(copy_dir_if_absent(&base.join("old"), &base.join("new")));
        assert_eq!(
            fs::read_to_string(
                base.join("new")
                    .join("EBWebView")
                    .join("Local Storage")
                    .join("db")
            )
            .unwrap(),
            "names"
        );
        write(&base.join("old").join("later"), "x");
        assert!(!copy_dir_if_absent(&base.join("old"), &base.join("new")));
        assert!(!base.join("new").join("later").exists());
        assert!(!copy_dir_if_absent(
            &base.join("missing"),
            &base.join("other")
        ));
    }

    #[test]
    fn does_nothing_without_legacy_data() {
        let temp = tempfile::tempdir().unwrap();
        assert!(migrate(&roots(temp.path())).is_none());
        assert!(!temp.path().join("data").join("Agentacle").exists());
    }
}
