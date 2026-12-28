//! Read-only, window-scoped Quick Preview. Only an explicitly opened item
//! acquires a random media URL. Thumbnails never download virtual files.
mod protocol;
mod render;
mod source;
use crate::{
    cloud::Cloud,
    error::{blocking, AppError, ResultOf},
    tools::Tools,
    vfs::VfsUri,
};
use parking_lot::Mutex;
pub(crate) use protocol::respond;
use serde::Serialize;
use source::Input;
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};
use tauri::{Manager, WebviewWindow};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

fn unsupported() -> AppError {
    AppError::Unsupported("No preview is available for this type of file.".into())
}
fn cancelled() -> AppError {
    AppError::Cancelled("Preview closed.".into())
}
fn gone() -> AppError {
    AppError::InvalidSession("Preview expired. Open the file again.".into())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Image,
    Video,
    Audio,
    Pdf,
    Text,
}

#[derive(Serialize)]
pub struct Payload {
    kind: Kind,
    token: Option<String>,
    length: u64,
    raw: bool,
    text: Option<String>,
    truncated: bool,
}
struct Asset {
    input: Input,
    mime: &'static str,
    kind: Kind,
    raw: bool,
}
enum Content {
    File(Asset),
    Text(String, bool),
}
struct Ticket {
    id: String,
    cancel: CancellationToken,
    asset: Option<Arc<Asset>>,
}
type Key = (String, u64);

