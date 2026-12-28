//! Running the official agent CLI as a child of `agt`.
//!
//! Every launcher (Claude, Codex, Gemini, official-direct) ends the same way:
//! build a command, run it, propagate its exit code. This module owns that
//! tail, and decides whether the agent runs directly on the user's terminal
//! or inside the terminal bridge that lets the session center talk to it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use agentacle_core::session_link::{self, SessionDescriptor, SESSION_REGISTRY_DIR};
use agentacle_gateway::Gateway;
use agentacle_session_bridge::{LaunchSpec, SessionBridge};
use anyhow::{anyhow, Context, Result};

/// A fully described agent invocation, independent of how it is spawned.
#[derive(Debug, Clone)]
pub(crate) struct AgentCommand {
    path: PathBuf,
    args: Vec<OsString>,
    envs: Vec<(String, String)>,
    env_remove: Vec<&'static str>,
    wrap_scripts: bool,
}

impl AgentCommand {
    /// `path` is the resolved official binary. npm installs ship `.cmd`
    /// shims on Windows; those are started through `cmd /C`.
    pub(crate) fn new<I, S>(path: &Path, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        Self {
            path: path.to_path_buf(),
            args: args.into_iter().map(Into::into).collect(),
            envs: Vec::new(),
            env_remove: Vec::new(),
            wrap_scripts: true,
        }
    }

    /// Hand a `.cmd` shim straight to the standard library instead, which
    /// escapes its arguments for the batch interpreter. Only applies to a
    /// direct (non-bridged) launch.
    pub(crate) fn spawn_scripts_directly(mut self) -> Self {
        self.wrap_scripts = false;
        self
    }

    pub(crate) fn env(&mut self, name: &str, value: impl Into<String>) -> &mut Self {
        self.envs.push((name.to_string(), value.into()));
        self
    }

    pub(crate) fn env_remove(&mut self, name: &'static str) -> &mut Self {
        self.env_remove.push(name);
        self
    }

    #[cfg(test)]
    pub(crate) fn args(&self) -> &[OsString] {
        &self.args
    }

    fn is_script(&self) -> bool {
        cfg!(windows)
            && self
                .path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat")
                })
    }

    fn program_and_args(&self, wrap_scripts: bool) -> (OsString, Vec<OsString>) {
        if wrap_scripts && self.is_script() {
            let mut wrapped = vec![OsString::from("/C"), self.path.as_os_str().to_owned()];
            wrapped.extend(self.args.iter().cloned());
            (OsString::from("cmd"), wrapped)
        } else {
            (self.path.as_os_str().to_owned(), self.args.clone())
        }
    }

    fn tokio(&self) -> tokio::process::Command {
        let (program, args) = self.program_and_args(self.wrap_scripts);
        let mut command = tokio::process::Command::new(program);
        command.args(args);
        for name in &self.env_remove {
            command.env_remove(name);
        }
        for (name, value) in &self.envs {
            command.env(name, value);
        }
        command
    }

    fn launch_spec(&self) -> LaunchSpec {
        // The PTY layer has no batch-file support of its own.
        let (program, args) = self.program_and_args(true);
        LaunchSpec {
            program,
            args,
            envs: self.envs.clone(),
            env_remove: self
                .env_remove
                .iter()
                .map(|name| name.to_string())
                .collect(),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        }
    }
}

/// How the agent process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunOutcome {
    Exited(i32),
    /// `agt` was interrupted and stopped the agent itself.
    Interrupted,
}

impl RunOutcome {
    /// Mirror the agent's exit status as `agt`'s own. `cleanup` holds whatever
    /// must be released first, because `exit` runs no destructors.
    pub(crate) fn propagate<T>(self, cleanup: T) -> Result<()> {
        match self {
            RunOutcome::Exited(0) | RunOutcome::Interrupted => Ok(()),
            RunOutcome::Exited(code) => {
                drop(cleanup);
                std::process::exit(code);
            }
        }
    }
}

/// What the session center needs to list this session.
pub(crate) struct SessionInfo<'a> {
    pub agent_id: &'a str,
    pub agent_name: &'a str,
    pub session_id: &'a str,
    pub runtime_name: Option<&'a str>,
    /// `(project_id, project_name, project_path)`.
    pub project: Option<&'a (String, String, String)>,
}

