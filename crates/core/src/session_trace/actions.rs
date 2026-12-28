//! Only fixed action labels cross the trace boundary. Never evaluate recorded code.
use serde_json::Value;

fn command(line: &str) -> Option<&'static str> {
    let mut words = line.split_ascii_whitespace();
    let program = words.next()?.to_ascii_lowercase();
    let sub = words.next().unwrap_or_default();
    Some(match program.as_str() {
        "git" | "git.exe" => match sub {
            "status" => "status",
            "remote" => "remote",
            "branch" => "branches",
            "worktree" => "worktrees",
            "diff" if words.take(6).any(|w| matches!(w, "--cached" | "--staged")) => "staged",
            "diff" => "diff",
            "log" => "log",
            "show" => "show",
            "rev-parse" => "revision",
            "ls-remote" => "remoteRefs",
            "add" => "stage",
            "commit" => "commit",
            "push" => "push",
            "fetch" => "fetch",
            "pull" => "pull",
            "merge" => "merge",
            _ => "git",
        },
        "rg" | "grep" | "select-string" if sub != "--files" => "search",
        "rg" | "ls" | "get-childitem" | "dir" => "list",
        "cat" | "head" | "tail" | "get-content" => "read",
        "cargo" | "npm" | "pnpm" | "yarn" | "bun" | "go" => {
            let task = if sub == "run" { words.next()? } else { sub };
            match task {
                "test" => "test",
                "build" => "build",
                "check" | "clippy" | "lint" | "typecheck" => "check",
                _ => return None,
            }
        }
        "tsc" | "eslint" => "check",
        "pytest" | "vitest" => "test",
        _ => return None,
    })
}

fn from_input(input: &Value) -> Option<&'static str> {
    let cmd = input
        .get("cmd")
        .or_else(|| input.get("command"))
        .unwrap_or(input);
    if let Some(parts) = cmd.as_array() {
        if parts.len() == 3 && matches!(parts[1].as_str(), Some("-c" | "-lc" | "-Command")) {
            return command(parts[2].as_str()?);
        }
        let words = parts
            .iter()
            .take(8)
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        return command(&words.join(" "));
    }
    command(cmd.as_str()?)
}

// Codex also wraps shell commands in a JS exec tool. Recognize literal command
// fields and arrays of commands. Unrecognized expressions retain the tool name.
fn wrapped(code: &str) -> Vec<&'static str> {
    let mut found = Vec::new();
    let mut record = |action: Option<&'static str>| {
        if let Some(key) = action {
            if !found.contains(&key) {
                found.push(key);
            }
        }
    };
    for rest in code.split("exec_command(").skip(1).take(32) {
        let Some(fields) = rest.trim_start().strip_prefix('{') else {
            continue;
        };
        let Some(value) = fields
            .trim_start()
            .strip_prefix("cmd")
            .or_else(|| fields.trim_start().strip_prefix("\"cmd\""))
            .and_then(|s| s.trim_start().strip_prefix(':'))
            .map(str::trim_start)
        else {
            continue;
        };
        let Some(quote @ ('"' | '\'' | '`')) = value.chars().next() else {
            continue;
        };
        if let Some((line, _)) = value[1..].split_once(quote) {
            record(command(line));
        }
    }
    for rest in code.split("))(").skip(1).take(8) {
        let Some(mut items) = rest.trim_start().strip_prefix('[') else {
            continue;
        };
        for _ in 0..32 {
            let item = items.trim_start();
            let Some(quote @ ('"' | '\'' | '`')) = item.chars().next() else {
                break;
            };
            let Some((line, tail)) = item[1..].split_once(quote) else {
                break;
            };
            record(command(line));
            let Some(next) = tail.trim_start().strip_prefix(',') else {
                break;
            };
            items = next;
        }
    }
    if found.is_empty() && code.contains("tools.apply_patch(") {
        found.push("edit");
    }
    found
}

pub(crate) fn identify(name: &str, call: &Value) -> Vec<&'static str> {
    let tool = name.rsplit('.').next().unwrap_or(name).to_ascii_lowercase();
    let input = call.get("arguments").unwrap_or(&call["input"]);
    let key = match tool.as_str() {
        "read" | "read_file" | "readfile" => "read",
        "write" | "write_file" | "writefile" => "write",
        "edit" | "multiedit" | "apply_patch" | "replace_in_file" => "edit",
        "grep" | "search_files" | "search_content" => "search",
        "glob" | "list_files" | "list_dir" => "list",
        "websearch" | "web_search" => "web",
        "request_user_input" | "request_user_input_async" | "askuserquestion" => "question",
        "wait" | "write_stdin" => "wait",
        "exec" | "exec_command" | "shell" | "shell_command" | "bash" | "powershell"
        | "run_shell" | "execute_command" | "run_command" => {
            if let Some(raw) = input.as_str() {
                if raw.len() > 64 * 1024 {
                    return vec![];
                }
                if let Ok(args) = serde_json::from_str::<Value>(raw) {
                    return from_input(&args).into_iter().collect();
                }
                if tool == "exec" {
                    return command(raw).map_or_else(|| wrapped(raw), |key| vec![key]);
                }
            }
            return from_input(input).into_iter().collect();
        }
        _ => return vec![],
    };
    vec![key]
}
