//! The user's own terminal: detecting it, sizing it, and switching it to raw
//! pass-through mode while a bridged session runs.

use std::io::IsTerminal;

/// Whether `agt` is attached to a terminal on both ends. A piped or redirected
/// invocation (scripts, IDE integrations, `claude -p`) must not be bridged.
pub fn is_interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// `(columns, rows)` of the user's terminal.
pub(crate) fn terminal_size() -> Option<(u16, u16)> {
    crossterm::terminal::size()
        .ok()
        .filter(|(cols, rows)| *cols > 0 && *rows > 0)
}

/// Raw pass-through mode for the user's terminal, restored on drop.
///
/// In raw mode every key (including Ctrl+C) is delivered to `agt` as input
/// and forwarded to the agent, which is what the agent would have received
/// had it been started directly.
pub(crate) struct RawMode {
    #[cfg(windows)]
    console: windows_console::SavedModes,
}

impl RawMode {
    pub(crate) fn enable() -> anyhow::Result<Self> {
        crossterm::terminal::enable_raw_mode()?;
        #[cfg(windows)]
        {
            match windows_console::enable_vt() {
                Ok(console) => Ok(Self { console }),
                Err(err) => {
                    let _ = crossterm::terminal::disable_raw_mode();
                    Err(err)
                }
            }
        }
        #[cfg(not(windows))]
        Ok(Self {})
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        #[cfg(windows)]
        self.console.restore();
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

#[cfg(windows)]
mod windows_console {
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleMode, CONSOLE_MODE, DISABLE_NEWLINE_AUTO_RETURN,
        ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE,
    };

    pub(super) struct SavedModes {
        input: (HANDLE, CONSOLE_MODE),
        output: (HANDLE, CONSOLE_MODE),
    }

    // Console handles are process-wide and valid from any thread.
    unsafe impl Send for SavedModes {}

    fn mode(std_handle: u32) -> anyhow::Result<(HANDLE, CONSOLE_MODE)> {
        // SAFETY: plain Win32 calls on this process's own standard handles.
        unsafe {
            let handle = GetStdHandle(std_handle);
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                anyhow::bail!("console handle unavailable");
            }
            let mut mode: CONSOLE_MODE = 0;
            if GetConsoleMode(handle, &mut mode) == 0 {
                anyhow::bail!("not attached to a console");
            }
            Ok((handle, mode))
        }
    }

    /// The agent's TUI speaks VT sequences in both directions, so the real
    /// console has to as well: keys must arrive as VT input, and the agent's
    /// output must be interpreted rather than printed.
    pub(super) fn enable_vt() -> anyhow::Result<SavedModes> {
        let input = mode(STD_INPUT_HANDLE)?;
        let output = mode(STD_OUTPUT_HANDLE)?;
        // SAFETY: handles come from `mode` above and belong to this process.
        unsafe {
            if SetConsoleMode(input.0, input.1 | ENABLE_VIRTUAL_TERMINAL_INPUT) == 0 {
                anyhow::bail!("console does not support VT input");
            }
            let wanted =
                output.1 | ENABLE_VIRTUAL_TERMINAL_PROCESSING | DISABLE_NEWLINE_AUTO_RETURN;
            if SetConsoleMode(output.0, wanted) == 0
                // Older consoles reject DISABLE_NEWLINE_AUTO_RETURN alone.
                && SetConsoleMode(output.0, output.1 | ENABLE_VIRTUAL_TERMINAL_PROCESSING) == 0
            {
                SetConsoleMode(input.0, input.1);
                anyhow::bail!("console does not support VT output");
            }
        }
        Ok(SavedModes { input, output })
    }

    impl SavedModes {
        pub(super) fn restore(&self) {
            // SAFETY: restoring modes read from these same handles.
            unsafe {
                SetConsoleMode(self.output.0, self.output.1);
                SetConsoleMode(self.input.0, self.input.1);
            }
        }
    }
}
