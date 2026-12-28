//! Only the index and a new Agentacle-owned profile are mutable. Never open
//! another profile's credentials or replace a user's configuration directory.
use super::{json, AgentacleError, BackupManager, JsonAgentAdapter, Result, Value};
use std::{fs, io::Write, path::Path};

const ID: &str = "claude-desktop";
const INDEX: &str = "_meta.json";

fn conflict() -> AgentacleError {
    AgentacleError::Validation("Claude Desktop profile changed or unsupported".into())
}

fn io_error(_: std::io::Error) -> AgentacleError {
    AgentacleError::Io("Claude Desktop profile".into())
}

fn check_path(path: &Path, directory: bool) -> Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        other => other.map_err(io_error)?,
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(conflict());
        }
    }
    if meta.is_symlink()
        || !(if directory {
            meta.is_dir()
        } else {
            meta.is_file()
        })
    {
        return Err(conflict());
    }
    Ok(true)
}

fn read(path: &Path) -> Result<Option<String>> {
    check_path(path, false)?
        .then(|| fs::read_to_string(path).map_err(io_error))
        .transpose()
}

fn parse(text: &str) -> Result<Value> {
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| conflict())
}

fn profile_matches(actual: &Value, expected: &Value) -> bool {
    if !actual.is_object() || !expected.is_object() {
        return false;
    }
    let actual_key = actual["inferenceGatewayApiKey"].as_str().unwrap_or("");
    let expected_has_key = expected.get("inferenceGatewayApiKey").is_some();
    let mut actual = actual.clone();
    let mut expected = expected.clone();
    actual["inferenceGatewayApiKey"] = Value::String(String::new());
    expected["inferenceGatewayApiKey"] = Value::String(String::new());
    !actual_key.trim().is_empty() && expected_has_key && actual == expected
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn activate(original: Option<&str>, id: &str) -> Result<Value> {
    if !valid_id(id) {
        return Err(conflict());
    }
    let mut index = match original {
        Some(text) => parse(text)?,
        None => json!({"entries":[]}),
    };
    if index.get("version").is_some() || index.get("schemaVersion").is_some() {
        return Err(conflict());
    }
    let previous = index["appliedId"].clone();
    let rows = index
        .get_mut("entries")
        .and_then(Value::as_array_mut)
        .ok_or_else(conflict)?;
    let mut ids = std::collections::HashSet::new();
    for entry in rows.iter() {
        let key = entry["id"]
            .as_str()
            .filter(|s| valid_id(s))
            .ok_or_else(conflict)?;
        if !entry["name"].is_string()
            || !ids.insert(key.to_ascii_lowercase())
            || key.eq_ignore_ascii_case(id)
        {
            return Err(conflict());
        }
    }
    if !previous.is_null()
        && !previous
            .as_str()
            .is_some_and(|s| ids.contains(&s.to_ascii_lowercase()))
    {
        return Err(conflict());
    }
    rows.push(json!({"id":id, "name":"Agentacle"}));
    index["appliedId"] = json!(id);
    Ok(index)
}

struct Change<'a> {
    path: &'a Path,
    before: Option<&'a str>,
    after: Option<&'a str>,
}

impl Change<'_> {
    fn replace(&self, from: Option<&str>, to: Option<&str>) -> Result<()> {
        let staged = if let Some(value) = to {
            let mut file =
                tempfile::NamedTempFile::new_in(self.path.parent().ok_or_else(conflict)?)
                    .map_err(io_error)?;
            file.write_all(value.as_bytes()).map_err(io_error)?;
            file.as_file().sync_all().map_err(io_error)?;
            Some(file)
        } else {
            None
        };
        if read(self.path)?.as_deref() != from {
            return Err(conflict());
        }
        match staged {
            Some(temp) if from.is_none() => temp
                .persist_noclobber(self.path)
                .map(|_| ())
                .map_err(|e| io_error(e.error)),
            Some(temp) => temp
                .persist(self.path)
                .map(|_| ())
                .map_err(|e| io_error(e.error)),
            None => fs::remove_file(self.path).map_err(io_error),
        }
    }
}