/// Which agent conversations this terminal has been running, as far as `agt`
/// has evidence of them, and the descriptor that tells the desktop app.
///
/// The request log holds a clone: the agent names its conversation in every
/// request, and that is what lets the session center offer "reply in this
/// terminal" on the right conversation and no other.
#[derive(Clone, Default)]
pub(crate) struct SessionBinder(Arc<Mutex<Binding>>);

#[derive(Default)]
struct Binding {
    /// Oldest first; the most recently reported id is last.
    agent_session_ids: Vec<String>,
    published: Option<(PathBuf, SessionDescriptor)>,
}

impl SessionBinder {
    /// Record a conversation id the agent reported. The id changes when the
    /// user clears or switches conversation inside the agent, and agents
    /// also report ids for side work (Codex runs it on a thread of its own),
    /// so the recent ones are kept in order rather than only the last.
    pub(crate) fn observe(&self, agent_session_id: &str) {
        let Ok(mut binding) = self.0.lock() else {
            return;
        };
        if binding.agent_session_ids.last().map(String::as_str) == Some(agent_session_id) {
            return;
        }
        binding
            .agent_session_ids
            .retain(|id| id != agent_session_id);
        binding.agent_session_ids.push(agent_session_id.to_string());
        let excess = binding
            .agent_session_ids
            .len()
            .saturating_sub(session_link::MAX_AGENT_SESSION_IDS);
        binding.agent_session_ids.drain(..excess);
        let ids = binding.agent_session_ids.clone();
        if let Some((dir, descriptor)) = binding.published.as_mut() {
            descriptor.agent_session_ids = ids;
            let _ = session_link::write_descriptor(dir, descriptor);
        }
    }

    fn publish(&self, dir: PathBuf, mut descriptor: SessionDescriptor) {
        let Ok(mut binding) = self.0.lock() else {
            return;
        };
        descriptor.agent_session_ids = binding.agent_session_ids.clone();
        if session_link::write_descriptor(&dir, &descriptor).is_ok() {
            binding.published = Some((dir, descriptor));
        }
    }

    fn unpublish(&self) {
        let published = self.0.lock().ok().and_then(|mut b| b.published.take());
        if let Some((dir, descriptor)) = published {
            session_link::remove_descriptor(&dir, &descriptor.session_id);
        }
    }

    #[cfg(test)]
    fn published(&self) -> Option<SessionDescriptor> {
        let binding = self.0.lock().ok()?;
        binding.published.as_ref().map(|(_, d)| d.clone())
    }
}

/// A conversation named on the command line (`claude --resume <id>`,
/// `codex resume <id>`) is known before the first request.
fn resumed_session(agent_id: &str, args: &[String]) -> Option<String> {
    let is_id = |value: &str| value.len() == 36 && uuid::Uuid::parse_str(value).is_ok();
    let id = match agent_id {
        "claude" => {
            // A fork continues under a new id.
            if args.iter().any(|arg| arg == "--fork-session") {
                return None;
            }
            args.iter()
                .enumerate()
                .find_map(|(index, arg)| match arg.as_str() {
                    "--resume" | "-r" | "--session-id" => args.get(index + 1).cloned(),
                    _ => arg
                        .strip_prefix("--resume=")
                        .or_else(|| arg.strip_prefix("--session-id="))
                        .map(str::to_owned),
                })
        }
        "codex" => match args {
            [first, id, ..] if first == "resume" => Some(id.clone()),
            _ => None,
        },
        _ => None,
    }?;
    is_id(&id).then(|| id.to_ascii_lowercase())
}

/// The per-session gateway token and, when enabled, the terminal bridge.
pub(crate) struct SessionLink {
    token: String,
    bridge: Option<SessionBridge>,
    binder: SessionBinder,
}

impl SessionLink {
    /// Decide how this invocation runs. The bridge is used only when the user
    /// turned it on, `agt` is attached to a real terminal, and the arguments
    /// start an interactive session rather than a one-shot command.
    pub(crate) fn prepare(agent_id: &str, passthrough: &[String]) -> Self {
        let bridged = bridge_enabled()
            && agentacle_session_bridge::is_interactive()
            && is_interactive_invocation(agent_id, passthrough);
        let binder = SessionBinder::default();
        if let Some(id) = resumed_session(agent_id, passthrough) {
            binder.observe(&id);
        }
        Self {
            token: agentacle_gateway::generate_token(),
            bridge: bridged.then(SessionBridge::new),
            binder,
        }
    }

