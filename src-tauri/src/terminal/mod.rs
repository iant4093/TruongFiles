//! PTYs belong to exactly one workspace. The master is drained on a dedicated
//! thread. Renderer acknowledgements limit buffered output to half a MiB.
mod group;
mod shell;
use crate::{
    error::{blocking, AppError, ResultOf},
    vfs::VfsUri,
};
use parking_lot::{Condvar, Mutex};
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;
use shell::{Choice, Shell};
use std::{
    collections::HashMap,
    io::{Read, Write},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};
use tauri::{
    ipc::{Channel, Response},
    Manager, State, WebviewWindow,
};

fn failed(e: impl std::fmt::Display) -> AppError {
    AppError::Worker(format!("Terminal error. {e}"))
}
fn missing() -> AppError {
    AppError::InvalidSession("Terminal is no longer active.".into())
}
fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols: cols.clamp(2, 1000),
        rows: rows.clamp(1, 500),
        pixel_height: 0,
        pixel_width: 0,
    }
}

#[derive(Serialize)]
pub struct Opened {
    id: String,
    name: String,
}
struct Session {
    label: String,
    shell: Shell,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    writer: Mutex<Option<mpsc::SyncSender<Vec<u8>>>>,
    group: Mutex<Option<group::Group>>,
    killer: Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>,
    pending: AtomicUsize,
    closing: AtomicBool,
    finished: Mutex<bool>,
    reaped: Condvar,
}
impl Session {
    fn kill(&self) {
        if !self.closing.swap(true, Ordering::AcqRel) {
            self.writer.lock().take();
            self.group.lock().take();
            if let Some(mut killer) = self.killer.lock().take() {
                let _ = killer.kill();
            }
        }
    }
    fn wait(&self, timeout: Duration) -> bool {
        let mut done = self.finished.lock();
        if !*done {
            self.reaped.wait_for(&mut done, timeout);
        }
        *done
    }
    fn resize(&self, cols: u16, rows: u16) -> ResultOf<()> {
        self.master
            .lock()
            .as_ref()
            .ok_or_else(missing)?
            .resize(size(cols, rows))
            .map_err(failed)
    }
    fn send(&self, bytes: Vec<u8>) -> ResultOf<()> {
        if bytes.len() > 64 * 1024 {
            return Err(AppError::Unsupported(
                "Send at most 64 KiB per terminal input.".into(),
            ));
        }
        self.writer
            .lock()
            .as_ref()
            .ok_or_else(missing)?
            .try_send(bytes)
            .map_err(|_| AppError::Busy("Terminal input is busy. Try again.".into()))
    }
}
#[derive(Clone, Default)]
pub struct Terminals(Arc<Mutex<HashMap<String, Arc<Session>>>>);
impl Terminals {
    pub(crate) fn active(&self, owner: Option<&str>) -> bool {
        self.0.lock().values().any(|s| {
            owner.is_none_or(|label| label == s.label) && !s.closing.load(Ordering::Acquire)
        })
    }
    fn get(&self, label: &str, id: &str) -> ResultOf<Arc<Session>> {
        self.0
            .lock()
            .get(id)
            .filter(|s| s.label == label)
            .cloned()
            .ok_or_else(missing)
    }
    pub fn close_window(&self, label: &str) {
        self.stop(Some(label));
    }
    pub fn shutdown(&self) {
        self.stop(None);
    }
    fn stop(&self, owner: Option<&str>) {
        let active = self
            .0
            .lock()
            .values()
            .filter(|s| owner.is_none_or(|name| s.label == name))
            .cloned()
            .collect::<Vec<_>>();
        for session in &active {
            session.kill();
        }
        if owner.is_none() {
            for session in active {
                session.wait(Duration::from_secs(2));
            }
        }
    }
    fn start(
        &self,
        label: String,
        shell: Shell,
        command: CommandBuilder,
        initial: PtySize,
        mut forward: impl FnMut(Vec<u8>) -> bool + Send + 'static,
    ) -> ResultOf<Opened> {
        let id = uuid::Uuid::new_v4().to_string();
        let name = shell.label().to_owned();
        if self.0.lock().len() >= 64 {
            return Err(AppError::Busy(
                "Close a terminal before opening more sessions.".into(),
            ));
        }
        let pair = native_pty_system().openpty(initial).map_err(failed)?;
        let mut output = pair.master.try_clone_reader().map_err(failed)?;
        let mut input = pair.master.take_writer().map_err(failed)?;
        let mut child = pair.slave.spawn_command(command).map_err(failed)?;
        drop(pair.slave);
        let group = match group::attach(&*child) {
            Ok(group) => group,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let (tx, rx) = mpsc::sync_channel(128);
        let session = Arc::new(Session {
            label,
            shell,
            master: Mutex::new(Some(pair.master)),
            writer: Mutex::new(Some(tx)),
            group: Mutex::new(Some(group)),
            killer: Mutex::new(Some(child.clone_killer())),
            pending: AtomicUsize::new(0),
            closing: AtomicBool::new(false),
            finished: Mutex::new(false),
            reaped: Condvar::new(),
        });
        self.0.lock().insert(id.clone(), Arc::clone(&session));
        let writing = Arc::clone(&session);
        thread::spawn(move || {
            while let Ok(bytes) = rx.recv() {
                if writing.closing.load(Ordering::Acquire) {
                    break;
                }
                if input.write_all(&bytes).and_then(|_| input.flush()).is_err() {
                    writing.kill();
                    break;
                }
            }
        });
        let reading = Arc::clone(&session);
        thread::spawn(move || {
            let mut buf = [0; 16 * 1024];
            loop {
                let count = match output.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                while reading.pending.load(Ordering::Acquire) > 512 * 1024
                    && !reading.closing.load(Ordering::Acquire)
                {
                    thread::sleep(Duration::from_millis(8));
                }
                reading.pending.fetch_add(count, Ordering::AcqRel);
                if !forward(buf[..count].to_vec()) {
                    reading.kill();
                    break;
                }
            }
            // A zero length frame is sent after all terminal bytes.
            forward(Vec::new());
        });
        let weak = Arc::downgrade(&self.0);
        let key = id.clone();
        thread::spawn(move || {
            let _ = child.wait();
            session.closing.store(true, Ordering::Release);
            session.killer.lock().take();
            session.group.lock().take();
            session.writer.lock().take();
            session.master.lock().take();
            if let Some(all) = weak.upgrade() {
                all.lock().remove(&key);
            }
            *session.finished.lock() = true;
            session.reaped.notify_all();
        });
        Ok(Opened { id, name })
    }
}

#[tauri::command]
pub async fn pty_spawn(
    window: WebviewWindow,
    state: State<'_, Terminals>,
    cwd: Option<VfsUri>,
    shell: Choice,
    cols: u16,
    rows: u16,
    on_output: Channel<Response>,
) -> ResultOf<Opened> {
    let _activity = window.state::<crate::commands::AppState>().begin_action()?;
    let terms = state.inner().clone();
    blocking(move || {
        let (shell, cmd) = shell::prepare(cwd.as_ref(), shell, window.path().home_dir()?)?;
        let opened = terms.start(
            window.label().into(),
            shell,
            cmd,
            size(cols, rows),
            move |data| on_output.send(Response::new(data)).is_ok(),
        )?;
        if window.get_webview_window(window.label()).is_none() {
            if let Ok(session) = terms.get(window.label(), &opened.id) {
                session.kill();
            }
            return Err(missing());
        }
        Ok(opened)
    })
    .await
}
#[tauri::command]
pub fn pty_write(
    window: WebviewWindow,
    state: State<'_, Terminals>,
    id: String,
    data: String,
) -> ResultOf<()> {
    state.get(window.label(), &id)?.send(data.into_bytes())
}
#[tauri::command]
pub fn pty_ack(window: WebviewWindow, state: State<'_, Terminals>, id: String, count: usize) {
    if let Ok(session) = state.get(window.label(), &id) {
        let _ = session
            .pending
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                Some(n.saturating_sub(count))
            });
    }
}
#[tauri::command]
pub fn pty_cwd(
    window: WebviewWindow,
    state: State<'_, Terminals>,
    id: String,
    cwd: VfsUri,
) -> ResultOf<()> {
    let session = state.get(window.label(), &id)?;
    session.send(session.shell.change_directory(&cwd)?.into_bytes())
}
#[tauri::command]
pub async fn pty_resize(
    window: WebviewWindow,
    state: State<'_, Terminals>,
    id: String,
    cols: u16,
    rows: u16,
) -> ResultOf<()> {
    let session = state.get(window.label(), &id)?;
    blocking(move || session.resize(cols, rows)).await
}
#[tauri::command]
pub async fn pty_kill(
    window: WebviewWindow,
    state: State<'_, Terminals>,
    id: String,
) -> ResultOf<()> {
    let Ok(session) = state.get(window.label(), &id) else {
        return Ok(());
    };
    blocking(move || {
        session.kill();
        if session.wait(Duration::from_secs(3)) {
            Ok(())
        } else {
            Err(AppError::Busy("Waiting for the shell to exit.".into()))
        }
    })
    .await
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hidden_fixture_pty_resizes_writes_and_reaps() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let (kind, mut command) = (
            Shell::Cmd,
            CommandBuilder::new(shell::system_dir().join("cmd.exe")),
        );
        #[cfg(windows)]
        command.args(["/d", "/q", "/k"]);
        #[cfg(unix)]
        let (kind, mut command) = (Shell::Posix, CommandBuilder::new("/bin/sh"));
        #[cfg(unix)]
        command.arg("-i");
        command.cwd(dir.path());
        let state = crate::commands::AppState::new(dir.path().to_owned());
        let terms = state.terminals.clone();
        assert!(state.busy_reason().is_none());
        let (tx, rx) = mpsc::channel();
        let opened = terms
            .start("a".into(), kind, command, size(80, 24), move |v| {
                tx.send(v).is_ok()
            })
            .unwrap();
        assert!(terms.get("b", &opened.id).is_err());
        assert!(terms.active(Some("a")) && !terms.active(Some("b")));
        assert!(state.busy_reason().unwrap().contains("terminal"));
        let session = terms.get("a", &opened.id).unwrap();
        session.resize(100, 30).unwrap();
        let text = if cfg!(windows) {
            "echo fixture>result.txt\recho session-ready\r"
        } else {
            "echo fixture > result.txt\recho session-ready\r"
        };
        let mut cursor_replied = false;
        let mut submitted = false;
        if cfg!(unix) {
            session.send(text.as_bytes().to_vec()).unwrap();
            submitted = true;
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut result = Vec::new();
        while std::time::Instant::now() < deadline {
            if let Ok(bytes) = rx.recv_timeout(Duration::from_millis(200)) {
                if bytes.is_empty() {
                    break;
                }
                result.extend(bytes);
                // portable-pty opts into ConPTY's cursor inheritance. Emulate
                // xterm's position reply before sending shell input.
                if !cursor_replied && result.windows(4).any(|w| w == b"\x1b[6n") {
                    session.send(b"\x1b[1;1R".to_vec()).unwrap();
                    cursor_replied = true;
                }
                if !submitted && result.contains(&b'>') {
                    session.send(text.as_bytes().to_vec()).unwrap();
                    submitted = true;
                }
                if String::from_utf8_lossy(&result).contains("session-ready")
                    && dir.path().join("result.txt").exists()
                {
                    break;
                }
            }
        }
        terms.close_window("other");
        assert!(!session.closing.load(Ordering::Acquire));
        terms.close_window("a");
        assert!(
            session.wait(Duration::from_secs(10)),
            "child was not reaped"
        );
        assert!(terms.0.lock().is_empty());
        assert!(state.busy_reason().is_none());
        assert!(
            String::from_utf8_lossy(&result).contains("session-ready"),
            "no terminal output"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("result.txt"))
                .unwrap()
                .trim(),
            "fixture"
        );
    }
}