fn commit(changes: &[Change<'_>]) -> Result<()> {
    let mut written = 0;
    let result = (|| {
        for change in changes {
            if change.before != change.after {
                change.replace(change.before, change.after)?;
            }
            written += 1;
        }
        for change in changes {
            if read(change.path)?.as_deref() != change.after {
                return Err(conflict());
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let mut failed = false;
        for change in changes[..written].iter().rev() {
            if change.before != change.after && change.replace(change.after, change.before).is_err()
            {
                failed = true;
            }
        }
        if failed {
            return Err(AgentacleError::Storage(
                "Claude Desktop backup recovery required".into(),
            ));
        }
    }
    result
}

impl JsonAgentAdapter {
    pub fn claude_desktop() -> Result<Self> {
        Ok(Self::new(ID, BackupManager::default_root()?))
    }

    /// Return whether the owned profile is selected. Keep the first index
    /// across resyncs so restore never points back to an older Agentacle copy.
    pub fn claude_desktop_profile(
        &self,
        dir: &Path,
        data: &Path,
        action: &str,
        new_id: &str,
        config: Option<&Value>,
    ) -> Result<bool> {
        if self.agent_id != ID || !matches!(action, "apply" | "restore" | "status") {
            return Err(conflict());
        }
        check_path(dir.parent().ok_or_else(conflict)?, true)?;
        let exists = check_path(dir, true)?;
        check_path(data, true)?;
        let index_path = dir.join(INDEX);
        let state_path = data.join("claude-desktop-state.json");
        let index = read(&index_path)?;
        let state = read(&state_path)?;
        let saved = state.as_deref().map(parse).transpose()?;
        let (id, original) = match &saved {
            Some(s) => {
                let old = match s.get("original") {
                    Some(Value::Null) => None,
                    Some(Value::String(text)) => Some(text.as_str()),
                    _ => return Err(conflict()),
                };
                (s["id"].as_str().ok_or_else(conflict)?, old)
            }
            None => (new_id, index.as_deref()),
        };
        if index.is_none() && exists && fs::read_dir(dir).map_err(io_error)?.next().is_some() {
            return Err(conflict());
        }
        let active = activate(original, id)?;
        let path = dir.join(format!("{id}.json"));
        let profile = read(&path)?;
        if let Some(s) = &saved {
            if parse(index.as_deref().ok_or_else(conflict)?)? != active
                || !profile_matches(
                    &parse(profile.as_deref().ok_or_else(conflict)?)?,
                    &s["profile"],
                )
            {
                return Err(conflict());
            }
        } else if profile.is_some() || action == "restore" {
            return Err(conflict());
        }
        if action == "status" {
            return Ok(saved.is_some());
        }
        if let Some(old_id) = original
            .map(parse)
            .transpose()?
            .as_ref()
            .and_then(|v| v["appliedId"].as_str())
        {
            if !check_path(&dir.join(format!("{old_id}.json")), false)? {
                return Err(conflict());
            }
        }
        let apply = action == "apply";
        let (next_profile, next_index, next_state) = if apply {
            let config = config.ok_or_else(conflict)?;
            if !config["inferenceGatewayApiKey"]
                .as_str()
                .is_some_and(|v| !v.trim().is_empty())
                || config["inferenceProvider"] != "gateway"
                || !config["inferenceGatewayBaseUrl"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("http://127.0.0.1:"))
                    .and_then(|s| s.parse::<u16>().ok())
                    .is_some_and(|p| p > 0)
            {
                return Err(conflict());
            }
            let mut saved_profile = config.clone();
            saved_profile["inferenceGatewayApiKey"] = Value::String(String::new());
            let next = json!({"id":id, "original":original, "profile":saved_profile});
            (
                Some(config.to_string()),
                Some(active.to_string()),
                Some(next.to_string()),
            )
        } else {
            (None, original.map(str::to_owned), None)
        };
        let snapshot = tempfile::tempdir().map_err(io_error)?;
        for (name, content) in [
            (INDEX, &index),
            ("profile.json", &profile),
            ("state.json", &state),
        ] {
            if let Some(text) = content {
                fs::write(snapshot.path().join(name), text).map_err(io_error)?;
            }
        }
        fs::write(
            snapshot.path().join("manifest.json"),
            json!({"id":id, "hadIndex":index.is_some()}).to_string(),
        )
        .map_err(io_error)?;
        self.config_manager.backup(ID, snapshot.path())?;
        fs::create_dir_all(dir).map_err(io_error)?;
        fs::create_dir_all(data).map_err(io_error)?;
        let file = Change {
            path: &path,
            before: profile.as_deref(),
            after: next_profile.as_deref(),
        };
        let meta = Change {
            path: &index_path,
            before: index.as_deref(),
            after: next_index.as_deref(),
        };
        let record = Change {
            path: &state_path,
            before: state.as_deref(),
            after: next_state.as_deref(),
        };
        // Select only a complete profile. On restore, deselect it before removal.
        if apply {
            commit(&[file, record, meta])?;
        } else {
            commit(&[meta, file, record])?;
        }
        Ok(apply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const OWN: &str = "00000000-1111-4222-8333-444444444444";
    const PREV: &str = "01234567-1234-4234-8234-123456789012";

    fn profile(model: &str) -> Value {
        json!({"inferenceProvider":"gateway","inferenceGatewayBaseUrl":"http://127.0.0.1:8788",
            "inferenceGatewayApiKey":"__sealed__:v1:fixture","inferenceModels":[{"name":model}]})
    }

    #[test]
    fn resync_keeps_original_index_and_never_changes_the_previous_profile() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("configLibrary");
        let data = temp.path().join("data");
        fs::create_dir(&dir).unwrap();
        let original =
            json!({"appliedId":PREV,"entries":[{"id":PREV,"name":"Default"}],"extra":42})
                .to_string();
        let user = dir.join(format!("{PREV}.json"));
        fs::write(&user, "untouched").unwrap();
        fs::write(dir.join(INDEX), &original).unwrap();
        let adapter = JsonAgentAdapter::new(ID, temp.path().join("backups"));
        let run = |op, config: Option<&Value>| {
            adapter.claude_desktop_profile(&dir, &data, op, OWN, config)
        };
        assert!(!run("status", None).unwrap());
        assert!(run("apply", Some(&profile("first"))).unwrap());
        assert!(run("apply", Some(&profile("second"))).unwrap());
        assert!(run("status", None).unwrap());
        let active = parse(&fs::read_to_string(dir.join(INDEX)).unwrap()).unwrap();
        assert_eq!(active["extra"], 42);
        assert_eq!(active["entries"].as_array().unwrap().len(), 2);
        assert_eq!(active["appliedId"], OWN);
        let path = dir.join(format!("{OWN}.json"));
        assert_eq!(
            parse(&fs::read_to_string(&path).unwrap()).unwrap(),
            profile("second")
        );
        fs::write(&user, "user edit").unwrap();
        assert!(!run("restore", None).unwrap());
        assert_eq!(fs::read_to_string(user).unwrap(), "user edit");
        assert_eq!(fs::read_to_string(dir.join(INDEX)).unwrap(), original);
        assert!(!path.exists());
        assert_eq!(
            fs::read_dir(temp.path().join("backups").join(ID))
                .unwrap()
                .count(),
            3
        );
    }

    #[test]
    fn empty_library_restores_and_conflicting_edits_block_both_actions() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("configLibrary");
        let data = temp.path().join("data");
        let adapter = JsonAgentAdapter::new(ID, temp.path().join("backups"));
        let run =
            |op| adapter.claude_desktop_profile(&dir, &data, op, OWN, Some(&profile("example")));
        run("apply").unwrap();
        run("restore").unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        run("apply").unwrap();
        let file = dir.join(format!("{OWN}.json"));
        for edit in ["{}", "[]", "false"] {
            fs::write(&file, edit).unwrap();
            assert!(run("restore").is_err());
            assert!(run("apply").is_err());
            assert_eq!(fs::read_to_string(&file).unwrap(), edit);
        }
    }

    #[test]
    fn rejects_unknown_metadata_and_failed_backup_before_writing() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("configLibrary");
        fs::create_dir(&dir).unwrap();
        let data = temp.path().join("data");
        let root = temp.path().join("backups");
        let adapter = JsonAgentAdapter::new(ID, root.clone());
        let run =
            || adapter.claude_desktop_profile(&dir, &data, "apply", OWN, Some(&profile("example")));
        fs::write(dir.join(INDEX), "invalid").unwrap();
        assert!(run().is_err());
        assert!(!root.exists());
        fs::write(dir.join(INDEX), r#"{"entries":[]}"#).unwrap();
        fs::write(&root, "blocked").unwrap();
        assert!(run().is_err());
        assert!(!data.exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert!(activate(None, "../other").is_err());
    }

    #[test]
    fn failure_during_activation_rolls_back_earlier_writes() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("owned.json");
        let meta = temp.path().join(INDEX);
        fs::write(&meta, "external edit").unwrap();
        let result = commit(&[
            Change {
                path: &file,
                before: None,
                after: Some("staged"),
            },
            Change {
                path: &meta,
                before: Some("old"),
                after: Some("new"),
            },
        ]);
        assert!(result.is_err());
        assert!(!file.exists());
        assert_eq!(fs::read_to_string(meta).unwrap(), "external edit");
    }
}
