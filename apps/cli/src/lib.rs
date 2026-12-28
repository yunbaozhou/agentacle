use agentacle_agent_registry::AgentRegistry;
use agentacle_core::Platform;
use anyhow::Result;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};

mod alias;
mod launch;
mod runtime_cli;

#[derive(Debug, Parser)]
#[command(version, about = "AI 编码智能体运行时管理平台")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// 扫描已安装的 AI Agent
    Scan,
    /// 显示系统状态
    Status,
    /// 通过本地网关启动 Claude CLI
    Claude {
        #[command(subcommand)]
        action: Option<ClaudeAction>,
        /// 显示详细诊断信息
        #[arg(short = 'v', long = "verbose", global = true)]
        verbose: bool,
        /// 传递给官方 claude CLI 的参数
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// 通过本地网关启动官方 Codex CLI
    Codex {
        #[command(subcommand)]
        action: Option<CodexAction>,
        /// 显示详细诊断信息
        #[arg(short = 'v', long = "verbose", global = true)]
        verbose: bool,
        /// 传递给官方 codex CLI 的参数
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// 通过本地网关启动 Gemini CLI
    Gemini {
        #[command(subcommand)]
        action: Option<GeminiAction>,
        /// 显示详细诊断信息
        #[arg(short = 'v', long = "verbose", global = true)]
        verbose: bool,
        /// 传递给官方 gemini CLI 的参数
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// 安装命令行代理
    InstallAlias,
    /// 卸载命令行代理（移除 shim 文件和 PATH 条目）
    UninstallAlias,
}

#[derive(Debug, Subcommand)]
enum ClaudeAction {
    /// 列出所有运行时
    List,
    /// 临时选择运行时（仅当前窗口有效）
    Pick {
        /// 运行时名称（不指定则交互式选择）
        name: Option<String>,
    },
    /// 设置默认运行时（永久生效）
    Set {
        /// 运行时名称（不指定则交互式选择）
        name: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum CodexAction {
    /// List all runtimes
    List,
    /// Pick a runtime for the next launch only
    Pick {
        /// Runtime name; omit for interactive selection
        name: Option<String>,
    },
    /// Set the persistent default runtime
    Set {
        /// Runtime name; omit for interactive selection
        name: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum GeminiAction {
    /// List all runtimes
    List,
    /// Pick a runtime for the next launch only
    Pick {
        /// Runtime name; omit for interactive selection
        name: Option<String>,
    },
    /// Set the persistent default runtime
    Set {
        /// Runtime name; omit for interactive selection
        name: Option<String>,
    },
}

pub async fn run() -> Result<()> {
    let command_name: &'static str = Box::leak(actual_command_name().into_boxed_str());
    let command = Cli::command().name(command_name);
    let matches = command.clone().get_matches();
    let cli = Cli::from_arg_matches(&matches)?;
    match cli.command {
        Commands::Scan => scan(),
        Commands::Status => status().await,
        Commands::Claude {
            action,
            verbose,
            args,
        } => match action {
            Some(ClaudeAction::List) => runtime_cli::list_runtimes().await,
            Some(ClaudeAction::Pick { name }) => runtime_cli::pick_runtime(name).await,
            Some(ClaudeAction::Set { name }) => runtime_cli::set_default_runtime(name).await,
            None => runtime_cli::launch_claude(verbose, args).await,
        },
        Commands::Codex {
            action,
            verbose,
            args,
        } => match action {
            Some(CodexAction::List) => runtime_cli::list_codex_runtimes().await,
            Some(CodexAction::Pick { name }) => runtime_cli::pick_codex_runtime(name).await,
            Some(CodexAction::Set { name }) => runtime_cli::set_codex_default_runtime(name).await,
            None => runtime_cli::launch_codex(verbose, args).await,
        },
        Commands::Gemini {
            action,
            verbose,
            args,
        } => match action {
            Some(GeminiAction::List) => runtime_cli::list_gemini_runtimes().await,
            Some(GeminiAction::Pick { name }) => runtime_cli::pick_gemini_runtime(name).await,
            Some(GeminiAction::Set { name }) => runtime_cli::set_gemini_default_runtime(name).await,
            None => runtime_cli::launch_gemini(verbose, args).await,
        },
        Commands::InstallAlias => alias::install_alias(),
        Commands::UninstallAlias => alias::uninstall_alias(),
    }
}

fn actual_command_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "agt".to_string())
}

fn scan() -> Result<()> {
    let registry = AgentRegistry::builtin();
    let detected = registry.detect(Platform::current());
    println!("{}", serde_json::to_string_pretty(&detected)?);
    Ok(())
}

/// What `agt` can see on this machine: installed agents, and which runtime
/// each one would launch with.
async fn status() -> Result<()> {
    scan()?;
    for (agent, list) in [
        ("claude", runtime_cli::list_runtimes().await),
        ("codex", runtime_cli::list_codex_runtimes().await),
        ("gemini", runtime_cli::list_gemini_runtimes().await),
    ] {
        if let Err(err) = list {
            println!("{agent}: {err}");
        }
    }
    Ok(())
}
