use std::{
    fs,
    path::{Path, PathBuf},
};
use winreg::{
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
    RegKey,
};

/// Only use the active WorkBuddy distribution and its own Node installation.
/// The similarly named global CodeBuddy CLI has a different session store.
pub fn workbuddy_cli() -> Option<(PathBuf, PathBuf)> {
    let config = dirs::home_dir()?.join(".workbuddy");
    let key =
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\BFD312E9-1019-4F57-9F44-F86246833B50";
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .find_map(|hive| {
            let uninstall = RegKey::predef(hive).open_subkey(key).ok()?;
            let icon: String = uninstall.get_value("DisplayIcon").ok()?;
            let exe = Path::new(icon.trim_end_matches(",0").trim_matches('"'));
            if !exe.is_absolute() || exe.file_name()? != "WorkBuddy.exe" || !exe.is_file() {
                return None;
            }
            resolve(exe.parent()?, &config)
        })
}

fn resolve(root: &Path, config: &Path) -> Option<(PathBuf, PathBuf)> {
    let record = fs::read_to_string(root.join("activation.record")).ok()?;
    let mut fields = record.lines();
    if fields.next()? != "WB-ACTIVATION-1" || fields.nth(1)? != "healthy" {
        return None;
    }
    let version = fields.next()?;
    version_numbers(version)?;
    let app = root.join("versions").join(version);
    let cli = app.join("resources/app.asar.unpacked/cli");
    let entry = cli.join("bin/codebuddy");
    if !app.join("WorkBuddy-app.exe").is_file()
        || !cli.join("dist/codebuddy-lite-wb.mjs").is_file()
        || !entry.is_file()
    {
        return None;
    }
    let (_, node) = fs::read_dir(config.join("binaries/node/versions"))
        .ok()?
        .flatten()
        .filter_map(|dir| {
            let version = version_numbers(dir.file_name().to_str()?)?;
            let node = dir.path().join("node.exe");
            node.is_file().then_some((version, node))
        })
        .max_by_key(|(version, _)| *version)?;
    Some((node, entry))
}

fn version_numbers(version: &str) -> Option<[u32; 4]> {
    let mut parts = version.split(['.', '-']);
    let numbers = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next().unwrap_or("0").parse().ok()?,
    ];
    parts.next().is_none().then_some(numbers)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_an_active_complete_workbuddy_bundle_can_start() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let record = root.join("activation.record");
        let app = root.join("versions/5.13.2");
        let cli = app.join("resources/app.asar.unpacked/cli");
        let node = root.join("binaries/node/versions");
        for path in [
            app.join("WorkBuddy-app.exe"),
            cli.join("bin/codebuddy"),
            node.join("22.9.0-1/node.exe"),
            node.join("22.23.4-6/node.exe"),
        ] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        fs::write(&record, "WB-ACTIVATION-1\n5\nhealthy\n5.13.2\n").unwrap();
        assert!(resolve(root, root).is_none());
        fs::create_dir_all(cli.join("dist")).unwrap();
        fs::write(cli.join("dist/codebuddy-lite-wb.mjs"), "").unwrap();
        assert_eq!(
            resolve(root, root).unwrap(),
            (node.join("22.23.4-6/node.exe"), cli.join("bin/codebuddy"))
        );
        fs::write(record, "WB-ACTIVATION-1\n5\nhealthy\n../versions/5.13.2\n").unwrap();
        assert!(resolve(root, root).is_none());
    }
}
