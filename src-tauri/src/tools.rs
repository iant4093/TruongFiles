use crate::error::{AppError, ResultOf};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// Tools are packaged next to their licenses. Never look in the file pane's
/// current directory or search the user's PATH for a replacement executable.
#[derive(Clone)]
pub struct Tools(pub PathBuf);
impl Tools {
    pub fn new(resources: PathBuf) -> Self {
        if cfg!(debug_assertions) {
            Self(Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries"))
        } else {
            Self(resources.join("tools"))
        }
    }

    pub fn command(&self, name: &str) -> ResultOf<Command> {
        if !matches!(name, "7zz" | "rclone" | "ffmpeg" | "ffprobe") {
            return Err(AppError::Unsupported("Unknown helper.".into()));
        }
        let folder = self.0.join(if name == "ffprobe" { "ffmpeg" } else { name });
        let exe = folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        if !exe.is_file() {
            return Err(AppError::NotFound(format!(
                "{name} is missing. Run npm run prepare:tools and rebuild."
            )));
        }
        let mut cmd = Command::new(exe);
        cmd.current_dir(folder);
        crate::platform::locations::hidden(&mut cmd);
        Ok(cmd)
    }

    #[cfg(test)]
    pub fn fixtures() -> Self {
        Self(Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries"))
    }
}

/// Drain both pipes concurrently, keep diagnostic output bounded and reap a
/// cancelled child before returning control to the file operation.
pub fn stream(
    mut cmd: Command,
    secret: Option<&str>,
    cancel: &tokio_util::sync::CancellationToken,
    mut output: impl FnMut(&[u8]) -> ResultOf<()>,
) -> ResultOf<()> {
    use std::{
        io::{Read, Write},
        process::Stdio,
        sync::mpsc,
        thread,
        time::Duration,
    };
    if secret.is_some_and(|s| s.len() > 1024 || s.contains(['\n', '\r', '\0'])) {
        return Err(AppError::InvalidLocation(
            "Use a single-line password.".into(),
        ));
    }
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .spawn()?;
    let mut out = child.stdout.take().expect("piped stdout");
    let mut err = child.stderr.take().expect("piped stderr");
    if let Some(mut input) = child.stdin.take() {
        if let Some(password) = secret {
            let _ = writeln!(input, "{password}\n{password}");
        }
    }
    thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel(4);
        scope.spawn(move || loop {
            let mut buf = vec![0u8; 128 * 1024];
            match out.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    buf.truncate(n);
                    if tx.send(Ok(buf)).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                    break;
                }
            }
        });
        let log = scope.spawn(move || {
            let mut notes = vec![];
            let _ = err.by_ref().take(8192).read_to_end(&mut notes);
            let _ = std::io::copy(&mut err, &mut std::io::sink());
            String::from_utf8_lossy(&notes).to_lowercase()
        });
        let result = (|| {
            loop {
                if cancel.is_cancelled() {
                    return Err(AppError::Cancelled("Cancelled.".into()));
                }
                match rx.recv_timeout(Duration::from_millis(70)) {
                    Ok(bytes) => output(&bytes?)?,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
            while child.try_wait()?.is_none() {
                if cancel.is_cancelled() {
                    return Err(AppError::Cancelled("Cancelled.".into()));
                }
                thread::sleep(Duration::from_millis(40));
            }
            Ok(())
        })();
        drop(rx);
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait()?;
        let notes = log.join().unwrap_or_default();
        result?;
        if !status.success() {
            if notes.contains("password")
                || notes.contains("encrypted")
                || notes.contains("break signaled")
            {
                return Err(AppError::PasswordRequired(
                    "Enter the correct archive password.".into(),
                ));
            }
            return Err(AppError::Io("The helper couldn’t process the file. Check the format, available space and any required volumes.".into()));
        }
        Ok(())
    })
}
