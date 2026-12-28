//! Only explicitly selected system shells can be spawned here. No command line
//! is interpreted to select a program or establish a starting directory.
use crate::{
    error::{AppError, ResultOf},
    vfs::VfsUri,
};
use portable_pty::CommandBuilder;
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Deserialize, Default, Copy, Clone)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    #[default]
    Default,
    Powershell,
    Cmd,
    Zsh,
}
#[derive(Debug)]
pub enum Shell {
    #[cfg(any(windows, test))]
    Powershell,
    #[cfg(any(windows, test))]
    Cmd,
    #[cfg(any(windows, test))]
    Wsl(String),
    #[cfg(any(unix, test))]
    Posix,
}

fn cannot_sync() -> AppError {
    AppError::Unsupported(
        "This path cannot be synced safely. Start a terminal in that folder instead.".into(),
    )
}
impl Shell {
    pub fn label(&self) -> &str {
        match self {
            #[cfg(any(windows, test))]
            Self::Powershell => "PowerShell",
            #[cfg(any(windows, test))]
            Self::Cmd => "Command Prompt",
            #[cfg(any(windows, test))]
            Self::Wsl(distro) => distro,
            #[cfg(any(unix, test))]
            Self::Posix => "Shell",
        }
    }

    pub fn change_directory(&self, uri: &VfsUri) -> ResultOf<String> {
        uri.validate()?;
        let path = match (self, uri) {
            #[cfg(any(windows, test))]
            (Self::Wsl(expected), VfsUri::Wsl { distro, linux_path }) if expected == distro => {
                linux_path
            }
            #[cfg(any(windows, test))]
            (Self::Wsl(_), _) => return Err(cannot_sync()),
            (_, VfsUri::Local { path }) => path,
            _ => return Err(cannot_sync()),
        };
        if path.chars().any(char::is_control) {
            return Err(cannot_sync());
        }
        match self {
            #[cfg(any(windows, test))]
            Self::Powershell => {
                if path.contains(['‘', '’', '‚', '‛']) {
                    return Err(cannot_sync());
                }
                Ok(format!(
                    "Set-Location -LiteralPath '{}'\r",
                    path.replace('\'', "''")
                ))
            }
            #[cfg(any(windows, test))]
            Self::Cmd => {
                if path.contains(['"', '%', '!', '^', '&', '|', '<', '>'])
                    || path.starts_with(r"\\")
                {
                    return Err(cannot_sync());
                }
                Ok(format!("cd /d \"{path}\"\r"))
            }
            #[cfg(any(windows, test))]
            Self::Wsl(_) => posix_cd(path),
            #[cfg(any(unix, test))]
            Self::Posix => posix_cd(path),
        }
    }
}
fn posix_cd(path: &str) -> ResultOf<String> {
    if !path.starts_with('/') {
        return Err(cannot_sync());
    }
    Ok(format!("cd -- '{}'\r", path.replace('\'', "'\\''")))
}

pub fn prepare(
    cwd: Option<&VfsUri>,
    choice: Choice,
    home: PathBuf,
) -> ResultOf<(Shell, CommandBuilder)> {
    if let Some(uri) = cwd {
        uri.validate()?;
    }
    #[cfg(windows)]
    let (shell, mut command) = {
        let system = system_dir();
        if let Some(VfsUri::Wsl { distro, linux_path }) = cwd {
            if distro.starts_with('-') || distro.chars().any(char::is_control) {
                return Err(cannot_sync());
            }
            let mut command = CommandBuilder::new(system.join("wsl.exe"));
            command.args(["-d", distro, "--cd", linux_path]);
            return Ok((Shell::Wsl(distro.clone()), command));
        }
        let pwsh = std::env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
            .join(r"PowerShell\7\pwsh.exe");
        let legacy = system.join(r"WindowsPowerShell\v1.0\powershell.exe");
        if !matches!(choice, Choice::Cmd) && (pwsh.is_file() || legacy.is_file()) {
            let mut command = CommandBuilder::new(if pwsh.is_file() { pwsh } else { legacy });
            command.arg("-NoLogo");
            (Shell::Powershell, command)
        } else {
            let mut command = CommandBuilder::new(system.join("cmd.exe"));
            command.arg("/d");
            (Shell::Cmd, command)
        }
    };
    #[cfg(unix)]
    let (shell, mut command) = {
        let login = std::env::var_os("SHELL")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute() && path.is_file());
        let exe = if matches!(choice, Choice::Zsh) {
            None
        } else {
            login
        }
        .unwrap_or_else(|| PathBuf::from("/bin/zsh"));
        (Shell::Posix, CommandBuilder::new(exe))
    };
    let directory = match cwd {
        Some(uri @ VfsUri::Local { .. }) => crate::vfs::local::native(uri)?,
        None => home,
        _ => {
            return Err(AppError::Unsupported(
                "Start a terminal in a local or WSL folder.".into(),
            ))
        }
    };
    if !directory.is_dir() {
        return Err(AppError::NotFound(
            "The shell’s starting folder is unavailable.".into(),
        ));
    }
    command.cwd(directory);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    Ok((shell, command))
}
#[cfg(windows)]
pub fn system_dir() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn local(path: &str) -> VfsUri {
        VfsUri::Local { path: path.into() }
    }
    #[cfg(windows)]
    #[test]
    fn wsl_uses_argument_boundaries_and_local_shell_receives_real_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = VfsUri::Wsl {
            distro: "Test distro".into(),
            linux_path: "/tmp/quotes ' and $sign".into(),
        };
        let (shell, command) = prepare(Some(&cwd), Choice::Default, dir.path().into()).unwrap();
        assert_eq!(shell.label(), "Test distro");
        let args = command.get_argv();
        assert!(args[0].to_string_lossy().ends_with("wsl.exe"));
        assert_eq!(
            &args[1..],
            ["-d", "Test distro", "--cd", "/tmp/quotes ' and $sign"]
        );
        let local = crate::vfs::local::uri(dir.path()).unwrap();
        let (shell, command) = prepare(Some(&local), Choice::Cmd, dir.path().into()).unwrap();
        assert!(matches!(shell, Shell::Cmd));
        assert_eq!(command.get_cwd().unwrap(), dir.path().as_os_str());
        let remote = VfsUri::Cloud {
            remote: "My Drive".into(),
            path: "".into(),
        };
        assert!(prepare(Some(&remote), Choice::Default, dir.path().into()).is_err());
    }
    #[test]
    fn directory_sync_quotes_literals_and_rejects_extra_commands() {
        let path = local(r"C:\O'Brien\$(example)");
        assert_eq!(
            Shell::Powershell.change_directory(&path).unwrap(),
            "Set-Location -LiteralPath 'C:\\O''Brien\\$(example)'\r"
        );
        assert_eq!(
            Shell::Posix
                .change_directory(&local("/folder's/$code"))
                .unwrap(),
            "cd -- '/folder'\\''s/$code'\r"
        );
        for dir in ["/one\rtwo", "/with\nline", "/e\u{1b}nd"] {
            assert!(Shell::Posix.change_directory(&local(dir)).is_err());
        }
        assert!(Shell::Powershell
            .change_directory(&local(r"C:\here’s"))
            .is_err());
        assert!(Shell::Cmd.change_directory(&local(r"C:\%tmp%")).is_err());
        let wsl = Shell::Wsl("Debian".into());
        assert!(wsl.change_directory(&path).is_err());
        assert!(wsl
            .change_directory(&VfsUri::Wsl {
                distro: "Other".into(),
                linux_path: "/tmp".into()
            })
            .is_err());
    }
}