    /// Handle for whoever learns which conversation the agent is in.
    pub(crate) fn binder(&self) -> SessionBinder {
        self.binder.clone()
    }

    /// The key the agent must present to this session's gateway.
    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    pub(crate) fn is_bridged(&self) -> bool {
        self.bridge.is_some()
    }

    /// Apply the session's token (and control routes, when bridged).
    pub(crate) fn secure(&self, gateway: Gateway) -> Gateway {
        let gateway = gateway.auth_token(self.token.clone());
        match &self.bridge {
            Some(bridge) => gateway.session_control(bridge.control()),
            None => gateway,
        }
    }

    /// Tell the desktop app where to reach this session. A failure only means
    /// the session will not show up in the session center, so it is not fatal.
    pub(crate) fn publish(&mut self, port: u16, info: SessionInfo<'_>) {
        if self.bridge.is_none() {
            return;
        }
        let Some(dir) = registry_dir() else {
            return;
        };
        let descriptor = SessionDescriptor {
            session_id: info.session_id.to_string(),
            agent_session_ids: Vec::new(),
            agent_id: info.agent_id.to_string(),
            agent_name: info.agent_name.to_string(),
            pid: std::process::id(),
            port,
            token: self.token.clone(),
            project_id: info.project.map(|project| project.0.clone()),
            project_name: info.project.map(|project| project.1.clone()),
            project_path: info.project.map(|project| project.2.clone()),
            cwd: std::env::current_dir()
                .map(|cwd| cwd.to_string_lossy().to_string())
                .unwrap_or_default(),
            runtime_name: info.runtime_name.map(str::to_string),
            started_at: chrono::Utc::now(),
        };
        self.binder.publish(dir, descriptor);
    }

    /// Run the agent to completion.
    pub(crate) async fn run(
        mut self,
        command_name: &str,
        command: AgentCommand,
    ) -> Result<RunOutcome> {
        let outcome = match self.bridge.take() {
            Some(bridge) => match run_bridged(&bridge, &command).await {
                Ok(outcome) => Ok(outcome),
                // The bridge could not even start the agent (no PTY support,
                // locked-down console…). Running without the session center
                // is better than not running at all.
                Err(err) if !bridge.started() => {
                    self.unregister();
                    eprintln!("[agt] session bridge unavailable ({err}); starting {command_name} directly");
                    run_direct(command_name, &command).await
                }
                Err(err) => Err(err),
            },
            None => run_direct(command_name, &command).await,
        };
        self.unregister();
        outcome
    }

    fn unregister(&mut self) {
        self.binder.unpublish();
    }
}

impl Drop for SessionLink {
    fn drop(&mut self) {
        self.unregister();
    }
}

async fn run_direct(command_name: &str, command: &AgentCommand) -> Result<RunOutcome> {
    let mut child = match command.tokio().spawn() {
        Ok(child) => child,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(anyhow!(
                "'{command_name}' not found on PATH. Install the official {command_name} CLI first."
            ));
        }
        Err(err) => return Err(anyhow!("failed to launch {command_name}: {err}")),
    };
    tokio::select! {
        status = child.wait() => {
            let status = status.with_context(|| format!("waiting for {command_name}"))?;
            Ok(RunOutcome::Exited(status.code().unwrap_or(1)))
        }
        _ = tokio::signal::ctrl_c() => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            Ok(RunOutcome::Interrupted)
        }
    }
}

async fn run_bridged(bridge: &SessionBridge, command: &AgentCommand) -> Result<RunOutcome> {
    let runner = bridge.clone();
    let spec = command.launch_spec();
    let mut run = tokio::task::spawn_blocking(move || runner.run(spec));
    // In raw mode Ctrl+C is a key the agent receives, not a signal to agt.
    // What still reaches agt is a request to terminate (closed window, kill):
    // stop the agent so the terminal is restored before agt exits.
    tokio::select! {
        joined = &mut run => finished(joined),
        _ = termination_requested() => {
            bridge.kill();
            let _ = run.await;
            Ok(RunOutcome::Interrupted)
        }
    }
}

