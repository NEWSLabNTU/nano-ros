//! Rerunning the passes when the sources change.
//!
//! One refresh runs at a time. Requests that arrive while one runs, or
//! within the settle time of each other (an editor's save is several
//! events), coalesce into the next run.

use std::{path::PathBuf, sync::Arc, time::Duration};

use tokio::sync::mpsc;

use crate::server::{State, Status};

/// How long the sources must stay quiet before a refresh starts.
const SETTLE: Duration = Duration::from_millis(300);

/// Ask for a refresh.
#[derive(Clone)]
pub struct Handle(mpsc::Sender<()>);

impl Handle {
    /// A handle and the receiving end it feeds, for a caller (a test) that
    /// drains requests itself.
    #[cfg(test)]
    pub fn channel() -> (Handle, mpsc::Receiver<()>) {
        let (tx, rx) = mpsc::channel(1);
        (Handle(tx), rx)
    }

    pub fn request(&self) {
        // Full means a refresh is already queued, which covers this one.
        let _ = self.0.try_send(());
    }
}

/// The steps a refresh runs, in order, each in the workspace: what the
/// resolved model and the view file are made by. Both are no-ops on
/// unchanged inputs.
pub fn steps(nros: &std::path::Path) -> Vec<Vec<String>> {
    let n = nros.display().to_string();
    vec![
        vec![n.clone(), "configure".into()],
        vec![n, "dev".into(), "view-data".into()],
    ]
}

pub fn spawn(state: Arc<State>, nros: PathBuf) -> Handle {
    let (tx, mut rx) = mpsc::channel::<()>(1);
    let handle = Handle(tx);
    state.set_refresh(handle.clone());
    tokio::spawn(async move {
        while rx.recv().await.is_some() {
            tokio::time::sleep(SETTLE).await;
            while rx.try_recv().is_ok() {}
            state.set_status(Status::new("refreshing", "", state.status().stale));
            let outcome = run(&state, &nros).await;
            let n = state.load_views();
            state.set_status(match outcome {
                Ok(()) if n == 0 => Status::new(
                    "error",
                    "the workspace has no resolved bringup: `nros configure` found nothing to view",
                    false,
                ),
                Ok(()) => Status::new("ok", "", false),
                Err(e) => Status::new("error", e, true),
            });
        }
    });
    handle
}

/// Run each step; the first that fails ends the refresh with its output.
async fn run(state: &State, nros: &std::path::Path) -> Result<(), String> {
    for argv in steps(nros) {
        let out = tokio::process::Command::new(&argv[0])
            .args(&argv[1..])
            .current_dir(&state.ws)
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .map_err(|e| format!("starting `{}`: {e}", argv.join(" ")))?;
        if !out.status.success() {
            let text = String::from_utf8_lossy(&out.stderr);
            let text = if text.trim().is_empty() {
                String::from_utf8_lossy(&out.stdout)
            } else {
                text
            };
            return Err(format!(
                "`{}` failed:\n{}",
                argv[1..].join(" "),
                tail(&text, 40)
            ));
        }
    }
    Ok(())
}

/// The last `n` lines of `text`.
fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refresh_configures_then_writes_the_view() {
        let s = steps(std::path::Path::new("/sdk/bin/nros"));
        assert_eq!(s[0], ["/sdk/bin/nros", "configure"]);
        assert_eq!(s[1], ["/sdk/bin/nros", "dev", "view-data"]);
    }

    #[test]
    fn an_error_keeps_its_last_lines() {
        let t: String = (1..=50).map(|i| format!("l{i}\n")).collect();
        let k = tail(&t, 3);
        assert_eq!(k, "l48\nl49\nl50");
    }

    /// A failing step reaches the page as an error status, the views marked
    /// stale, and the views already shown are kept.
    #[tokio::test]
    async fn a_failed_refresh_keeps_the_views_and_marks_them_stale() {
        let ws = tempfile::tempdir().unwrap();
        let v = ws.path().join("build/nros/view");
        std::fs::create_dir_all(&v).unwrap();
        std::fs::write(v.join("demo.json"), "{}").unwrap();
        let state = Arc::new(State::new(ws.path().to_path_buf(), 1, None));
        state.load_views();
        // `false` stands in for an `nros` whose configure fails.
        let h = spawn(state.clone(), PathBuf::from("false"));
        h.request();
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if state.status().state == "error" {
                break;
            }
        }
        let s = state.status();
        assert_eq!(s.state, "error", "{s:?}");
        assert!(s.stale);
        assert!(s.message.contains("configure"), "{}", s.message);
        assert_eq!(crate::server::read_views(ws.path()).len(), 1);
    }
}
