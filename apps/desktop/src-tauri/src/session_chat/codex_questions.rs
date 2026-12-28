//! Answer the desktop-owned composer. A separate app-server cannot steer
//! its turn, and a queued message would be delivered to a later turn.
use super::{acquire, chat, codex_queue, interactive, resolve, session_inventory, Result, Target};
use serde::Serialize;
use std::{collections::VecDeque, process::Stdio, sync::Mutex, time::Duration};
use tauri_plugin_shell::ShellExt;
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

const EXPIRED: &str = "expiredDecision";
const UNAVAILABLE: &str = "codexQuestionUnavailable";
const INVALID: &str = "invalidDecision";

// Codex only writes nonempty answers to the transcript. Keep skipped item
// identities in memory, and guard against resending while the writer catches up.
struct Sent {
    thread: String,
    id: String,
    skipped: bool,
}

static SENT: Mutex<VecDeque<Sent>> = Mutex::new(VecDeque::new());

pub(super) fn remove_skipped(thread: &str, history: &mut chat::History) {
    if history.pending_questions.is_empty() {
        return;
    }
    if let Ok(sent) = SENT.lock() {
        history.pending_questions.retain(|q| {
            !sent
                .iter()
                .any(|s| s.thread == thread && s.id == q.id && s.skipped)
        });
        history.codex_question = !history.pending_questions.is_empty();
    }
}

#[derive(Serialize)]
struct Request {
    title: String,
    questions: Vec<chat::CodexQuestion>,
    answers: Vec<String>,
}

fn validate(questions: &[chat::CodexQuestion], id: &str, answers: &[String]) -> Result<()> {
    let current = questions
        .iter()
        .map(|q| q.id.as_str())
        .collect::<Vec<_>>()
        .join(".");
    if questions.is_empty() || current != id {
        return Err(EXPIRED);
    }
    // An empty answer is an explicit Skip for that step.
    if answers.len() != questions.len()
        || answers.iter().any(|answer| {
            !answer.is_empty()
                && (answer.trim().is_empty()
                    || answer.chars().count() > 4000
                    || !interactive::visible(answer))
        })
    {
        return Err(INVALID);
    }
    Ok(())
}

fn prepare(target: &Target, id: &str, answers: Vec<String>) -> Result<Request> {
    let (home, session) = resolve(target)?;
    if session.codex_cli || !codex_queue::occupied(&home, &target.session_id) {
        return Err(EXPIRED);
    }
    let mut history = chat::history(&home, &session).map_err(|_| EXPIRED)?;
    remove_skipped(&target.session_id, &mut history);
    let questions = history.pending_questions;
    validate(&questions, id, &answers)?;
    if SENT
        .lock()
        .map_err(|_| EXPIRED)?
        .iter()
        .any(|s| s.thread == target.session_id && questions.iter().any(|q| q.id == s.id))
    {
        return Err(EXPIRED);
    }
    let sessions = session_inventory(true);
    let title = sessions
        .iter()
        .find(|s| s.file == session.file)
        .and_then(|s| s.title.clone())
        .ok_or(UNAVAILABLE)?;
    // The Windows accessibility tree exposes the active toolbar title, not
    // the thread UUID. Never pick between two threads with the same title.
    if sessions.iter().any(|s| {
        s.activity.agent_id == "codex" && s.file != session.file && s.title.as_ref() == Some(&title)
    }) {
        return Err(UNAVAILABLE);
    }
    Ok(Request {
        title,
        questions,
        answers,
    })
}

async fn invoke(request: &Request) -> Result<bool> {
    let exe = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .ok_or(UNAVAILABLE)?
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut child = Command::new(exe)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("codex_questions.ps1"),
        ])
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| UNAVAILABLE)?;
    // Only constant code on argv. No user text in shell syntax, clipboard or logs.
    let data = serde_json::to_vec(request).map_err(|_| INVALID)?;
    let mut input = child.stdin.take().ok_or(UNAVAILABLE)?;
    input.write_all(&data).await.map_err(|_| UNAVAILABLE)?;
    drop(input);
    match child.wait().await.map_err(|_| EXPIRED)?.code() {
        Some(0) => Ok(true),
        Some(2) => Ok(false), // No matching active thread. No input was attempted.
        Some(3) => Err(UNAVAILABLE),
        _ => Err(EXPIRED),
    }
}