fn finished(
    joined: std::result::Result<anyhow::Result<u32>, tokio::task::JoinError>,
) -> Result<RunOutcome> {
    let code = joined.map_err(|err| anyhow!("session bridge stopped unexpectedly: {err}"))??;
    Ok(RunOutcome::Exited(i32::try_from(code).unwrap_or(1)))
}

#[cfg(unix)]
async fn termination_requested() {
    use tokio::signal::unix::{signal, SignalKind};
    let (Ok(mut terminate), Ok(mut hangup)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::hangup()),
    ) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = terminate.recv() => {}
        _ = hangup.recv() => {}
    }
}

#[cfg(windows)]
async fn termination_requested() {
    match tokio::signal::windows::ctrl_close() {
        Ok(mut close) => {
            close.recv().await;
        }
        Err(_) => std::future::pending().await,
    }
}

fn registry_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|base| base.join("Agentacle").join(SESSION_REGISTRY_DIR))
}

/// The bridge is opt-in: `AGT_SESSION_BRIDGE` wins, then the desktop app's
/// `sessionBridge` preference.
fn bridge_enabled() -> bool {
    if let Ok(value) = std::env::var("AGT_SESSION_BRIDGE") {
        return matches!(value.trim(), "1" | "true" | "on");
    }
    crate::runtime_cli::runtime_options().session_bridge
}

/// One-shot and housekeeping invocations finish by themselves and often have
/// their output parsed, so they run directly.
fn is_interactive_invocation(agent_id: &str, args: &[String]) -> bool {
    const ONE_SHOT_FLAGS: [&str; 6] = ["-p", "--print", "-h", "--help", "-v", "--version"];
    if args
        .iter()
        .any(|arg| ONE_SHOT_FLAGS.contains(&arg.as_str()))
    {
        return false;
    }
    let subcommands: &[&str] = match agent_id {
        "claude" => &[
            "mcp",
            "config",
            "update",
            "doctor",
            "install",
            "migrate-installer",
            "setup-token",
            "plugin",
            "auth",
        ],
        "codex" => &[
            "exec",
            "e",
            "login",
            "logout",
            "mcp",
            "mcp-server",
            "app-server",
            "completion",
            "apply",
            "a",
            "cloud",
            "sandbox",
            "debug",
            "features",
            "review",
        ],
        "gemini" => &["mcp", "extensions", "update"],
        _ => &[],
    };
    // Only the first word can be a subcommand; anything else is a prompt.
    !args
        .first()
        .is_some_and(|first| subcommands.contains(&first.as_str()))
}

/// Gateway that serves nothing but the session control routes. Used when the
/// agent talks to its official service directly (no proxying) and the bridge
/// is on.
pub(crate) struct NoRuntime;

#[async_trait::async_trait]
impl agentacle_gateway::RuntimeResolver for NoRuntime {
    async fn resolve(
        &self,
        _agent_id: &str,
        _incoming_model: Option<&str>,
    ) -> Option<agentacle_gateway::RuntimeTarget> {
        None
    }
}

