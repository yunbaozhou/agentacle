//! A single Windows PowerShell worker per active client, using the system
//! accessibility assembly. Only HWNDs go in and numeric geometry/state comes out.

use super::{Composer, Target};
use std::{io, path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
    time::timeout,
};

pub(super) struct Probe {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

impl Probe {
    pub fn spawn(target: &Target) -> io::Result<Self> {
        let exe = PathBuf::from(std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?)
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let script = include_str!("probe.ps1")
            .replace("__ADAPTER__", target.source)
            .replace("__CLIENT__", target.class);
        let mut child = Command::new(exe)
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &script,
            ])
            .creation_flags(0x0800_0000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        Ok(Self { child, lines })
    }

    pub async fn locate(&mut self, hwnd: isize) -> io::Result<Option<Composer>> {
        self.locate_within(hwnd, Duration::from_secs(5)).await
    }

    async fn locate_within(
        &mut self,
        hwnd: isize,
        limit: Duration,
    ) -> io::Result<Option<Composer>> {
        let request = format!("{hwnd}\n");
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(request.as_bytes())
            .await?;
        let line = timeout(limit, self.lines.next_line())
            .await??
            .ok_or(io::ErrorKind::BrokenPipe)?;
        Ok(parse(&line))
    }
}

fn parse(line: &str) -> Option<Composer> {
    let mut fields = line.split(',');
    let left = fields.next()?.parse().ok()?;
    let top = fields.next()?.parse().ok()?;
    let width = fields.next()?.parse().ok()?;
    let running = match fields.next()? {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    fields.next().is_none().then_some(Composer {
        left,
        top,
        width,
        running,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_complete_composer_frames() {
        assert!(!parse("-1263,1158,966,0").unwrap().running);
        assert!(parse("-1263,1158,966,1").unwrap().running);
        for invalid in ["", "1,2,3", "1,2,3,2", "1,2,3,0,extra", "text"] {
            assert!(parse(invalid).is_none());
        }
    }

    #[tokio::test]
    async fn worker_handles_multiple_requests_and_missing_controls() {
        let mut probe = Probe::spawn(&Target {
            exe: "fixture.exe",
            class: "Fixture",
            source: r#"public class Fixture {
                public static string Locate(System.IntPtr h) {
                    if (h.ToInt64() == 1) return "-1263,1158,966,1";
                    if (h.ToInt64() == 2) return "-1263,1158,966,0";
                    return null;
                }
            }"#,
        })
        .unwrap();
        // The first answer waits for PowerShell to start and compile the
        // adapter, which takes well over the normal limit on a cold CI runner.
        let first = probe.locate_within(1, Duration::from_secs(120)).await;
        assert!(first.unwrap().unwrap().running);
        assert!(!probe.locate(2).await.unwrap().unwrap().running);
        assert!(probe.locate(3).await.unwrap().is_none());
    }
}
