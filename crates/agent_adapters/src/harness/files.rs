use super::{invalid, AgentacleError, ConfigManager, Result, ID};
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use tempfile::{NamedTempFile, TempPath};

fn io_error(error: io::Error) -> AgentacleError {
    AgentacleError::Io(error.to_string())
}

pub(super) fn read(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_error(e)),
        Ok(meta) if !meta.is_file() || meta.is_symlink() => Err(invalid()),
        Ok(_) => fs::read_to_string(path).map(Some).map_err(io_error),
    }
}

// Match Harness's exclusive sibling lock and PID record. Never break an existing lock.
pub(super) fn lock(path: &Path) -> Result<TempPath> {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    let mut file = fs::File::create_new(&name).map_err(io_error)?;
    let guard = TempPath::try_from_path(name).map_err(io_error)?;
    writeln!(file, "{}", std::process::id()).map_err(io_error)?;
    Ok(guard)
}

pub(super) struct Change<'a> {
    path: &'a Path,
    original: Option<&'a str>,
    next: &'a str,
}

impl<'a> Change<'a> {
    pub(super) fn new(path: &'a Path, original: Option<&'a str>, next: &'a str) -> Self {
        Self {
            path,
            original,
            next,
        }
    }

    fn replace(&self, expected: Option<&str>, value: Option<&str>) -> Result<()> {
        let temp = value.map(|text| stage(self.path, text)).transpose()?;
        if read(self.path)?.as_deref() != expected {
            return Err(AgentacleError::Io(
                "Harness file changed during apply".into(),
            ));
        }
        match temp {
            Some(file) if expected.is_none() => file
                .persist_noclobber(self.path)
                .map(|_| ())
                .map_err(|err| io_error(err.error)),
            Some(file) => file
                .persist(self.path)
                .map(|_| ())
                .map_err(|err| io_error(err.error)),
            None => fs::remove_file(self.path).map_err(io_error),
        }
    }
}

fn stage(path: &Path, text: &str) -> Result<NamedTempFile> {
    let mut temp = NamedTempFile::new_in(path.parent().ok_or_else(invalid)?).map_err(io_error)?;
    temp.write_all(text.as_bytes()).map_err(io_error)?;
    temp.as_file().sync_all().map_err(io_error)?;
    Ok(temp)
}

pub(super) fn commit(manager: &ConfigManager, credentials: Change, patch: Change) -> Result<()> {
    // Keep the pair in a single retention slot. Only the two snapshots are backed up.
    let snapshot = tempfile::tempdir().map_err(io_error)?;
    for (change, empty) in [(&credentials, "version: 1\nrefs: {}\n"), (&patch, "[]\n")] {
        let target = snapshot
            .path()
            .join(change.path.file_name().ok_or_else(invalid)?);
        stage(&target, change.original.unwrap_or(empty))?
            .persist_noclobber(&target)
            .map_err(|e| io_error(e.error))?;
    }
    manager.backup(ID, snapshot.path())?;
    credentials.replace(credentials.original, Some(credentials.next))?;
    if let Err(err) = patch.replace(patch.original, Some(patch.next)) {
        // Do not overwrite edits by an external writer, even during rollback.
        credentials
            .replace(Some(credentials.next), credentials.original)
            .map_err(|_| {
                AgentacleError::Storage("Harness rollback requires backup recovery".into())
            })?;
        return Err(err);
    }
    Ok(())
}
