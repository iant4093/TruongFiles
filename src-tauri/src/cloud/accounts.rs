//! The service only accepts a small set of per-backend configuration fields.
//! OAuth state and secrets never go into workspace preferences or error strings.
use super::daemon::{Cloud, RcClient};
use crate::error::{blocking, AppError, ResultOf};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tokio_util::sync::CancellationToken;

pub(crate) fn validate_name(name: &str) -> ResultOf<()> {
    if !(2..=64).contains(&name.len())
        || !name.as_bytes()[0].is_ascii_alphabetic()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " _-".contains(c))
        || name.trim() != name
    {
        return Err(AppError::InvalidLocation("Start the account name with a letter. Use 2–64 letters, numbers, spaces, dashes or underscores.".into()));
    }
    Ok(())
}

#[derive(Serialize, Clone)]
pub struct Account {
    pub name: String,
    pub kind: String,
}
impl RcClient {
    fn names(&self) -> ResultOf<Vec<String>> {
        serde_json::from_value(self.call("config/listremotes", json!({}))?["remotes"].take())
            .map_err(|_| invalid())
    }
    fn account(&self, name: &str) -> ResultOf<Option<Account>> {
        validate_name(name)?;
        let info = self.call("config/get", json!({"name":name}))?;
        if info.get("truongfiles_pending").is_some() {
            return Ok(None);
        }
        let Some(kind) = info["type"].as_str() else {
            return Ok(None);
        };
        if !supported(kind) {
            return Err(invalid());
        }
        Ok(Some(Account {
            name: name.to_owned(),
            kind: kind.into(),
        }))
    }
    pub(crate) fn require_account(&self, name: &str) -> ResultOf<Account> {
        self.account(name)?
            .ok_or_else(|| AppError::NotFound("Connect this cloud account first.".into()))
    }
    fn forget(&self, name: &str) -> ResultOf<()> {
        self.call("config/delete", json!({"name":name}))?;
        self.call("fscache/clear", json!({}))?;
        Ok(())
    }
    fn rollback(&self, name: &str) {
        if let Ok(config) = self.call("config/get", json!({"name":name})) {
            if config.get("truongfiles_pending").is_some() {
                let _ = self.forget(name);
            }
        }
    }
}