#[derive(Default)]
struct Registry {
    active: HashMap<Key, Ticket>,
    // Cancellation can reach the worker first. Remember only unmatched
    // requests, independently for each window and without any file paths.
    cancelled: HashMap<String, VecDeque<u64>>,
}
#[derive(Clone)]
pub(crate) struct Previews {
    tickets: Arc<Mutex<Registry>>,
    views: Arc<Semaphore>,
    thumbnails: Arc<Semaphore>,
}
impl Default for Previews {
    fn default() -> Self {
        Self {
            tickets: Default::default(),
            views: Arc::new(Semaphore::new(3)),
            thumbnails: Arc::new(Semaphore::new(2)),
        }
    }
}
impl Previews {
    fn start(&self, key: &Key) -> ResultOf<(String, CancellationToken)> {
        let mut registry = self.tickets.lock();
        if registry
            .cancelled
            .get(&key.0)
            .is_some_and(|ids| ids.contains(&key.1))
        {
            return Err(cancelled());
        }
        let tickets = &mut registry.active;
        if tickets.contains_key(key) || tickets.keys().filter(|k| k.0 == key.0).count() >= 16 {
            return Err(AppError::Busy(
                "Too many pending previews. Try again.".into(),
            ));
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        let cancel = CancellationToken::new();
        tickets.insert(
            key.clone(),
            Ticket {
                id: id.clone(),
                cancel: cancel.clone(),
                asset: None,
            },
        );
        Ok((id, cancel))
    }
    fn publish(&self, key: &Key, id: String, content: Content) -> ResultOf<Payload> {
        let mut registry = self.tickets.lock();
        let tickets = &mut registry.active;
        let ticket = tickets
            .get_mut(key)
            .filter(|t| t.id == id)
            .ok_or_else(cancelled)?;
        match content {
            Content::Text(text, truncated) => {
                tickets.remove(key);
                Ok(Payload {
                    kind: Kind::Text,
                    token: None,
                    length: text.len() as u64,
                    raw: false,
                    text: Some(text),
                    truncated,
                })
            }
            Content::File(asset) => {
                let payload = Payload {
                    kind: asset.kind,
                    token: Some(id),
                    length: asset.input.size,
                    raw: asset.raw,
                    text: None,
                    truncated: false,
                };
                ticket.asset = Some(Arc::new(asset));
                Ok(payload)
            }
        }
    }
    fn lookup(&self, label: &str, id: &str) -> ResultOf<Arc<Asset>> {
        self.tickets
            .lock()
            .active
            .iter()
            .find(|((owner, _), ticket)| owner == label && ticket.id == id)
            .and_then(|(_, ticket)| ticket.asset.clone())
            .ok_or_else(gone)
    }
    fn finish(&self, key: &Key, id: Option<&str>) {
        let ticket = {
            let mut registry = self.tickets.lock();
            if id.is_some_and(|id| registry.active.get(key).is_none_or(|t| t.id != id)) {
                return;
            }
            let found = registry.active.remove(key);
            if found.is_none() && id.is_none() {
                let ids = registry.cancelled.entry(key.0.clone()).or_default();
                if !ids.contains(&key.1) {
                    if ids.len() == 128 {
                        ids.pop_front();
                    }
                    ids.push_back(key.1);
                }
            }
            found
        };
        if let Some(ticket) = ticket {
            ticket.cancel.cancel();
        }
    }
    pub(crate) fn stop(&self, label: &str) {
        let expired = {
            let mut registry = self.tickets.lock();
            registry.cancelled.remove(label);
            let tickets = &mut registry.active;
            let keys = tickets
                .keys()
                .filter(|(owner, _)| owner == label)
                .cloned()
                .collect::<Vec<_>>();
            keys.iter()
                .filter_map(|key| tickets.remove(key))
                .collect::<Vec<_>>()
        };
        for ticket in &expired {
            ticket.cancel.cancel();
        }
        // An archive ticket can own an extracted file. Drop it off the event loop.
        if !expired.is_empty() {
            tauri::async_runtime::spawn_blocking(move || drop(expired));
        }
    }
}
async fn permit<'a>(
    semaphore: &'a Semaphore,
    cancel: &CancellationToken,
) -> ResultOf<tokio::sync::SemaphorePermit<'a>> {
    tokio::select! {
        p=semaphore.acquire()=>p.map_err(|_|cancelled()),
        _=cancel.cancelled()=>Err(cancelled()),
    }
}
#[tauri::command]
pub async fn preview_extract(
    window: WebviewWindow,
    uri: VfsUri,
    password: Option<String>,
    request: u64,
) -> ResultOf<Payload> {
    let service = window.state::<Previews>().inner().clone();
    let tools = window.state::<Tools>().inner().clone();
    let cloud = window.state::<Cloud>().inner().clone();
    let key = (window.label().to_owned(), request);
    let (id, cancel) = service.start(&key)?;
    let _permit = permit(&service.views, &cancel).await?;
    let work = blocking(move || render::open(&tools, &cloud, uri, password, cancel)).await;
    match work {
        Ok(content) => service.publish(&key, id, content),
        Err(e) => {
            service.finish(&key, Some(&id));
            Err(e)
        }
    }
}
#[tauri::command]
pub async fn preview_thumbnail(
    window: WebviewWindow,
    uri: VfsUri,
    edge: u32,
    version: (Option<u64>, Option<i64>),
    request: u64,
) -> ResultOf<tauri::ipc::Response> {
    let service = window.state::<Previews>().inner().clone();
    let tools = window.state::<Tools>().inner().clone();
    let key = (window.label().to_owned(), request);
    let (id, cancel) = service.start(&key)?;
    let _permit = permit(&service.thumbnails, &cancel).await?;
    let result = blocking(move || render::thumbnail(&tools, uri, edge, version, &cancel)).await;
    service.finish(&key, Some(&id));
    result.map(tauri::ipc::Response::new)
}
#[tauri::command]
pub async fn preview_chunk(
    window: WebviewWindow,
    token: String,
    offset: u64,
    count: u64,
) -> ResultOf<tauri::ipc::Response> {
    let asset = window.state::<Previews>().lookup(window.label(), &token)?;
    if asset.kind != Kind::Pdf || count > source::BLOCK {
        return Err(unsupported());
    }
    blocking(move || {
        asset
            .input
            .read(offset, count)
            .map(tauri::ipc::Response::new)
    })
    .await
}
#[tauri::command]
pub async fn preview_cancel(window: WebviewWindow, request: u64) -> ResultOf<()> {
    let service = window.state::<Previews>().inner().clone();
    let key = (window.label().to_owned(), request);
    blocking(move || {
        service.finish(&key, None);
        Ok(())
    })
    .await
}
