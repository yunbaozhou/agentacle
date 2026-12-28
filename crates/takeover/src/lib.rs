//! Shared "agent takeover" logic: make the bare `claude` command transparently
//! run `agt claude` by installing shims into `~/.agentacle/bin` and putting that
//! directory on PATH. Used by both the CLI (`agt install-alias`) and the desktop
//! app (first-run self-check + a UI toggle), so the shim directory and PATH
//! rules live in exactly one place.
//!
//! Windows: writes `claude.cmd` + `claude.ps1` shims and adds the bin dir to the
//! user's PATH via `HKCU\Environment` (winreg, not `setx`, to avoid the 1024-char
//! truncation `setx` imposes). Unix: writes a managed alias block to the shell rc
//! files. PATH changes only affect newly-spawned shells — callers should tell the
//! user to open a new terminal.

use std::path::PathBuf;

use anyhow::{anyhow, Context, Result};
use serde::Serialize;

#[cfg(windows)]
mod workbuddy;
#[cfg(windows)]
pub use workbuddy::workbuddy_cli;

/// The agents whose `claude`/`codex`/`gemini` names we shim.
pub const SHIMMED_AGENTS: &[&str] = &["claude", "codex", "gemini"];

/// Fallback probe for `agt.cmd` / `agentacle.cmd` when we cannot resolve an
/// absolute path to `agt.exe` at install time.  At runtime it tries:
/// 1. `%AGT_EXE%` env var (explicit override — dev / packaging),
/// 2. `%~dp0agt.exe` (an exe dropped next to the shims),
/// 3. bare `agt.exe` on PATH (current behaviour; production NSIS puts
///    `agt.exe` in `~/.agentacle/bin` which is on PATH).
#[cfg(windows)]
const CMD_PROBE: &str = "\
if defined AGT_EXE if exist \"%AGT_EXE%\" goto :_agt_env\r\n\
if exist \"%~dp0agt.exe\" goto :_agt_dir\r\n\
agt.exe %*\r\n\
goto :eof\r\n\
:_agt_env\r\n\
\"%AGT_EXE%\" %*\r\n\
goto :eof\r\n\
:_agt_dir\r\n\
\"%~dp0agt.exe\" %*\r\n\
goto :eof\r\n";

/// Fallback probe for `agt.ps1` / `agentacle.ps1` — same priority as the
/// .cmd probe above.
#[cfg(windows)]
const PS1_PROBE: &str = "\
$exe = $env:AGT_EXE\r\n\
if (-not $exe -or -not (Test-Path $exe)) {\r\n\
  $exe = Join-Path $PSScriptRoot 'agt.exe'\r\n\
  if (-not (Test-Path $exe)) { $exe = 'agt.exe' }\r\n\
}\r\n\
& $exe @args\r\n";

const MANAGED_BEGIN: &str = "# >>> agentacle alias >>>";
#[cfg_attr(windows, allow(dead_code))]
const MANAGED_END: &str = "# <<< agentacle alias <<<";

/// The command the CLI answered to before the rename. It stays available as
/// an alias so scripts and muscle memory keep working.
pub const LEGACY_COMMAND: &str = "rtd";

/// Shell-profile blocks written under the product's earlier name.
#[cfg_attr(windows, allow(dead_code))]
const LEGACY_MANAGED_BLOCKS: &[(&str, &str)] =
    &[("# >>> runtimedeck alias >>>", "# <<< runtimedeck alias <<<")];

/// Home directories used under earlier names; their `bin` held the old shims.
const LEGACY_HOME_DIRS: &[&str] = &[".runtimedeck", ".agenthub"];

/// Snapshot of how complete the takeover is, for status display.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TakeoverStatus {
    /// The shim files exist in the bin directory.
    pub shims_installed: bool,
    /// The bin directory is on the user's PATH (persisted, not just this process).
    pub path_configured: bool,
    /// The absolute path to the bin directory (for display).
    pub bin_dir: String,
    /// True when both shims and PATH are in place — `claude` will route through us.
    pub enabled: bool,
}

fn home() -> Result<PathBuf> {
    dirs::home_dir().ok_or_else(|| anyhow!("home directory not found"))
}

/// The single source of truth for the shim directory: `~/.agentacle/bin`.
///
/// `resolve_official` skips this directory when locating a real agent binary,
/// so a launcher never re-invokes its own shim and recurses.
pub fn shim_dir() -> Result<PathBuf> {
    Ok(home()?.join(".agentacle").join("bin"))
}