fn invalid() -> AppError {
    AppError::InvalidLocation("Check the account type and connection details.".into())
}
fn supported(kind: &str) -> bool {
    matches!(
        kind,
        "drive" | "dropbox" | "onedrive" | "s3" | "sftp" | "webdav" | "smb" | "ftp"
    ) || cfg!(test) && kind == "memory"
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Setup {
    Start {
        name: String,
        provider: String,
        fields: BTreeMap<String, String>,
    },
    Answer {
        answer: String,
    },
}

fn parameters(provider: &str, fields: BTreeMap<String, String>) -> ResultOf<Value> {
    let (allowed, required): (&[&str], &[&str]) = match provider {
        "drive" | "dropbox" | "onedrive" => (&["client_id", "client_secret"], &[]),
        "s3" => (
            &[
                "access_key_id",
                "secret_access_key",
                "region",
                "endpoint",
                "provider",
            ],
            &["access_key_id", "secret_access_key"],
        ),
        "webdav" => (&["url", "user", "pass", "vendor"], &["url", "user", "pass"]),
        "sftp" => (
            &["host", "user", "port", "pass", "known_hosts_file"],
            &["host", "user", "pass"],
        ),
        "smb" => (
            &["host", "user", "port", "pass", "domain"],
            &["host", "user", "pass"],
        ),
        "ftp" => (&["host", "user", "port", "pass"], &["host", "user", "pass"]),
        #[cfg(test)]
        "memory" => (&[], &[]),
        _ => return Err(invalid()),
    };
    let mut params = json!({"truongfiles_pending":"true"});
    for (k, v) in fields {
        if v.is_empty() {
            continue;
        }
        if !allowed.contains(&k.as_str()) || v.len() > 8192 || v.chars().any(char::is_control) {
            return Err(invalid());
        }
        match k.as_str() {
            "host" if v.starts_with('-') || v.contains(['/', '\\', '@', ' ', '?', '#', ',']) => {
                return Err(invalid())
            }
            "port" if !v.parse::<u16>().is_ok_and(|p| p > 0) => return Err(invalid()),
            "endpoint" | "url" => {
                let url = url::Url::parse(&v).map_err(|_| invalid())?;
                if url.scheme() != "https"
                    || url.host_str().is_none()
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || url.query().is_some()
                    || url.fragment().is_some()
                {
                    return Err(AppError::InvalidLocation(
                        "Enter an HTTPS address without embedded credentials.".into(),
                    ));
                }
            }
            "known_hosts_file" => {
                let file = std::path::Path::new(&v);
                if !file.is_absolute() || !file.is_file() {
                    return Err(AppError::InvalidLocation(
                        "Choose a valid SSH known_hosts file.".into(),
                    ));
                }
            }
            "vendor"
                if !matches!(
                    v.as_str(),
                    "nextcloud" | "owncloud" | "other" | "sharepoint"
                ) =>
            {
                return Err(invalid())
            }
            "provider"
                if !matches!(
                    v.as_str(),
                    "AWS" | "Cloudflare" | "Minio" | "Wasabi" | "Other"
                ) =>
            {
                return Err(invalid())
            }
            _ => {}
        }
        params[k] = Value::String(v);
    }
    if required.iter().any(|k| params[*k].is_null()) {
        return Err(invalid());
    }
    match provider {
        "drive" | "dropbox" | "onedrive" => {
            params["config_auth_no_browser"] = json!("true");
            if params["client_id"].is_null() != params["client_secret"].is_null() {
                return Err(AppError::InvalidLocation(
                    "Enter both the client ID and client secret.".into(),
                ));
            }
            if provider == "drive" {
                params["scope"] = json!("drive");
                params["use_trash"] = json!("true");
            }
        }
        "ftp" => params["explicit_tls"] = json!("true"),
        "sftp" => {
            if params["known_hosts_file"].is_null() {
                params["known_hosts_file"] = json!("~/.ssh/known_hosts");
            }
            params["disable_hashcheck"] = json!("true");
            params["shell_type"] = json!("none");
        }
        "s3" => {
            params["env_auth"] = json!("false");
            if params["provider"].is_null() {
                params["provider"] = json!("AWS")
            }
        }
        _ => {}
    }
    Ok(params)
}

#[derive(Clone, Serialize)]
pub struct Choice {
    value: String,
    label: String,
}
#[derive(Serialize)]
pub struct Question {
    key: String,
    help: String,
    choices: Vec<Choice>,
    default: String,
    password: bool,
    exclusive: bool,
}
#[derive(Serialize)]
pub struct SetupResult {
    name: String,
    question: Option<Question>,
}
fn question(value: &Value) -> ResultOf<Option<Question>> {
    let option = &value["Option"];
    if option.is_null()
        && value["State"].as_str() == Some("")
        && value["Error"].as_str().unwrap_or_default().is_empty()
    {
        return Ok(None);
    }
    let key = option["Name"].as_str().ok_or_else(invalid)?;
    let kind = key.to_ascii_lowercase();
    let password = option["IsPassword"].as_bool().unwrap_or(false)
        || kind.contains("secret")
        || kind.contains("password")
        || kind.contains("passphrase")
        || kind == "pass"
        || kind.contains("token") && kind != "config_refresh_token";
    if password {
        // Service responses can include a previous value in defaults, help
        // or examples. Only send the prompt type back to the WebView.
        return Ok(Some(Question {
            key: key.to_owned(),
            help: if kind.contains("token") {
                "Enter the requested token."
            } else if kind.contains("secret") {
                "Enter the client secret."
            } else {
                "Enter the requested password."
            }
            .into(),
            choices: Vec::new(),
            default: String::new(),
            password: true,
            exclusive: false,
        }));
    }
    let mut choices: Vec<_> = option["Examples"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            Some(Choice {
                value: e["Value"].as_str()?.into(),
                label: e["Help"].as_str().unwrap_or_default().into(),
            })
        })
        .collect();
    if option["Type"] == "bool" && choices.is_empty() {
        choices = vec![
            Choice {
                value: "true".into(),
                label: "Yes".into(),
            },
            Choice {
                value: "false".into(),
                label: "No".into(),
            },
        ];
    }
    Ok(Some(Question {
        key: key.to_string(),
        help: option["Help"]
            .as_str()
            .unwrap_or("Continue account setup")
            .to_string(),
        default: option["DefaultStr"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| option["Default"].as_bool().map(|b| b.to_string()))
            .unwrap_or_default(),
        exclusive: option["Exclusive"].as_bool().unwrap_or(false) || option["Type"] == "bool",
        password,
        choices,
    }))
}

