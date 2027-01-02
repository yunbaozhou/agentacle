//! Local, versioned configuration snapshots. Credentials never leave secret_store.
use rusqlite::{Connection, TransactionBehavior};
use std::path::{Path, PathBuf};

const COPY: &str = "
CREATE TABLE snap.provider_instances AS SELECT * FROM main.provider_instances;
CREATE TABLE snap.models AS SELECT * FROM main.models;
CREATE TABLE snap.runtimes AS SELECT * FROM main.runtimes;
CREATE TABLE snap.project_plans AS SELECT * FROM main.project_plans;
";

fn folder(base: &Path) -> PathBuf {
    base.join("snapshots")
}

fn restore_path(base: &Path, name: &str) -> Result<PathBuf, String> {
    let stamp = name.strip_suffix(".sqlite3").ok_or("Invalid snapshot")?;
    if stamp.is_empty() || !stamp.bytes().all(|v| v.is_ascii_digit() || v == b'-') {
        return Err("Invalid snapshot".into());
    }
    let path = folder(base).join(name);
    if !path.is_file() || path.is_symlink() {
        return Err("Missing snapshot".into());
    }
    Ok(path)
}

fn snapshot(base: &Path, source: Option<&str>) -> Result<String, String> {
    let dir = folder(base);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut conn = Connection::open_with_flags(
        base.join("agentacle_v2.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )
    .map_err(|e| e.to_string())?;
    conn.execute_batch("PRAGMA trusted_schema=OFF")
        .map_err(|e| e.to_string())?;
    let backup = tempfile::NamedTempFile::new_in(&dir).map_err(|e| e.to_string())?;
    let pending = backup.into_temp_path();
    conn.execute(
        "ATTACH DATABASE ?1 AS snap",
        [pending.to_string_lossy().as_ref()],
    )
    .map_err(|e| e.to_string())?;
    if let Some(name) = source {
        let path = restore_path(base, name)?;
        conn.execute(
            "ATTACH DATABASE ?1 AS saved",
            [path.to_string_lossy().as_ref()],
        )
        .map_err(|e| e.to_string())?;
        let result: String = conn
            .query_row("PRAGMA saved.quick_check", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if result != "ok" {
            return Err("Invalid snapshot".into());
        }
    }

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    tx.execute_batch(COPY).map_err(|e| e.to_string())?;
    if source.is_some() {
        // Never bind a stored credential to a new address during restore.
        let invalid: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM saved.provider_instances s
             WHERE NOT EXISTS(SELECT 1 FROM main.provider_instances p
             WHERE p.id=s.id AND p.base_url=s.base_url AND p.key_ref=s.key_ref
             AND p.headers_ref IS s.headers_ref AND p.agent_id=s.agent_id))
             OR EXISTS(SELECT 1 FROM saved.runtimes r
             WHERE NOT EXISTS(SELECT 1 FROM saved.provider_instances s
                 JOIN main.provider_instances p ON p.id=s.id
                 WHERE p.id=r.provider_instance_id AND (
                   (p.agent_ids_json IS NULL AND p.agent_id=r.agent_id)
                   OR EXISTS(SELECT 1 FROM json_each(p.agent_ids_json) WHERE value=r.agent_id))))
             OR EXISTS(SELECT 1 FROM saved.project_plans a WHERE NOT EXISTS(
              SELECT 1 FROM saved.runtimes r WHERE r.id=a.runtime_id AND r.agent_id=a.agent_id))",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if invalid {
            return Err("Snapshot connections or runtime references no longer match".into());
        }
        // Keep live connections and current credentials. Restore the plan graph together.
        tx.execute_batch("
            DELETE FROM main.project_plans;
            DELETE FROM main.runtimes;
            DELETE FROM main.models WHERE provider_instance_id IN (SELECT id FROM saved.provider_instances);
            INSERT INTO main.models SELECT * FROM saved.models;
            INSERT INTO main.runtimes SELECT * FROM saved.runtimes;
            INSERT INTO main.project_plans SELECT * FROM saved.project_plans;
        ").map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    drop(conn);
    let pending = pending.keep().map_err(|e| e.to_string())?;
    let dest = dir.join(format!(
        "{}.sqlite3",
        chrono::Utc::now().format("%Y%m%d-%H%M%S-%f")
    ));
    std::fs::rename(&pending, &dest)
        .map_err(|e| format!("Recovery file retained at {}: {e}", pending.display()))?;
    Ok(dest.to_string_lossy().into_owned())
}

#[tauri::command]
pub async fn export_data() -> Result<String, String> {
    snapshot(&crate::data_dir()?, None)
}

#[tauri::command]
pub async fn snapshots() -> Result<Vec<String>, String> {
    let base = crate::data_dir()?;
    let dir = folder(&base);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut list: Vec<String> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter_map(|f| f.file_name().into_string().ok())
        .filter(|name| restore_path(&base, name).is_ok())
        .collect();
    list.sort_unstable_by(|a, b| b.cmp(a));
    Ok(list)
}

#[tauri::command]
pub async fn import_data(name: String) -> Result<(), String> {
    snapshot(&crate::data_dir()?, Some(&name))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_is_atomic_and_keeps_history_out_of_snapshots() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Connection::open(tmp.path().join("agentacle_v2.sqlite3")).unwrap();
        db.execute_batch(
            "
            CREATE TABLE provider_instances(id,agent_id,base_url,key_ref,headers_ref,agent_ids_json);
            CREATE TABLE models(id);
            ALTER TABLE models ADD COLUMN provider_instance_id;
            CREATE TABLE runtimes(id PRIMARY KEY,provider_instance_id,agent_id);
            CREATE TABLE project_plans(runtime_id,agent_id);
            CREATE TABLE request_logs(id);
            INSERT INTO provider_instances VALUES(1,2,'localhost','ref',null,null);
            INSERT INTO runtimes VALUES(1,1,2);
        ",
        )
        .unwrap();
        let saved = PathBuf::from(snapshot(tmp.path(), None).unwrap());
        let name = saved.file_name().unwrap().to_str().unwrap();
        let snap = Connection::open(&saved).unwrap();
        assert!(snap.prepare("SELECT * FROM request_logs").is_err());
        db.execute("UPDATE runtimes SET id=2", []).unwrap();
        assert!(snapshot(tmp.path(), Some("../bad")).is_err());
        snap.execute("INSERT INTO runtimes SELECT * FROM runtimes", [])
            .unwrap();
        assert!(snapshot(tmp.path(), Some(name)).is_err());
        let current = || {
            db.query_row("SELECT id FROM runtimes", [], |r| r.get::<_, i64>(0))
                .unwrap()
        };
        assert_eq!(current(), 2);
        snap.execute("DELETE FROM runtimes WHERE rowid=2", [])
            .unwrap();
        snapshot(tmp.path(), Some(name)).unwrap();
        assert_eq!(current(), 1);
    }
}