/// Shim directories left behind by installs under the product's earlier
/// names. They can still be on PATH after an upgrade, and their `claude` shim
/// points at the old CLI, so they are never a place to find a real agent.
pub fn legacy_shim_dirs() -> Vec<PathBuf> {
    home()
        .map(|home| {
            LEGACY_HOME_DIRS
                .iter()
                .map(|dir| home.join(dir).join("bin"))
                .collect()
        })
        .unwrap_or_default()
}

/// Locate the real `command` executable on PATH, deliberately skipping the
/// Agentacle shim directory.
///
/// The takeover feature prepends `~/.agentacle/bin` to PATH with `claude.cmd` /
/// `codex.cmd` / `gemini.cmd` shims that reroute to `agt`. A bare lookup would
/// therefore resolve to our own shim; this function walks PATH, skips the shim
/// dir, and returns the first matching binary (probing `PATHEXT` on Windows).
/// Returns `None` when only the shim — or nothing — is found.
///
/// Single source of truth: both the `agt` launcher (so `agt codex` finds the
/// real codex) and the desktop version probe call into this.
pub fn resolve_official(command: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let mut skip = legacy_shim_dirs();
    skip.extend(shim_dir().ok());
    resolve_in(&path_var, &skip, command)
}

/// `resolve_official` with the PATH and the directories to skip passed in.
fn resolve_in(path_var: &std::ffi::OsStr, skip: &[PathBuf], command: &str) -> Option<PathBuf> {
    // Executable extensions to probe on Windows; empty string covers Unix.
    let exts: Vec<String> = if cfg!(target_os = "windows") {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .map(|e| e.trim().to_string())
            .filter(|e| !e.is_empty())
            .collect()
    } else {
        vec![String::new()]
    };

    for dir in std::env::split_paths(path_var) {
        if skip.iter().any(|shim_dir| same_dir(shim_dir, &dir)) {
            continue;
        }
        for ext in &exts {
            let candidate = dir.join(format!("{command}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Compare two directories for equality, tolerating case differences on
/// Windows and trailing separators. Public so callers (and tests outside this
/// crate) can reason about the same normalization the shim-skip uses.
pub fn same_dir(a: &std::path::Path, b: &std::path::Path) -> bool {
    let norm = |p: &std::path::Path| {
        let s = p.to_string_lossy().replace('\\', "/");
        let s = s.trim_end_matches('/').to_string();
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s
        }
    };
    norm(a) == norm(b)
}

/// Read the current takeover status (no mutation).
pub fn status() -> Result<TakeoverStatus> {
    let bin = shim_dir()?;
    let shims_installed = if cfg!(windows) {
        bin.join("agt.cmd").is_file()
            && SHIMMED_AGENTS
                .iter()
                .all(|a| bin.join(format!("{a}.cmd")).is_file())
    } else {
        // Unix uses rc aliases, not files; treat "rc block present" as installed.
        rc_block_present()
    };
    let path_configured = path_contains(&bin)?;
    Ok(TakeoverStatus {
        shims_installed,
        path_configured,
        bin_dir: bin.to_string_lossy().into_owned(),
        enabled: shims_installed && path_configured,
    })
}

/// Install shims + put the bin dir on PATH (idempotent). Returns the resulting
/// status so callers can report it without a second round-trip.
pub fn ensure() -> Result<TakeoverStatus> {
    #[cfg(windows)]
    {
        write_windows_shims()?;
        add_dir_to_user_path(&shim_dir()?)?;
        retire_legacy_windows_shims();
    }
    #[cfg(not(windows))]
    {
        write_unix_aliases()?;
    }
    status()
}

/// Remove shims + take the bin dir off PATH (idempotent). After removing the
/// shim files we also try to remove the (now-empty) bin directory and its parent
/// `~/.agentacle` — if anything else is still in there the `remove_dir` call is a
/// harmless no-op.
pub fn remove() -> Result<TakeoverStatus> {
    #[cfg(windows)]
    {
        remove_windows_shims()?;
        remove_dir_from_user_path(&shim_dir()?)?;
        // Otherwise an old-name shim further down PATH would take over again.
        retire_legacy_windows_shims();
    }
    #[cfg(not(windows))]
    {
        remove_unix_aliases()?;
    }
    // Best-effort directory cleanup: only succeeds when the dir is empty.
    if let Ok(bin) = shim_dir() {
        let _ = std::fs::remove_dir(&bin);
        if let Some(parent) = bin.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
    status()
}

/// Move a takeover that was set up under an earlier name over to the current
/// one. Returns whether such a takeover was found.
///
/// Windows: the installer has already deployed the current shims, so this only
/// retires the old directory. Unix: the shell profile still aliases `claude`
/// to the old command, so the block is rewritten for the current one — but
/// only once `agt` is installed, because nothing installs it automatically.
pub fn adopt_legacy_takeover() -> Result<bool> {
    #[cfg(windows)]
    {
        let found = legacy_shim_dirs().iter().any(|bin| {
            path_contains(bin).unwrap_or(false)
                || SHIMMED_AGENTS
                    .iter()
                    .any(|agent| bin.join(format!("{agent}.cmd")).is_file())
        });
        if found {
            retire_legacy_windows_shims();
        }
        Ok(found)
    }
    #[cfg(not(windows))]
    {
        let found = rc_files().iter().any(|path| {
            std::fs::read_to_string(path)
                .map(|content| has_legacy_block(&content))
                .unwrap_or(false)
        });
        // The old block still works as long as the old binary is installed.
        // Only switch it once `agt` can actually be run, or `claude` breaks.
        if !found || !command_is_installed("agt") {
            return Ok(false);
        }
        write_unix_aliases()?;
        Ok(true)
    }
}

/// Whether `name` is an executable file somewhere a shell would find it. A
/// desktop app's own PATH is minimal, so the usual install locations are
/// checked as well.
#[cfg(not(windows))]
fn command_is_installed(name: &str) -> bool {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    dirs.extend(["/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
    if let Ok(home) = home() {
        dirs.extend([home.join(".local").join("bin"), home.join("bin")]);
    }
    dirs.iter().any(|dir| dir.join(name).is_file())
}

#[cfg_attr(windows, allow(dead_code))]
fn has_legacy_block(content: &str) -> bool {
    LEGACY_MANAGED_BLOCKS
        .iter()
        .any(|(begin, _)| content.lines().any(|line| line.trim() == *begin))
}

// ── Windows: shims ──────────────────────────────────────────────────────────

#[cfg(windows)]
fn write_windows_shims() -> Result<()> {
    let bin = shim_dir()?;
    std::fs::create_dir_all(&bin).with_context(|| format!("creating {}", bin.display()))?;
    cleanup_legacy_windows_shims(&bin)?;
    let cli_exe = resolve_cli_exe_for_shim();
    let cmd_invocation = cli_exe
        .as_ref()
        .map(|p| format!("\"{}\" %*", p.display()))
        .unwrap_or_else(|| CMD_PROBE.to_string());
    let ps1_invocation = cli_exe
        .as_ref()
        .map(|p| {
            let path = p.to_string_lossy().replace('\'', "''");
            format!("& '{path}' @args\r\n")
        })
        .unwrap_or_else(|| PS1_PROBE.to_string());
    for name in ["agt", "agentacle", LEGACY_COMMAND] {
        let cmd = bin.join(format!("{name}.cmd"));
        std::fs::write(&cmd, format!("@echo off\r\n{cmd_invocation}\r\n"))
            .with_context(|| format!("writing {}", cmd.display()))?;
        let ps1 = bin.join(format!("{name}.ps1"));
        std::fs::write(&ps1, &ps1_invocation)
            .with_context(|| format!("writing {}", ps1.display()))?;
    }
    for a in SHIMMED_AGENTS {
        let cmd = bin.join(format!("{a}.cmd"));
        std::fs::write(&cmd, format!("@echo off\r\n\"%~dp0agt.cmd\" {a} %*\r\n"))
            .with_context(|| format!("writing {}", cmd.display()))?;
        let ps1 = bin.join(format!("{a}.ps1"));
        std::fs::write(
            &ps1,
            format!("& (Join-Path $PSScriptRoot 'agt.ps1') {a} @args\r\n"),
        )
        .with_context(|| format!("writing {}", ps1.display()))?;
    }
    Ok(())
}

#[cfg(windows)]
fn resolve_cli_exe_for_shim() -> Option<PathBuf> {
    let current = std::env::current_exe().ok()?;
    let file_name = current.file_name()?.to_string_lossy();
    if file_name.eq_ignore_ascii_case("agt.exe") || file_name.eq_ignore_ascii_case("agentacle.exe")
    {
        return Some(current);
    }
    for name in ["agt.exe", "agentacle.exe"] {
        let sibling = current.parent()?.join(name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    // Explicit override — trust the caller (dev / packaging).
    if let Ok(exe) = std::env::var("AGT_EXE") {
        let p = PathBuf::from(&exe);
        if p.is_file() {
            return Some(p);
        }
    }
    // Self-contained install: an agt.exe dropped next to the shims.
    if let Ok(bin) = shim_dir() {
        let sibling = bin.join("agt.exe");
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    None
}

#[cfg(windows)]
fn remove_windows_shims() -> Result<()> {
    let bin = shim_dir()?;
    for name in ["agt", "agentacle", LEGACY_COMMAND, "rd"] {
        for ext in ["cmd", "ps1", "exe"] {
            let p = bin.join(format!("{name}.{ext}"));
            if p.exists() {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    for a in SHIMMED_AGENTS {
        for ext in ["cmd", "ps1"] {
            let p = bin.join(format!("{a}.{ext}"));
            if p.exists() {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    cleanup_legacy_powershell_profile_alias()?;
    Ok(())
}

#[cfg(windows)]
fn cleanup_legacy_windows_shims(bin: &std::path::Path) -> Result<()> {
    for ext in ["cmd", "ps1", "exe"] {
        let p = bin.join(format!("rd.{ext}"));
        if p.exists() {
            let _ = std::fs::remove_file(&p);
        }
    }
    cleanup_legacy_powershell_profile_alias()
}

/// Take the old-name shim directories off PATH and delete their shim scripts,
/// so `claude` can only resolve to the current shims. The old CLI binary is
/// left for that install's own uninstaller. Best-effort: a failure here must
/// not stop the current shims from being installed.
#[cfg(windows)]
fn retire_legacy_windows_shims() {
    for bin in legacy_shim_dirs() {
        let _ = remove_dir_from_user_path(&bin);
        let names =
            SHIMMED_AGENTS
                .iter()
                .copied()
                .chain([LEGACY_COMMAND, "runtimedeck", "agenthub", "rd"]);
        for name in names {
            for ext in ["cmd", "ps1"] {
                let _ = std::fs::remove_file(bin.join(format!("{name}.{ext}")));
            }
        }
    }
}

#[cfg(windows)]
fn cleanup_legacy_powershell_profile_alias() -> Result<()> {
    // Written by early RuntimeDeck builds; the name inside is historical.
    const LEGACY_BEGIN: &str = "# >>> runtimedeck powershell alias >>>";
    const LEGACY_END: &str = "# <<< runtimedeck powershell alias <<<";
    let Some(docs) = dirs::document_dir() else {
        return Ok(());
    };
    let paths = [
        docs.join("PowerShell")
            .join("Microsoft.PowerShell_profile.ps1"),
        docs.join("WindowsPowerShell")
            .join("Microsoft.PowerShell_profile.ps1"),
    ];
    for path in paths {
        if !path.exists() {
            continue;
        }
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        let cleaned = strip_block(&existing, LEGACY_BEGIN, LEGACY_END);
        if cleaned != existing {
            std::fs::write(&path, cleaned)
                .with_context(|| format!("writing {}", path.display()))?;
        }
    }
    Ok(())
}

// ── Windows: PATH via HKCU\Environment ──────────────────────────────────────

#[cfg(windows)]
fn read_user_path() -> Result<String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let env = hkcu
        .open_subkey("Environment")
        .context("opening HKCU\\Environment")?;
    Ok(env.get_value::<String, _>("Path").unwrap_or_default())
}

#[cfg(windows)]
fn write_user_path(value: &str) -> Result<()> {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};
    use winreg::RegKey;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let env = hkcu
        .open_subkey_with_flags("Environment", KEY_READ | KEY_WRITE)
        .context("opening HKCU\\Environment for write")?;
    // REG_EXPAND_SZ preserves %VAR% entries already in PATH.
    env.set_value("Path", &value.to_string())
        .context("writing Path")?;
    broadcast_environment_change();
    Ok(())
}

/// Tell already-running apps (Explorer, etc.) that the environment changed so new
/// shells pick up the PATH edit without a logout. Best-effort.
#[cfg(windows)]
fn broadcast_environment_change() {
    // SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, "Environment").
    // Done via a tiny FFI shim to avoid pulling in the full windows crate.
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "user32")]
    extern "system" {
        fn SendMessageTimeoutW(
            hwnd: isize,
            msg: u32,
            wparam: usize,
            lparam: *const u16,
            flags: u32,
            timeout: u32,
            result: *mut usize,
        ) -> isize;
    }
    const HWND_BROADCAST: isize = 0xffff;
    const WM_SETTINGCHANGE: u32 = 0x001A;
    const SMTO_ABORTIFHUNG: u32 = 0x0002;
    let param: Vec<u16> = std::ffi::OsStr::new("Environment")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut result: usize = 0;
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            param.as_ptr(),
            SMTO_ABORTIFHUNG,
            5000,
            &mut result,
        );
    }
}

#[cfg(windows)]
fn path_contains(dir: &std::path::Path) -> Result<bool> {
    let path = read_user_path()?;
    Ok(path_entries_contain(&path, dir))
}

#[cfg(windows)]
fn add_dir_to_user_path(dir: &std::path::Path) -> Result<()> {
    let current = read_user_path()?;
    if path_entries_contain(&current, dir) {
        return Ok(());
    }
    let dir_str = dir.to_string_lossy();
    // Prepend so the shim resolves before any other `claude` on PATH; the CLI
    // still finds the real binary because `resolve_official_claude` skips this dir.
    let next = if current.trim().is_empty() {
        dir_str.to_string()
    } else {
        format!("{dir_str};{current}")
    };
    write_user_path(&next)
}

#[cfg(windows)]
fn remove_dir_from_user_path(dir: &std::path::Path) -> Result<()> {
    let current = read_user_path()?;
    let kept: Vec<&str> = current
        .split(';')
        .filter(|e| !e.trim().is_empty() && !same_dir(std::path::Path::new(e.trim()), dir))
        .collect();
    let next = kept.join(";");
    if next != current {
        write_user_path(&next)?;
    }
    Ok(())
}

/// Case-insensitive, separator-tolerant membership test for a PATH string.
// Only the Windows takeover edits PATH; elsewhere this is exercised by tests.
#[cfg_attr(not(windows), allow(dead_code))]
fn path_entries_contain(path: &str, dir: &std::path::Path) -> bool {
    path.split(';')
        .filter(|e| !e.trim().is_empty())
        .any(|e| same_dir(std::path::Path::new(e.trim()), dir))
}

// ── Unix: shell rc aliases ──────────────────────────────────────────────────

#[cfg(not(windows))]
fn path_contains(_dir: &std::path::Path) -> Result<bool> {
    // On Unix the takeover is via rc aliases, not PATH, so "configured" tracks
    // the rc block.
    Ok(rc_block_present())
}

#[cfg(not(windows))]
#[allow(dead_code)]
fn add_dir_to_user_path(_dir: &std::path::Path) -> Result<()> {
    Ok(())
}

#[cfg(not(windows))]
#[allow(dead_code)]
fn remove_dir_from_user_path(_dir: &std::path::Path) -> Result<()> {
    Ok(())
}

fn rc_files() -> Vec<PathBuf> {
    let Ok(home) = home() else {
        return vec![];
    };
    [".bashrc", ".zshrc"]
        .iter()
        .map(|rc| home.join(rc))
        .collect()
}

fn rc_block_present() -> bool {
    rc_files().iter().any(|p| {
        std::fs::read_to_string(p)
            .map(|c| c.contains(MANAGED_BEGIN))
            .unwrap_or(false)
    })
}

#[cfg_attr(windows, allow(dead_code))]
fn managed_block() -> String {
    let mut s = String::from(MANAGED_BEGIN);
    s.push('\n');
    for a in SHIMMED_AGENTS {
        s.push_str(&format!("alias {a}=\"agt {a}\"\n"));
    }
    s.push_str(&format!("alias {LEGACY_COMMAND}=\"agt\"\n"));
    s.push_str(MANAGED_END);
    s.push('\n');
    s
}

#[cfg(not(windows))]
fn write_unix_aliases() -> Result<()> {
    let block = managed_block();
    for path in rc_files() {
        let is_bashrc = path.file_name().is_some_and(|n| n == ".bashrc");
        if !path.exists() && !is_bashrc {
            continue;
        }
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        let cleaned = strip_managed_block(&existing);
        let next = format!("{}\n{}", cleaned.trim_end(), block);
        std::fs::write(&path, next).with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn remove_unix_aliases() -> Result<()> {
    for path in rc_files() {
        if !path.exists() {
            continue;
        }
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        let cleaned = strip_managed_block(&existing);
        std::fs::write(&path, cleaned).with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(())
}

// Compiled on all platforms so the unit test runs everywhere.
#[cfg_attr(windows, allow(dead_code))]
fn strip_managed_block(content: &str) -> String {
    let mut out = strip_block(content, MANAGED_BEGIN, MANAGED_END);
    for (begin, end) in LEGACY_MANAGED_BLOCKS {
        out = strip_block(&out, begin, end);
    }
    out
}

fn strip_block(content: &str, begin: &str, end: &str) -> String {
    let mut out = String::new();
    let mut skipping = false;
    for line in content.lines() {
        if line.trim() == begin {
            skipping = true;
            continue;
        }
        if line.trim() == end {
            skipping = false;
            continue;
        }
        if !skipping {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    // Windows path semantics (`;` separators, case-insensitive, `%VAR%`).
    #[cfg(windows)]
    #[test]
    fn path_membership_is_case_and_sep_insensitive() {
        let path = r"C:\Other;C:\Users\Me\.agentacle\bin;C:\More";
        assert!(path_entries_contain(
            path,
            Path::new(r"c:\users\me\.agentacle\BIN")
        ));
        assert!(!path_entries_contain(
            path,
            Path::new(r"c:\users\me\.agentacle\other")
        ));
    }

    #[test]
    fn path_membership_handles_empty_and_trailing() {
        assert!(!path_entries_contain("", Path::new("/x")));
        assert!(path_entries_contain("/a;/b/", Path::new("/b")));
    }

    #[test]
    fn strip_removes_only_managed_block() {
        let input = "keep1\n# >>> agentacle alias >>>\nalias claude=\"agt claude\"\n# <<< agentacle alias <<<\nkeep2\n";
        let out = strip_managed_block(input);
        assert!(out.contains("keep1") && out.contains("keep2"));
        assert!(!out.contains("alias claude"));
    }

    #[test]
    fn strip_also_removes_the_block_written_under_the_old_name() {
        let input = "keep1\n# >>> runtimedeck alias >>>\nalias claude=\"rtd claude\"\n# <<< runtimedeck alias <<<\nkeep2\n";
        let out = strip_managed_block(input);
        assert_eq!(out, "keep1\nkeep2\n");
    }

    #[test]
    fn detects_a_block_written_under_the_old_name() {
        assert!(has_legacy_block("x\n  # >>> runtimedeck alias >>>\ny\n"));
        assert!(!has_legacy_block("# >>> agentacle alias >>>\n"));
    }

    #[test]
    fn managed_block_keeps_the_old_command_as_an_alias() {
        let block = managed_block();
        assert!(block.contains("alias claude=\"agt claude\""));
        assert!(block.contains("alias rtd=\"agt\""));
    }

    #[cfg(unix)]
    #[test]
    fn resolve_skips_shim_dirs_including_legacy_ones() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let make = |dir: &str| {
            let dir = temp.path().join(dir);
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join("claude");
            std::fs::write(&file, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            dir
        };
        let current = make("current-shims");
        let legacy = make("legacy-shims");
        let real = make("real");
        let path = std::env::join_paths([&current, &legacy, &real]).unwrap();

        let found = resolve_in(&path, &[current.clone(), legacy.clone()], "claude").unwrap();
        assert_eq!(found, real.join("claude"));
        // Skipping only the current dir would have returned the old shim.
        let found = resolve_in(&path, &[current], "claude").unwrap();
        assert_eq!(found, legacy.join("claude"));
    }

    #[test]
    fn legacy_shim_dirs_name_the_old_homes() {
        let dirs = legacy_shim_dirs();
        assert!(dirs
            .iter()
            .any(|dir| dir.ends_with(".runtimedeck/bin") || dir.ends_with(".runtimedeck\\bin")));
    }

    #[test]
    fn shim_dir_ends_in_agentacle_bin() {
        let d = shim_dir().unwrap();
        assert!(d.ends_with("bin"));
        assert!(d.to_string_lossy().contains(".agentacle"));
    }

    #[test]
    fn resolve_official_never_returns_the_shim_dir() {
        // We can't assert the positive case portably (no guaranteed `claude` on
        // PATH in CI), but whatever `resolve_official` returns must never live
        // inside our own shim directory — otherwise a launcher would recurse.
        if let (Some(found), Ok(shim)) = (resolve_official("claude"), shim_dir()) {
            let parent = found.parent().unwrap();
            assert!(!same_dir(parent, &shim));
        }
    }
}