#[derive(Clone)]
struct Flow {
    owner: String,
    session: u64,
    name: String,
    state: zeroize::Zeroizing<String>,
    busy: bool,
    stopping: bool,
    cancel: CancellationToken,
}
#[derive(Default)]
struct Attempts {
    current: Option<Flow>,
    // A later Cancel can reach a worker before its Start.
    cancelled: BTreeMap<String, u64>,
}
#[derive(Clone, Default)]
pub(crate) struct Connections(Arc<Mutex<Attempts>>);
fn cancelled() -> AppError {
    AppError::Cancelled("Account setup cancelled.".into())
}
fn occupied() -> AppError {
    AppError::Busy("Finish the open account setup before starting another.".into())
}
impl Connections {
    pub(crate) fn active(&self, owner: Option<&str>) -> bool {
        self.0
            .lock()
            .current
            .as_ref()
            .is_some_and(|flow| owner.is_none_or(|label| label == flow.owner))
    }
    fn begin(&self, owner: &str, session: u64, step: &Setup) -> ResultOf<Flow> {
        let mut state = self.0.lock();
        if state
            .cancelled
            .get(owner)
            .is_some_and(|last| session <= *last)
        {
            return Err(cancelled());
        }
        let slot = &mut state.current;
        match step {
            Setup::Start { name, .. } => {
                validate_name(name)?;
                if slot.is_some() {
                    return Err(occupied());
                }
                let flow = Flow {
                    owner: owner.into(),
                    session,
                    name: name.clone(),
                    state: Default::default(),
                    busy: true,
                    stopping: false,
                    cancel: CancellationToken::new(),
                };
                *slot = Some(flow.clone());
                Ok(flow)
            }
            Setup::Answer { .. } => {
                let flow = slot
                    .as_mut()
                    .filter(|f| {
                        f.owner == owner
                            && f.session == session
                            && !f.busy
                            && !f.cancel.is_cancelled()
                    })
                    .ok_or_else(occupied)?;
                flow.busy = true;
                Ok(flow.clone())
            }
        }
    }
    fn setup(
        &self,
        cloud: &Cloud,
        owner: &str,
        session: u64,
        step: Setup,
    ) -> ResultOf<SetupResult> {
        let mut flow = self.begin(owner, session, &step)?;
        let mut staged = None;
        let result = (|| {
            let rc = cloud.connect(true)?;
            if flow.cancel.is_cancelled() {
                return Err(cancelled());
            }
            let mut reply = match step {
                Setup::Start {
                    provider, fields, ..
                } => {
                    let params = parameters(&provider, fields)?;
                    if let Some(found) = rc
                        .names()?
                        .into_iter()
                        .find(|n| n.eq_ignore_ascii_case(&flow.name))
                    {
                        if rc.account(&found)?.is_some() {
                            return Err(AppError::Conflict(
                                "An account already uses this name.".into(),
                            ));
                        }
                        rc.rollback(&found);
                    }
                    if flow.cancel.is_cancelled() {
                        return Err(cancelled());
                    }
                    staged = Some(Arc::clone(&rc));
                    rc.call("config/create",json!({"name":flow.name,"type":provider,"parameters":params,"opt":{"obscure":true,"nonInteractive":true}}))?
                }
                Setup::Answer { answer } => {
                    staged = Some(Arc::clone(&rc));
                    if answer.len() > 16384 || answer.contains('\0') {
                        return Err(invalid());
                    }
                    rc.request("config/update",json!({"name":flow.name,"parameters":{},"opt":{"continue":true,"state":flow.state.as_str(),"result":answer,"nonInteractive":true}}),Duration::from_secs(300))?
                }
            };
            if flow.cancel.is_cancelled() {
                return Err(AppError::Cancelled("Account setup cancelled.".into()));
            }
            let question = question(&reply)?;
            if question.is_none() {
                // Validate before advertising this account in the sidebar.
                rc.call("operations/list",json!({"fs":format!("{}:",flow.name),"remote":"","opt":{"dirsOnly":true,"noModTime":true}}))?;
                if flow.cancel.is_cancelled() {
                    return Err(AppError::Cancelled("Account setup cancelled.".into()));
                }
                rc.call("config/unset",json!({"name":flow.name,"keys":["truongfiles_pending","config_auth_no_browser"]}))?;
            } else {
                flow.state = zeroize::Zeroizing::new(
                    reply["State"]
                        .take()
                        .as_str()
                        .ok_or_else(invalid)?
                        .to_owned(),
                );
                flow.busy = false;
            }
            Ok(SetupResult {
                name: flow.name.clone(),
                question,
            })
        })();
        self.complete(flow, result, staged)
    }
    fn complete(
        &self,
        flow: Flow,
        result: ResultOf<SetupResult>,
        staged: Option<Arc<RcClient>>,
    ) -> ResultOf<SetupResult> {
        let published = result.as_ref().is_ok_and(|reply| reply.question.is_none());
        let failure = {
            let mut state = self.0.lock();
            if flow.cancel.is_cancelled() {
                cancelled()
            } else {
                match result {
                    Ok(reply) => {
                        state.current = reply.question.is_some().then_some(flow);
                        return Ok(reply);
                    }
                    Err(error) => error,
                }
            }
        };
        // Keep the slot until both the worker and any concurrent OAuth stop
        // have finished. A late cleanup must never affect a newer sign-in.
        let mut cleanup = Ok(());
        if let Some(rc) = staged {
            if published {
                // Cancel arrived while rclone was clearing the pending marker.
                cleanup = rc.forget(&flow.name);
            } else {
                rc.rollback(&flow.name);
            }
        }
        let mut state = self.0.lock();
        if let Some(pending) = &mut state.current {
            pending.busy = false;
            if !pending.stopping {
                state.current = None;
            }
        }
        cleanup?;
        Err(failure)
    }

