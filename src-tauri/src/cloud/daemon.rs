//! One private, lazy rclone daemon per app. All calls run on blocking workers.
//! No arbitrary RC methods or provider options cross the WebView boundary.
use crate::{
    error::{AppError, ResultOf},
    tools::Tools,
};
use parking_lot::Mutex;
use reqwest::{blocking::Client, redirect::Policy};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::Zeroizing;

const MAX_RESPONSE: u64 = 128 * 1024 * 1024;
fn random() -> Zeroizing<String> {
    Zeroizing::new(format!(
        "{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    ))
}

fn locked() -> AppError {
    AppError::PermissionDenied("Couldn’t unlock cloud accounts. Check this computer’s credential store and reopen TruongFiles.".into())
}
fn offline() -> AppError {
    AppError::Io("The cloud service didn’t respond. Retry the connection.".into())
}

fn command(tools: &Tools, config: &Path) -> ResultOf<Command> {
    let mut cmd = tools.command("rclone")?;
    // In particular, never pick up RCLONE_CONFIG_*, RC flags, ambient
    // cloud credentials or a user-provided password-command.
    cmd.env_clear();
    for key in [
        "SystemRoot",
        "WINDIR",
        "PATH",
        "COMSPEC",
        "TMPDIR",
        "TMP",
        "TEMP",
        "USERPROFILE",
        "HOME",
        "LOCALAPPDATA",
        "APPDATA",
        "LANG",
        "LC_ALL",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd.arg("--config")
        .arg(config)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(cmd)
}

fn encrypted(path: &Path) -> ResultOf<()> {
    let mut header = String::new();
    std::fs::File::open(path)?
        .take(256)
        .read_to_string(&mut header)?;
    if !header
        .lines()
        .any(|line| line.trim() == "RCLONE_ENCRYPT_V0:")
    {
        return Err(locked());
    }
    Ok(())
}

const START_LIMIT: Duration = Duration::from_secs(45);
fn startup_check(stopped: &AtomicBool, start: Instant) -> ResultOf<()> {
    if stopped.load(Ordering::Acquire) {
        return Err(AppError::Cancelled("Cloud startup stopped.".into()));
    }
    if start.elapsed() >= START_LIMIT {
        return Err(AppError::Io(
            "Cloud startup timed out. Retry when the computer is less busy.".into(),
        ));
    }
    Ok(())
}
fn create_config(tools: &Tools, path: &Path, password: &str, stopped: &AtomicBool) -> ResultOf<()> {
    if path.try_exists()? {
        return encrypted(path);
    }
    let parent = path.parent().ok_or_else(locked)?;
    std::fs::create_dir_all(parent)?;
    let scratch = tempfile::tempdir_in(parent)?;
    let staged = scratch.path().join("rclone.conf");
    let mut child = Managed::new(
        command(tools, &staged)?
            .args(["config", "encryption", "set"])
            .stdin(Stdio::piped())
            .spawn()?,
    )?;
    {
        let mut input = child.process.stdin.take().ok_or_else(locked)?;
        writeln!(input, "{password}\n{password}")?;
    }
    let start = Instant::now();
    loop {
        if let Some(status) = child.process.try_wait()? {
            if !status.success() {
                return Err(AppError::Io(
                    "Couldn’t initialize the encrypted cloud configuration. Retry the connection."
                        .into(),
                ));
            }
            break;
        }
        startup_check(stopped, start)?;
        thread::sleep(Duration::from_millis(25));
    }
    encrypted(&staged)?;
    // Publish only verified ciphertext. Do not replace an existing config.
    let mut stage = tempfile::NamedTempFile::new_in(parent)?;
    std::io::copy(&mut std::fs::File::open(staged)?, stage.as_file_mut())?;
    stage.as_file().sync_all()?;
    stage
        .persist_noclobber(path)
        .map_err(|e| AppError::from(e.error))?;
    Ok(())
}

#[cfg(not(test))]
fn credential(config: &Path) -> ResultOf<Zeroizing<String>> {
    let entry = keyring::Entry::new("TruongFiles", "cloud-config-v1").map_err(|_| locked())?;
    match entry.get_password() {
        Ok(value) if !value.is_empty() => Ok(Zeroizing::new(value)),
        Err(keyring::Error::NoEntry) if !config.try_exists()? => {
            let value = random();
            entry.set_password(&value).map_err(|_| locked())?;
            Ok(value)
        }
        _ => Err(locked()),
    }
}

struct Managed {
    process: Child,
    #[cfg(windows)]
    _guard: crate::platform::process::Guard,
}
impl Managed {
    fn new(process: Child) -> ResultOf<Self> {
        #[cfg(windows)]
        let _guard = {
            use std::os::windows::io::AsRawHandle;
            match crate::platform::process::attach(process.as_raw_handle()) {
                Ok(guard) => guard,
                Err(e) => {
                    let mut process = process;
                    let _ = process.kill();
                    let _ = process.wait();
                    return Err(e);
                }
            }
        };
        Ok(Self {
            process,
            #[cfg(windows)]
            _guard,
        })
    }
}
impl Drop for Managed {
    fn drop(&mut self) {
        if self.process.try_wait().ok().flatten().is_none() {
            let _ = self.process.kill();
        }
        let _ = self.process.wait();
    }
}

#[derive(Clone)]
pub(crate) struct Cloud(Arc<Inner>);
struct Inner {
    tools: Tools,
    config: PathBuf,
    stopped: AtomicBool,
    session: Mutex<Option<Arc<RcClient>>>,
    #[cfg(test)]
    test_key: Option<Zeroizing<String>>,
}
impl Cloud {
    pub(crate) fn new(tools: Tools, dir: &Path) -> Self {
        Self(Arc::new(Inner {
            tools,
            config: dir.join("rclone.conf"),
            session: Mutex::default(),
            stopped: AtomicBool::new(false),
            #[cfg(test)]
            test_key: None,
        }))
    }
    #[cfg(test)]
    pub(crate) fn fixture(dir: &Path) -> Self {
        let mut cloud = Self::new(Tools::fixtures(), dir);
        Arc::get_mut(&mut cloud.0).unwrap().test_key = Some(random());
        cloud
    }
    pub(crate) fn configured(&self) -> ResultOf<bool> {
        Ok(self.0.config.try_exists()?)
    }
    pub(crate) fn client(&self) -> ResultOf<Arc<RcClient>> {
        self.connect(false)
    }
    pub(crate) fn connect(&self, create: bool) -> ResultOf<Arc<RcClient>> {
        let mut session = self.0.session.lock();
        if self.0.stopped.load(Ordering::Acquire) {
            return Err(offline());
        }
        if let Some(current) = session.as_ref().filter(|s| s.running()) {
            return Ok(Arc::clone(current));
        }
        *session = None;
        let cfg = &self.0.config;
        if !create && !cfg.try_exists()? {
            return Err(AppError::NotFound(
                "Connect this cloud account first.".into(),
            ));
        }
        #[cfg(test)]
        let password = match &self.0.test_key {
            Some(test) => test.clone(),
            None => return Err(locked()), // tests must never access the user's keychain
        };
        #[cfg(not(test))]
        let password = credential(cfg)?;
        create_config(&self.0.tools, cfg, &password, &self.0.stopped)?;
        let client = Arc::new(RcClient::start(
            &self.0.tools,
            cfg,
            &password,
            &self.0.stopped,
        )?);
        *session = Some(Arc::clone(&client));
        Ok(client)
    }
    pub(crate) fn shutdown(&self) {
        self.0.stopped.store(true, Ordering::Release);
        if let Some(session) = self.0.session.lock().take() {
            session.stop();
        }
    }
}

pub(crate) struct RcClient {
    process: Mutex<Option<Managed>>,
    http: Client,
    base: String,
    user: Zeroizing<String>,
    pass: Zeroizing<String>,
}
fn startup_port(line: &str) -> Option<u16> {
    let (_, address) = line.split_once("Serving remote control on http://127.0.0.1:")?;
    address
        .trim()
        .strip_suffix('/')?
        .parse::<u16>()
        .ok()
        .filter(|p| *p != 0)
}
impl RcClient {
    fn start(tools: &Tools, config: &Path, password: &str, stopped: &AtomicBool) -> ResultOf<Self> {
        let start = Instant::now();
        startup_check(stopped, start)?;
        let user = random();
        let pass = random();
        let mut process = Managed::new(
            command(tools, config)?
                .args([
                    "rcd",
                    "--rc-addr",
                    "127.0.0.1:0",
                    "--ask-password=false",
                    "--log-level",
                    "NOTICE",
                    "--rc-job-expire-duration",
                    "5m",
                    "--retries",
                    "3",
                    "--low-level-retries",
                    "5",
                ])
                .env("RCLONE_CONFIG_PASS", password)
                .env("RCLONE_RC_USER", user.as_str())
                .env("RCLONE_RC_PASS", pass.as_str())
                .stderr(Stdio::piped())
                .spawn()?,
        )?;
        let pipe = process.process.stderr.take().ok_or_else(offline)?;
        let (tx, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let mut log = BufReader::new(pipe);
            // Never copy stderr to app logs. Provider diagnostics can contain secrets.
            for line in log.by_ref().take(32768).lines().map_while(Result::ok) {
                if let Some(port) = startup_port(&line) {
                    let _ = tx.send(port);
                    break;
                }
            }
            drop(tx);
            let _ = std::io::copy(&mut log, &mut std::io::sink());
        });
        let port = loop {
            startup_check(stopped, start)?;
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(port) => break port,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(offline()),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        };
        // The updater enables reqwest's rustls-no-provider feature for the
        // workspace. Ensure the same provider is available to standalone tasks.
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            // Mirrors tauri-plugin-updater 2.14. This client accepts only
            // literal loopback HTTP and does not negotiate TLS itself.
            #[allow(deprecated)]
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        let http = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(90))
            .build()
            .map_err(|_| offline())?;
        let client = Self {
            process: Mutex::new(Some(process)),
            http,
            base: format!("http://127.0.0.1:{port}/"),
            user,
            pass,
        };
        client.request("core/version", json!({}), Duration::from_secs(5))?;
        startup_check(stopped, start)?;
        Ok(client)
    }
    fn running(&self) -> bool {
        self.process
            .lock()
            .as_mut()
            .is_some_and(|p| matches!(p.process.try_wait(), Ok(None)))
    }
    fn stop(&self) {
        let Some(mut process) = self.process.lock().take() else {
            return;
        };
        if let Ok(None) = process.process.try_wait() {
            let _ = self.request("core/quit", json!({}), Duration::from_millis(300));
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(650)
                && matches!(process.process.try_wait(), Ok(None))
            {
                thread::sleep(Duration::from_millis(20));
            }
        }
        // Managed::drop also covers an unresponsive daemon or a failed startup.
    }
    pub(crate) fn call(&self, method: &'static str, args: Value) -> ResultOf<Value> {
        self.request(method, args, Duration::from_secs(90))
    }
    pub(crate) fn request(
        &self,
        method: &'static str,
        args: Value,
        timeout: Duration,
    ) -> ResultOf<Value> {
        let response = self
            .http
            .post(format!("{}{method}", self.base))
            .basic_auth(self.user.as_str(), Some(self.pass.as_str()))
            .json(&args)
            .timeout(timeout)
            .send()
            .map_err(|_| offline())?;
        let status = response.status().as_u16();
        let mut bytes = Vec::new();
        response
            .take(MAX_RESPONSE + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| offline())?;
        if bytes.len() as u64 > MAX_RESPONSE {
            return Err(AppError::Unsupported(
                "This listing is too large. Choose a smaller folder.".into(),
            ));
        }
        let reply: Value = serde_json::from_slice(&bytes).map_err(|_| offline())?;
        if status == 404 {
            return Err(AppError::NotFound(
                "The remote file or folder wasn’t found.".into(),
            ));
        }
        if !(200..300).contains(&status)
            || reply
                .get("error")
                .and_then(Value::as_str)
                .is_some_and(|e| !e.is_empty())
        {
            return Err(provider_error(reply["error"].as_str().unwrap_or_default()));
        }
        Ok(reply)
    }
}
pub(crate) fn provider_error(reason: &str) -> AppError {
    let s = reason.to_lowercase();
    if s.contains("not found") || s.contains("doesn't exist") {
        AppError::NotFound("The cloud item wasn’t found. Refresh the folder and retry.".into())
    } else if s.contains("permission")
        || s.contains("unauthorized")
        || s.contains("authentication")
        || s.contains("token")
    {
        AppError::PermissionDenied(
            "This service denied access. Check the account’s permissions or reconnect it.".into(),
        )
    } else if s.contains("quota") || s.contains("no space") {
        AppError::Io("Storage is full or the service’s quota was reached.".into())
    } else if s.contains("immutable") || s.contains("already exists") {
        AppError::Conflict("A file already exists at the destination.".into())
    } else if s.contains("support") || s.contains("not implemented") {
        AppError::Unsupported("The provider doesn’t support this operation.".into())
    } else if s.contains("knownhosts") || s.contains("host key") {
        AppError::PermissionDenied("The SFTP server key did not match your known hosts. Verify the server before connecting.".into())
    } else {
        AppError::Io(
            "The cloud operation failed. Check your connection and account settings.".into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_is_interruptible_and_distinguishes_timeouts_from_locked_credentials() {
        let stopped = AtomicBool::new(false);
        assert!(startup_check(&stopped, Instant::now()).is_ok());
        assert!(matches!(
            startup_check(&stopped, Instant::now() - START_LIMIT),
            Err(AppError::Io(_))
        ));
        stopped.store(true, Ordering::Release);
        assert!(matches!(
            startup_check(&stopped, Instant::now()),
            Err(AppError::Cancelled(_))
        ));
    }
    #[test]
    fn restricts_listener_and_keeps_service_errors_private() {
        assert_eq!(
            startup_port("NOTICE: Serving remote control on http://127.0.0.1:1234/"),
            Some(1234)
        );
        for input in [
            "0.0.0.0:1/",
            "localhost:234/",
            "127.0.0.1:0/",
            "127.0.0.1:35@evil/",
            "127.0.0.1:90000/",
        ] {
            assert_eq!(
                startup_port(&format!("Serving remote control on http://{input}")),
                None
            );
        }
        assert!(!provider_error("Token invalid for private-file")
            .to_string()
            .contains("private-file"));
    }
    #[test]
    fn never_replaces_a_plaintext_or_unknown_config() {
        let dir = tempfile::tempdir().unwrap();
        let store = Cloud::fixture(dir.path());
        assert!(!store.configured().unwrap());
        assert!(store.client().is_err());
        std::fs::write(&store.0.config, b"fixture").unwrap();
        assert!(matches!(
            store.connect(true),
            Err(AppError::PermissionDenied(_))
        ));
        assert_eq!(std::fs::read(&store.0.config).unwrap(), b"fixture");
    }
    #[test]
    #[ignore = "requires staged rclone"]
    fn encrypted_private_daemon_restarts_and_reaps_on_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let store = Cloud::fixture(dir.path());
        let rc = store.connect(true).unwrap();
        assert!(store.configured().unwrap());
        let unauth = rc
            .http
            .post(format!("{}core/version", rc.base))
            .json(&json!({}))
            .send()
            .unwrap();
        assert_eq!(unauth.status().as_u16(), 401);
        rc.call("config/create",json!({"name":"Private_Test","type":"memory","parameters":{},"opt":{"nonInteractive":true}})).unwrap();
        let raw = std::fs::read_to_string(&store.0.config).unwrap();
        assert!(raw.contains("RCLONE_ENCRYPT_V0:"));
        assert!(!raw.contains("Private_Test"));
        let old = rc.base.clone();
        rc.stop();
        let next = store.client().unwrap();
        assert!(rc.pass != next.pass && rc.user != next.user);
        assert_eq!(
            next.call("config/listremotes", json!({})).unwrap()["remotes"],
            json!(["Private_Test"])
        );
        store.shutdown();
        assert!(!next.running());
        assert!(store.client().is_err());
        for address in [old, next.base.clone()] {
            let endpoint = url::Url::parse(&address).unwrap();
            let peer = std::net::SocketAddr::from(([127, 0, 0, 1], endpoint.port().unwrap()));
            assert!(
                std::net::TcpStream::connect_timeout(&peer, Duration::from_millis(200)).is_err()
            );
        }
    }
}
