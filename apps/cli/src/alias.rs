//! `agt install-alias` / `agt uninstall-alias` — make `claude` transparently run
//! `agt claude`, or reverse that.
//!
//! The actual shim + PATH logic lives in the shared `agentacle-takeover` crate so
//! the CLI and the desktop app's takeover toggle stay in lockstep. This file is
//! just the CLI-facing commands and their user-visible output.

use anyhow::{anyhow, Result};

pub fn install_alias() -> Result<()> {
    let status = agentacle_takeover::ensure().map_err(|e| anyhow!(e))?;

    println!("Installed Agentacle shims into:");
    println!("  {}", status.bin_dir);
    if cfg!(target_os = "windows") {
        if status.path_configured {
            println!("PATH already includes the bin directory.");
        } else {
            println!("Added the bin directory to your user PATH.");
        }
        println!("Open a new terminal, then run: agt claude or claude");
    } else {
        println!("Updated shell aliases (claude/codex/gemini -> agt).");
        println!("Restart your shell or run: source ~/.bashrc");
    }
    Ok(())
}

pub fn uninstall_alias() -> Result<()> {
    let status = agentacle_takeover::remove().map_err(|e| anyhow!(e))?;

    if !status.enabled {
        println!("Agentacle shims removed successfully.");
        println!("  Shim directory: {}", status.bin_dir);
        if cfg!(target_os = "windows") {
            println!("PATH entry removed from HKCU\\Environment.");
            println!(
                "Open a new terminal — claude/codex/gemini will now use the official binaries."
            );
        } else {
            println!("Shell aliases removed from rc files.");
            println!("Restart your shell or run: source ~/.bashrc");
            println!("claude/codex/gemini will now use the official binaries.");
        }
    } else {
        println!("Warning: shims may still be partially installed.");
        println!("  enabled = {}", status.enabled);
    }
    Ok(())
}