    fn request_stop(&self, owner: &str, session: Option<u64>) -> Option<Flow> {
        let mut state = self.0.lock();
        if let Some(id) = session {
            let last = state.cancelled.entry(owner.to_owned()).or_default();
            *last = (*last).max(id);
        } else {
            state.cancelled.remove(owner);
        }
        let flow = state.current.as_mut().filter(|f| {
            f.owner == owner && session.is_none_or(|id| f.session == id) && !f.cancel.is_cancelled()
        })?;
        flow.cancel.cancel();
        flow.stopping = true;
        Some(flow.clone())
    }

    fn stopped(&self) {
        let mut state = self.0.lock();
        if let Some(flow) = &mut state.current {
            flow.stopping = false;
            if !flow.busy {
                state.current = None;
            }
        }
    }

    pub(crate) fn close(&self, cloud: &Cloud, owner: &str, session: Option<u64>) {
        let Some(flow) = self.request_stop(owner, session) else {
            return;
        };
        if let Ok(rc) = cloud.client() {
            if flow.busy {
                let _ = rc.call("config/oauthstop", json!({}));
            } else {
                rc.rollback(&flow.name)
            }
        }
        self.stopped();
    }

    fn authorize(&self, cloud: &Cloud, owner: &str, session: u64) -> ResultOf<bool> {
        let active = || {
            self.0.lock().current.as_ref().is_some_and(|f| {
                f.owner == owner && f.session == session && f.busy && !f.cancel.is_cancelled()
            })
        };
        if !active() {
            return Ok(false);
        }
        let reply = cloud.client()?.call("config/oauthstatus", json!({}))?;
        if reply["status"] != "running" || !active() {
            return Ok(false);
        }
        let auth = reply["authUrl"].as_str().ok_or_else(invalid)?;
        if !local_auth(auth) {
            return Err(invalid());
        }
        open::that_detached(auth).map_err(AppError::from)?;
        Ok(true)
    }
}
fn local_auth(raw: &str) -> bool {
    url::Url::parse(raw).is_ok_and(|url| {
        url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port().is_some()
            && url.path() == "/auth"
            && url.username().is_empty()
            && url.password().is_none()
            && url
                .query_pairs()
                .any(|(k, v)| k == "state" && !v.is_empty())
    })
}

