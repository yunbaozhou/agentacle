//! Submit through Codex's local stdio protocol. Never pass prompts on the command line.
use super::{attachments::Image, Command, Duration, Result};
use serde_json::{json, Value};
use std::{fs::File, path::Path, process::Stdio};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

pub(super) fn occupied(home: &Path, id: &str) -> bool {
    if id.len() != 36 || uuid::Uuid::parse_str(id).is_err() {
        return false;
    }
    // An unlocked file can remain after the writer exits. Never create or remove it.
    let path = home
        .join(".codex/thread-writer-locks")
        .join(format!("{id}.lock"));
    File::open(path).is_ok_and(|file| {
        matches!(
            file.try_lock_shared(),
            Err(std::fs::TryLockError::WouldBlock)
        )
    })
}

async fn response(
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
    id: u64,
    error: &'static str,
) -> Result<Value> {
    // The add response echoes the input, including encoded images.
    const MAX: u64 = 60_000_000;
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = (&mut *reader)
            .take(MAX)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| error)?;
        if n == 0 || n as u64 == MAX {
            return Err(error);
        }
        let v: Value = serde_json::from_slice(&line).map_err(|_| error)?;
        if v["id"] == id && v.get("method").is_none() {
            if !v["error"].is_null() {
                return Err("queueUnavailable");
            }
            return Ok(v);
        }
    }
}

pub(super) async fn submit(
    mut command: Command,
    thread: &str,
    run: uuid::Uuid,
    prompt: String,
    images: &[Image],
) -> Result<()> {
    let mut child = command
        .args(["app-server", "--listen", "stdio://"])
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "missing")?;
    let mut stdin = child.stdin.take().ok_or("queueUnavailable")?;
    let mut reader = BufReader::new(child.stdout.take().ok_or("queueUnavailable")?);
    let mut failure = "queueUnavailable";
    let exchange = async {
        let init = json!({"id":1,"method":"initialize","params":{
            "clientInfo":{"name":"agentacle","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":true}
        }});
        stdin
            .write_all(format!("{init}\n").as_bytes())
            .await
            .map_err(|_| failure)?;
        let ready = response(&mut reader, 1, failure).await?;
        let home = ready["result"]["codexHome"].as_str().ok_or(failure)?;
        let expected = dirs::home_dir().ok_or(failure)?.join(".codex");
        if Path::new(home).canonicalize().map_err(|_| failure)?
            != expected.canonicalize().map_err(|_| failure)?
        {
            return Err(failure);
        }
        let mut input = vec![json!({"type":"text","text":prompt})];
        input.extend(
            images
                .iter()
                .map(|img| json!({"type":"image","url":img.data_url()})),
        );
        let request = json!({"id":2,"method":"thread/queue/add","params":{
            "threadId":thread,"clientUserMessageId":run.to_string(),"input":input
        }});
        let data = format!("{{\"method\":\"initialized\",\"params\":{{}}}}\n{request}\n");
        // Losing the acknowledgement does not prove the write failed. Never retry.
        failure = "queueUnknown";
        stdin
            .write_all(data.as_bytes())
            .await
            .map_err(|_| failure)?;
        let reply = response(&mut reader, 2, failure).await?;
        let receipt = &reply["result"]["queuedSubmission"];
        if receipt["clientUserMessageId"] != run.to_string()
            || receipt["id"].as_str().is_none_or(str::is_empty)
        {
            return Err(failure);
        }
        Ok(())
    };
    let result = tokio::time::timeout(Duration::from_secs(25), exchange)
        .await
        .unwrap_or(Err(failure));
    drop(stdin);
    drop(reader);
    // The caller only needs the queue receipt. kill_on_drop reaps app-server
    // after its protocol acknowledgement, without delaying the delivered UI.
    drop(child);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_live_writer_blocks_resume() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".codex/thread-writer-locks");
        std::fs::create_dir_all(&dir).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        assert!(!occupied(tmp.path(), &id));
        let lock = File::create(dir.join(format!("{id}.lock"))).unwrap();
        lock.lock().unwrap();
        assert!(occupied(tmp.path(), &id));
        drop(lock);
        assert!(!occupied(tmp.path(), &id));
    }

    #[tokio::test]
    async fn ignores_notifications_and_does_not_echo_errors() {
        let mut lines =
            &b"{\"method\":\"event\"}\n{\"id\":2,\"error\":{\"message\":\"private\"}}\n"[..];
        assert_eq!(
            response(&mut lines, 2, "queueUnknown").await,
            Err("queueUnavailable")
        );
        assert_eq!(
            response(&mut lines, 2, "queueUnknown").await,
            Err("queueUnknown")
        );
    }
}