pub(crate) fn control_only_gateway() -> Gateway {
    Gateway::new(Arc::new(NoRuntime))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| arg.to_string()).collect()
    }

    #[test]
    fn only_interactive_invocations_are_bridged() {
        for interactive in [
            &[][..],
            &["fix the failing test"],
            &["--resume"],
            &["--model", "opus", "review this"],
        ] {
            assert!(
                is_interactive_invocation("claude", &args(interactive)),
                "{interactive:?}"
            );
        }
        for one_shot in [
            &["-p", "summarise"][..],
            &["--print", "summarise"],
            &["--version"],
            &["mcp", "list"],
            &["update"],
        ] {
            assert!(
                !is_interactive_invocation("claude", &args(one_shot)),
                "{one_shot:?}"
            );
        }
        assert!(!is_interactive_invocation(
            "codex",
            &args(&["exec", "do it"])
        ));
        assert!(is_interactive_invocation("codex", &args(&["do it"])));
        // A prompt that merely mentions a subcommand word is still a prompt.
        assert!(is_interactive_invocation(
            "claude",
            &args(&["explain", "mcp"])
        ));
    }

    #[test]
    fn a_session_is_only_published_while_bridged() {
        let mut link = SessionLink {
            token: "t".into(),
            bridge: None,
            binder: SessionBinder::default(),
        };
        link.publish(
            1234,
            SessionInfo {
                agent_id: "claude",
                agent_name: "Claude Code",
                session_id: "cli-session-1-1",
                runtime_name: None,
                project: None,
            },
        );
        assert!(link.binder.published().is_none());
        assert!(!link.is_bridged());
    }

    fn descriptor(id: &str) -> SessionDescriptor {
        SessionDescriptor {
            session_id: id.into(),
            agent_session_ids: Vec::new(),
            agent_id: "claude".into(),
            agent_name: "Claude Code".into(),
            pid: 1,
            port: 1,
            token: "t".into(),
            project_id: None,
            project_name: None,
            project_path: None,
            cwd: "/".into(),
            runtime_name: None,
            started_at: chrono::Utc::now(),
        }
    }

    #[test]
    fn the_descriptor_follows_the_conversation_the_agent_is_in() {
        let dir = tempfile::tempdir().unwrap();
        let binder = SessionBinder::default();
        let on_disk = || {
            session_link::read_descriptor(dir.path(), "cli-session-1-1")
                .map(|descriptor| descriptor.agent_session_ids)
                .unwrap_or_default()
        };
        // Known before publishing (a resumed conversation).
        binder.observe("first");
        binder.publish(dir.path().to_path_buf(), descriptor("cli-session-1-1"));
        assert_eq!(on_disk(), ["first"]);
        // Side work, then the user switched conversation inside the agent.
        binder.observe("side");
        binder.observe("second");
        assert_eq!(on_disk(), ["first", "side", "second"]);
        // Back to the first one: it becomes the most recent again.
        binder.observe("first");
        assert_eq!(on_disk(), ["side", "second", "first"]);
        // Only the recent ones are kept.
        for n in 0..session_link::MAX_AGENT_SESSION_IDS {
            binder.observe(&format!("later-{n}"));
        }
        let kept = on_disk();
        assert_eq!(kept.len(), session_link::MAX_AGENT_SESSION_IDS);
        assert!(!kept.contains(&"first".to_string()));
        binder.unpublish();
        assert!(session_link::read_descriptor(dir.path(), "cli-session-1-1").is_none());
        // Nothing is written once the session is gone.
        binder.observe("third");
        assert!(session_link::read_descriptor(dir.path(), "cli-session-1-1").is_none());
    }

    #[test]
    fn a_resumed_conversation_is_known_from_the_command_line() {
        let id = "b29c7052-874c-4f86-8e11-f93abbc7ad81";
        let resumed = |agent: &str, list: &[&str]| resumed_session(agent, &args(list));
        assert_eq!(resumed("claude", &["--resume", id]).as_deref(), Some(id));
        assert_eq!(resumed("claude", &["-r", id]).as_deref(), Some(id));
        let joined = format!("--session-id={id}");
        assert_eq!(resumed("claude", &[joined.as_str()]).as_deref(), Some(id));
        assert_eq!(resumed("codex", &["resume", id]).as_deref(), Some(id));
        // A picker, a fork, or a prompt does not name the conversation.
        assert_eq!(resumed("claude", &["--resume"]), None);
        assert_eq!(resumed("claude", &["--resume", id, "--fork-session"]), None);
        assert_eq!(resumed("codex", &["resume", "--last"]), None);
        assert_eq!(resumed("codex", &["fix", id]), None);
        assert_eq!(resumed("gemini", &["--resume", id]), None);
    }

    #[cfg(not(windows))]
    #[test]
    fn commands_run_the_resolved_binary_directly_off_windows() {
        let mut command = AgentCommand::new(Path::new("/usr/bin/claude.cmd"), ["--resume"]);
        command.env("A", "1").env_remove("B");
        assert_eq!(command.args(), [OsString::from("--resume")]);
        let spec = command.launch_spec();
        assert_eq!(spec.program, OsString::from("/usr/bin/claude.cmd"));
        assert_eq!(spec.envs, [("A".to_string(), "1".to_string())]);
        assert_eq!(spec.env_remove, ["B"]);
    }
}