pub(super) async fn submit(
    window: tauri::WebviewWindow,
    target: Target,
    id: String,
    answers: Vec<String>,
) -> Result<()> {
    // Even different threads can be sharing a single desktop window.
    static DESKTOP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _desktop = DESKTOP.try_lock().map_err(|_| UNAVAILABLE)?;
    let (_lease, _stop) = acquire(&target, uuid::Uuid::new_v4()).map_err(|_| EXPIRED)?;
    let mut state = (target, id, answers);
    for attempt in 0..2 {
        let (request, target, id) = tauri::async_runtime::spawn_blocking(move || {
            let (target, id, answers) = state;
            prepare(&target, &id, answers).map(|request| (request, target, id))
        })
        .await
        .map_err(|_| UNAVAILABLE)??;
        let limit = Duration::from_secs(20 + 15 * request.questions.len() as u64);
        if timeout(limit, invoke(&request))
            .await
            .map_err(|_| EXPIRED)??
        {
            let mut sent = SENT.lock().map_err(|_| EXPIRED)?;
            for (question, answer) in request.questions.into_iter().zip(request.answers) {
                sent.push_back(Sent {
                    thread: target.session_id.clone(),
                    id: question.id,
                    skipped: answer.is_empty(),
                });
            }
            while sent.len() > 128 {
                sent.pop_front();
            }
            return Ok(());
        }
        if attempt != 0 {
            return Err(UNAVAILABLE);
        }
        #[allow(deprecated)]
        window
            .shell()
            .open(format!("codex://threads/{}", target.session_id), None)
            .map_err(|_| UNAVAILABLE)?;
        tokio::time::sleep(Duration::from_millis(800)).await;
        state = (target, id, request.answers);
    }
    Err(UNAVAILABLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_editor_distinguishes_trailing_breaks_from_drafts() {
        // Run only the state check with fake UIA patterns, never the desktop driver.
        let script = include_str!("codex_questions.ps1");
        let start = script.find("function Get-AnswerState").unwrap();
        let end = script[start..].find("\n}").unwrap() + start + 2;
        let checks = r#"
            $edit = [pscustomobject]@{ Current = @{ Value = [string][char]10 } }
            $radio = [pscustomobject]@{ Current = @{ Name = 'A'; IsSelected = $false } }
            foreach ($node in @($edit, $radio)) {
                Add-Member -InputObject $node -MemberType ScriptMethod -Name GetCurrentPattern -Value { $this }
            }
            $panel = @{ Edit = $edit; Radios = @($radio) }
            if ((Get-AnswerState $panel 'A' 0) -ne 'empty') { exit 1 }
            if ((Get-AnswerState $panel '' -1) -ne 'ready') { exit 2 }
            $radio.Current.IsSelected = $true
            if ((Get-AnswerState $panel 'A' 0) -ne 'ready') { exit 3 }
            if ((Get-AnswerState $panel 'B' 1) -ne 'conflict') { exit 4 }
            if ((Get-AnswerState $panel '' -1) -ne 'conflict') { exit 5 }
            $edit.Current.Value = 'draft' + [char]13 + [char]10
            if ((Get-AnswerState $panel 'A' 0) -ne 'conflict') { exit 6 }
            $radio.Current.IsSelected = $false
            if ((Get-AnswerState $panel 'draft' -1) -ne 'ready') { exit 7 }
            if ((Get-AnswerState $panel '' -1) -ne 'conflict') { exit 8 }
            $edit.Current.Value = ' '
            if ((Get-AnswerState $panel 'A' 0) -ne 'conflict') { exit 9 }
        "#;
        let status = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!(
                "$ErrorActionPreference = 'Stop'\n{}\n{checks}",
                &script[start..end]
            ))
            .status()
            .unwrap();
        assert!(status.success(), "editor check failed: {status}");
    }

    #[test]
    fn skips_are_scoped_to_the_exact_thread_and_item() {
        let thread = uuid::Uuid::new_v4().to_string();
        let mut history = chat::History {
            codex_question: true,
            pending_questions: ["one", "two"]
                .map(|id| chat::CodexQuestion {
                    id: id.into(),
                    title: "Which?".into(),
                    options: vec![],
                })
                .to_vec(),
            ..Default::default()
        };
        SENT.lock().unwrap().push_back(Sent {
            thread: thread.clone(),
            id: "one".into(),
            skipped: true,
        });
        remove_skipped("different", &mut history);
        assert_eq!(history.pending_questions.len(), 2);
        remove_skipped(&thread, &mut history);
        assert!(history.codex_question);
        assert_eq!(history.pending_questions.len(), 1);
        assert_eq!(history.pending_questions[0].id, "two");
        SENT.lock().unwrap().retain(|s| s.thread != thread);
    }

    #[test]
    fn answers_must_match_the_current_batch_in_order() {
        let rows = ["a", "b"].map(|id| chat::CodexQuestion {
            id: id.into(),
            title: "Question".into(),
            options: vec!["Option".into()],
        });
        let answers = ["Option".into(), String::new()];
        assert_eq!(validate(&rows, "a.b", &answers), Ok(()));
        assert_eq!(validate(&rows, "b.a", &answers), Err(EXPIRED));
        assert_eq!(validate(&rows[1..], "a.b", &answers), Err(EXPIRED));
        assert_eq!(validate(&[], "", &[]), Err(EXPIRED));
        assert_eq!(validate(&rows, "a.b", &answers[..1]), Err(INVALID));
        for text in [" ", "api_key", "test\u{202e}"] {
            assert_eq!(
                validate(&rows, "a.b", &["custom".into(), text.into()]),
                Err(INVALID)
            );
        }
    }
}
