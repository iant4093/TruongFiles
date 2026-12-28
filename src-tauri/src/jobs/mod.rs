//! A single queue for all windows. A permit limits running jobs, and a second
//! limit keeps pending closures bounded. Workers own cleanup on cancellation.
use crate::error::AppError;
pub mod archive_ops;
pub mod convert;
pub(crate) mod description;
pub(crate) use description::Description;
pub(crate) mod inspect;
pub(crate) mod media;
pub mod rename;
pub mod task;
use parking_lot::{Condvar, Mutex};
use serde::Serialize;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use tauri::ipc::Channel;
use tokio::{sync::Semaphore, task::JoinHandle};
use tokio_util::sync::CancellationToken;

const CAPACITY: usize = 128;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Serialize)]
pub struct Progress {
    pub job_id: u64,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
}

pub struct Job {
    pub id: u64,
    pub cancel: CancellationToken,
    progress: Option<Channel<Progress>>,
    last_update: Option<Instant>,
    reporter: Option<task::Reporter>,
    hold: Arc<AtomicBool>,
}

impl Job {
    /// Blocking workers call this between entries and blocks. Cancelling a
    /// paused job always wakes it without having to resume the queue.
    pub fn checkpoint(&self) -> crate::error::ResultOf<()> {
        while self.hold.load(Ordering::Acquire) && !self.cancel.is_cancelled() {
            std::thread::sleep(Duration::from_millis(70));
        }
        if self.cancel.is_cancelled() {
            return Err(AppError::Cancelled("Cancelled.".into()));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self::detached(CancellationToken::new())
    }

    pub(crate) fn detached(cancel: CancellationToken) -> Self {
        Self {
            id: 0,
            cancel,
            progress: None,
            last_update: None,
            reporter: None,
            hold: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The task's return value, not a progress event, signals completion.
    pub fn report(&mut self, bytes_done: u64, bytes_total: Option<u64>) {
        self.report_measured(bytes_done, bytes_total, None);
    }
    pub(crate) fn report_measured(
        &mut self,
        bytes_done: u64,
        bytes_total: Option<u64>,
        measure: Option<(u64, Option<u64>)>,
    ) {
        if self
            .last_update
            .is_some_and(|last| last.elapsed() < PROGRESS_INTERVAL)
        {
            return;
        }
        self.last_update = Some(Instant::now());
        if let Some(reporter) = &self.reporter {
            reporter.progress(self.id, bytes_done, bytes_total, measure);
        }
        let Some(channel) = &self.progress else {
            return;
        };
        if channel
            .send(Progress {
                job_id: self.id,
                bytes_done,
                bytes_total,
            })
            .is_err()
        {
            // A window can close without cancelling its transfers.
            self.progress = None;
        }
    }
}

pub struct Queue {
    permits: Semaphore,
    paused: Arc<AtomicBool>,
    next_id: AtomicU64,
    active: Mutex<HashMap<u64, Control>>,
    ledger: task::Ledger,
    idle: Condvar,
}

#[derive(Clone)]
struct Control {
    token: CancellationToken,
    hold: Arc<AtomicBool>,
}

struct Registration(Arc<Queue>, u64);

impl Drop for Registration {
    fn drop(&mut self) {
        let mut jobs = self.0.active.lock();
        jobs.remove(&self.1);
        if jobs.is_empty() {
            self.0.idle.notify_all();
        }
    }
}

impl Queue {
    pub fn new(parallelism: usize, paused: Arc<AtomicBool>) -> Arc<Self> {
        Arc::new(Self {
            permits: Semaphore::new(parallelism.max(1)),
            paused,
            next_id: AtomicU64::new(1),
            active: Mutex::new(HashMap::new()),
            ledger: task::Ledger::default(),
            idle: Condvar::new(),
        })
    }

    pub fn count(&self) -> usize {
        self.active.lock().len()
    }

    /// Call from the async runtime. File providers must move blocking work
    /// to a blocking worker, and check cancellation before committing a write.
    pub fn submit<F, Fut, T>(
        self: &Arc<Self>,
        progress: Option<Channel<Progress>>,
        work: F,
    ) -> Result<(u64, JoinHandle<Result<T, AppError>>), AppError>
    where
        F: FnOnce(Job) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, AppError>> + Send + 'static,
        T: Send + 'static,
    {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let cancel = CancellationToken::new();
        let hold = Arc::new(AtomicBool::new(false));
        {
            let mut jobs = self.active.lock();
            if self.paused.load(Ordering::Acquire) || jobs.len() >= CAPACITY {
                return Err(AppError::Busy("The job queue is busy.".into()));
            }
            jobs.insert(
                id,
                Control {
                    token: cancel.clone(),
                    hold: hold.clone(),
                },
            );
        }
        let registration = Registration(self.clone(), id);
        // Identify queued work immediately. A caller can close a checksum
        // dialog before a permit or the first block of input is available.
        if let Some(channel) = &progress {
            let _ = channel.send(Progress {
                job_id: id,
                bytes_done: 0,
                bytes_total: None,
            });
        }
        let task = tokio::spawn(async move {
            let guard = registration;
            let _permit = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(AppError::Cancelled("Cancelled before starting.".into())),
                permit = guard.0.permits.acquire() => permit.map_err(|_| AppError::Busy("Queue closed.".into()))?,
            };
            work(Job {
                id,
                cancel,
                progress,
                last_update: None,
                reporter: None,
                hold,
            })
            .await
        });
        Ok((id, task))
    }

    pub fn cancel(&self, id: u64) -> bool {
        let token = self.active.lock().get(&id).cloned();
        if let Some(token) = token {
            token.token.cancel();
            return true;
        }
        false
    }

    /// Only used by shutdown and the updater from a blocking worker.
    pub fn cancel_all_and_wait(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let tokens: Vec<_> = self.active.lock().values().cloned().collect();
        for token in tokens {
            token.token.cancel();
        }
        let mut jobs = self.active.lock();
        while !jobs.is_empty() {
            if self.idle.wait_until(&mut jobs, deadline).timed_out() {
                return jobs.is_empty();
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn queued_cancellation_never_starts_work_and_shutdown_drains() {
        let paused = Arc::new(AtomicBool::new(false));
        let queue = Queue::new(1, paused.clone());
        let (ready, started) = tokio::sync::oneshot::channel();
        let (_, first) = queue
            .submit(None, move |job| async move {
                ready.send(()).unwrap();
                job.cancel.cancelled().await;
                Ok(())
            })
            .unwrap();
        started.await.unwrap();
        let (sent, queued) = std::sync::mpsc::channel();
        let channel = Channel::new(move |body| {
            let tauri::ipc::InvokeResponseBody::Json(response) = body else {
                panic!("Expected progress as JSON")
            };
            sent.send(serde_json::from_str::<serde_json::Value>(&response).unwrap())
                .unwrap();
            Ok(())
        });
        let (id, second) = queue.submit(Some(channel), |_| async { Ok(1) }).unwrap();
        let initial = queued
            .try_recv()
            .expect("queued work has an id before a permit");
        assert_eq!(initial["job_id"], id);
        assert_eq!(initial["bytes_done"], 0);
        assert_eq!(queue.count(), 2);
        assert!(queue.cancel(id));
        assert!(matches!(second.await.unwrap(), Err(AppError::Cancelled(_))));
        paused.store(true, Ordering::Release);
        assert!(queue.submit(None, |_| async { Ok(()) }).is_err());
        let q = queue.clone();
        assert!(
            tokio::task::spawn_blocking(move || q.cancel_all_and_wait(Duration::from_secs(2)))
                .await
                .unwrap()
        );
        first.await.unwrap().unwrap();
        assert_eq!(queue.count(), 0);
    }

    #[tokio::test]
    async fn abort_releases_the_slot() {
        let queue = Queue::new(1, Arc::new(AtomicBool::new(false)));
        let (_, task) = queue
            .submit(None, |job| async move {
                job.cancel.cancelled().await;
                Ok(())
            })
            .unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(queue.count(), 0);
    }
}