#[tauri::command]
pub async fn cloud_accounts(cloud: State<'_, Cloud>) -> ResultOf<Vec<Account>> {
    let cloud = cloud.inner().clone();
    blocking(move || {
        if !cloud.configured()? {
            return Ok(vec![]);
        }
        let rc = cloud.client()?;
        let mut accounts = Vec::new();
        for name in rc.names()? {
            if let Some(account) = rc.account(&name)? {
                accounts.push(account)
            }
        }
        accounts.sort_by_key(|account| account.name.to_lowercase());
        Ok(accounts)
    })
    .await
}
#[tauri::command]
pub async fn cloud_setup(
    window: WebviewWindow,
    session: u64,
    step: Setup,
) -> ResultOf<SetupResult> {
    let _activity = window.state::<crate::commands::AppState>().begin_action()?;
    let flow = window.state::<Connections>().inner().clone();
    let cloud = window.state::<Cloud>().inner().clone();
    let label = window.label().to_owned();
    let result = blocking(move || flow.setup(&cloud, &label, session, step)).await?;
    if result.question.is_none() {
        let _ = window.emit("cloud:changed", ());
    }
    Ok(result)
}
#[tauri::command]
pub async fn cloud_authorize(window: WebviewWindow, session: u64) -> ResultOf<bool> {
    blocking(move || {
        window
            .state::<Connections>()
            .authorize(&window.state::<Cloud>(), window.label(), session)
    })
    .await
}
#[tauri::command]
pub async fn cloud_cancel(window: WebviewWindow, session: u64) -> ResultOf<()> {
    blocking(move || {
        window.state::<Connections>().close(
            &window.state::<Cloud>(),
            window.label(),
            Some(session),
        );
        Ok(())
    })
    .await
}
#[tauri::command]
pub async fn cloud_disconnect(app: AppHandle, name: String) -> ResultOf<()> {
    let _activity = app.state::<crate::commands::AppState>().begin_action()?;
    let cloud = app.state::<Cloud>().inner().clone();
    let handle = app.clone();
    blocking(move || {
        let rc = cloud.client()?;
        rc.require_account(&name)?;
        handle
            .state::<crate::index::Index>()
            .disconnect(&handle, &name)?;
        rc.forget(&name)
    })
    .await?;
    let _ = app.emit("cloud:changed", ());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_belongs_to_one_attempt_and_both_cleanup_orders_release_the_slot() {
        let start = Setup::Start {
            name: "Sample".into(),
            provider: "memory".into(),
            fields: BTreeMap::new(),
        };
        for stop_finishes_first in [false, true] {
            let accounts = Connections::default();
            assert!(accounts.request_stop("first", Some(10)).is_none());
            assert!(matches!(
                accounts.begin("first", 10, &start),
                Err(AppError::Cancelled(_))
            ));
            let attempt = accounts.begin("first", 11, &start).unwrap();
            assert!(accounts.request_stop("first", Some(10)).is_none());
            assert!(accounts.request_stop("other", Some(11)).is_none());
            assert!(!attempt.cancel.is_cancelled());
            assert!(accounts.request_stop("first", Some(11)).is_some());
            assert!(attempt.cancel.is_cancelled());
            assert!(accounts.request_stop("first", Some(11)).is_none());
            if stop_finishes_first {
                accounts.stopped();
                assert!(matches!(
                    accounts.begin("first", 12, &start),
                    Err(AppError::Busy(_))
                ));
            }
            let reply = Ok(SetupResult {
                name: "Sample".into(),
                question: None,
            });
            assert!(matches!(
                accounts.complete(attempt, reply, None),
                Err(AppError::Cancelled(_))
            ));
            if !stop_finishes_first {
                assert!(matches!(
                    accounts.begin("first", 12, &start),
                    Err(AppError::Busy(_))
                ));
                accounts.stopped();
            }
            assert!(!accounts.active(None));
            let next = accounts.begin("first", 12, &start).unwrap();
            assert!(accounts.request_stop("first", Some(11)).is_none());
            assert!(!next.cancel.is_cancelled());
        }
    }

    #[test]
    fn protected_questions_send_no_prior_values_or_help_back_to_the_window() {
        for name in [
            "client_secret",
            "ACCESS_TOKEN",
            "pass",
            "passphrase",
            "Password",
        ] {
            let reply = json!({"Option":{"Name":name, "DefaultStr":"sample-value", "Help":"sample-value", "Exclusive":true,
                "Examples":[{"Value":"sample-value","Help":"sample-value"}]},"State":"continue"});
            let prompt = question(&reply).unwrap().unwrap();
            assert!(prompt.password && !prompt.exclusive && prompt.choices.is_empty());
            assert!(!serde_json::to_string(&prompt)
                .unwrap()
                .contains("sample-value"));
        }
    }

    #[test]
    fn validates_fields_and_locks_down_oauth() {
        for name in ["Z", "x:", "   ", "a,b", "a=b", "tmp\n", "-foo", "a\\path"] {
            assert!(validate_name(name).is_err());
        }
        validate_name("My Google Drive").unwrap();
        assert!(parameters(
            "drive",
            BTreeMap::from([("auth_url".into(), "https://example.invalid".into())])
        )
        .is_err());
        assert!(parameters(
            "sftp",
            BTreeMap::from([("ssh".into(), "not-allowed".into())])
        )
        .is_err());
        assert!(parameters("local", BTreeMap::new()).is_err());
        let ask = question(
            &json!({"State":"x","Option":{"Name":"client_secret","DefaultStr":"do not show"}}),
        )
        .unwrap()
        .unwrap();
        assert!(ask.password && ask.default.is_empty());
        assert!(local_auth("http://127.0.0.1:53682/auth?state=abc"));
        assert!(!local_auth(
            "http://127.0.0.1:53682@outside.test/auth?state=abc"
        ));
        assert!(!local_auth("http://localhost:80/auth"));
    }
    #[test]
    #[ignore = "requires staged rclone, stops before browser authentication"]
    fn drive_and_oauth_setup_stay_private_until_authorization() {
        let dir = tempfile::tempdir().unwrap();
        let cloud = Cloud::fixture(dir.path());
        let connections = Connections::default();
        for (provider, personal) in [
            ("drive", false),
            ("drive", true),
            ("onedrive", false),
            ("dropbox", false),
        ] {
            let fields = if personal {
                BTreeMap::from([
                    (
                        "client_id".into(),
                        "example-desktop.apps.googleusercontent.com".into(),
                    ),
                    ("client_secret".into(), "fixture-only".into()),
                ])
            } else {
                BTreeMap::new()
            };
            let name = "Pending account";
            let start = connections
                .setup(
                    &cloud,
                    "first",
                    1,
                    Setup::Start {
                        name: name.into(),
                        provider: provider.into(),
                        fields,
                    },
                )
                .unwrap();
            let rc = cloud.client().unwrap();
            assert!(rc.account(name).unwrap().is_none());
            let mut question = start.question.unwrap();
            // The pinned Drive provider first asks for consent to try its
            // retiring shared client. A personal desktop client skips it.
            if provider == "drive" && !personal {
                assert_eq!(question.key, "config_shared_client_id");
                assert_eq!(question.default, "false");
                question = connections
                    .setup(
                        &cloud,
                        "first",
                        1,
                        Setup::Answer {
                            answer: "true".into(),
                        },
                    )
                    .unwrap()
                    .question
                    .unwrap();
            }
            assert_eq!(question.key, "config_is_local");
            assert!(question.choices.iter().any(|choice| choice.value == "true"));
            assert!(matches!(
                connections.setup(
                    &cloud,
                    "other",
                    1,
                    Setup::Answer {
                        answer: "true".into()
                    }
                ),
                Err(AppError::Busy(_))
            ));
            assert!(connections.active(Some("first")));
            assert!(!connections.active(Some("other")));
            connections.close(&cloud, "other", None);
            assert!(connections.active(None));
            assert_eq!(rc.names().unwrap(), [name]);
            connections.close(&cloud, "first", None);
            assert!(!connections.active(None));
            assert!(rc.names().unwrap().is_empty());
        }
        cloud.shutdown();
    }

    #[test]
    #[ignore = "requires staged rclone"]
    fn connects_and_removes_only_the_selected_account() {
        let dir = tempfile::tempdir().unwrap();
        let cloud = Cloud::fixture(dir.path());
        let connections = Connections::default();
        let request = || Setup::Start {
            name: "My Files".into(),
            provider: "memory".into(),
            fields: BTreeMap::default(),
        };
        assert!(connections
            .setup(&cloud, "a", 1, request())
            .unwrap()
            .question
            .is_none());
        let rc = cloud.client().unwrap();
        assert_eq!(rc.require_account("My Files").unwrap().kind, "memory");
        assert!(matches!(
            connections.setup(&cloud, "a", 2, request()),
            Err(AppError::Conflict(_))
        ));
        assert_eq!(rc.names().unwrap().len(), 1);
        rc.forget("My Files").unwrap();
        assert!(rc.names().unwrap().is_empty());
        cloud.shutdown();
    }
}
