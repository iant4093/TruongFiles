//! The queue belongs to the app. Progress goes to the submitting IPC channel
//! and a small bounded activity history so another window can take over.
use super::{Description, Job, Progress, Queue};
use crate::{
    commands::AppState,
    error::{AppError, ResultOf},
};
use parking_lot::Mutex;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    future::Future,
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant},
};
use tauri::{ipc::Channel, AppHandle, Emitter, State};

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    Running,
    Paused,
    Cancelling,
    Cancelled,
    Failed,
    Done,
}
impl Status {
    fn finished(self) -> bool {
        matches!(self, Self::Done | Self::Cancelled | Self::Failed)
    }
}

#[derive(Clone, Serialize)]
pub struct Activity {
    job_id: u64,
    #[serde(flatten)]
    description: Description,
    status: Status,
    pausable: bool,
    bytes_done: u64,
    bytes_total: Option<u64>,
    speed_bps: u64,
    eta_sec: Option<u64>,
    detail: String,
    revision: u64,
    generation: u64,
    #[serde(skip)]
    clock: ActiveTime,
}

#[derive(Default, Clone)]
struct ActiveTime {
    since: Option<Instant>,
    elapsed: Duration,
}

impl ActiveTime {
    fn run(&mut self, now: Instant) {
        self.since.get_or_insert(now);
    }
    fn stop(&mut self, now: Instant) {
        if let Some(since) = self.since.take() {
            self.elapsed += now.saturating_duration_since(since);
        }
    }
    fn seconds(&self, now: Instant) -> f64 {
        let live = self
            .since
            .map_or(Duration::ZERO, |since| now.saturating_duration_since(since));
        (self.elapsed + live).as_secs_f64().max(0.1)
    }
}

impl Activity {
    fn queued(job_id: u64, description: Description, pausable: bool, generation: u64) -> Self {
        Self {
            job_id,
            description,
            status: Status::Queued,
            pausable,
            bytes_done: 0,
            bytes_total: None,
            speed_bps: 0,
            eta_sec: None,
            detail: String::new(),
            revision: 0,
            generation,
            clock: ActiveTime::default(),
        }
    }
    fn transition(&mut self, status: Status, now: Instant) {
        self.status = status;
        if status == Status::Running {
            self.clock.run(now);
        } else {
            self.clock.stop(now);
            self.speed_bps = 0;
            self.eta_sec = None;
        }
    }
    fn progress(
        &mut self,
        done: u64,
        total: Option<u64>,
        measure: Option<(u64, Option<u64>)>,
        now: Instant,
    ) {
        self.bytes_done = done;
        self.bytes_total = total;
        if self.status != Status::Running {
            return;
        }
        let speed = measure.map_or_else(
            || (done as f64 / self.clock.seconds(now)) as u64,
            |(speed, _)| speed,
        );
        self.speed_bps = speed;
        self.eta_sec = measure
            .and_then(|(_, eta)| eta)
            .or_else(|| total.and_then(|size| size.saturating_sub(done).checked_div(speed)));
    }
}

#[derive(Default)]
struct History {
    rows: BTreeMap<u64, Activity>,
    generation: u64,
}

#[derive(Clone, Serialize)]
struct Cleared {
    generation: u64,
    active: Vec<u64>,
}

impl History {
    fn clear_finished(&mut self) -> Cleared {
        self.generation += 1;
        let generation = self.generation;
        self.rows.retain(|_, item| {
            item.generation = generation;
            !item.status.finished()
        });
        Cleared {
            generation,
            active: self.rows.keys().copied().collect(),
        }
    }
}

#[derive(Default, Clone)]
pub(super) struct Ledger(Arc<Mutex<History>>);

#[derive(Clone)]
pub(super) struct Reporter {
    app: AppHandle,
    ledger: Ledger,
}
impl Reporter {
    fn update(&self, id: u64, apply: impl FnOnce(&mut Activity)) {
        let item = {
            let mut items = self.ledger.0.lock();
            let Some(item) = items.rows.get_mut(&id) else {
                return;
            };
            if item.status.finished() {
                return;
            }
            apply(item);
            item.revision += 1;
            item.clone()
        };
        let _ = self.app.emit("jobs:update", item);
    }
    pub(super) fn progress(
        &self,
        id: u64,
        done: u64,
        total: Option<u64>,
        measure: Option<(u64, Option<u64>)>,
    ) {
        self.update(id, |activity| {
            activity.progress(done, total, measure, Instant::now())
        });
    }
}

impl Queue {
    pub(crate) fn start<F, Fut>(
        self: &Arc<Self>,
        app: AppHandle,
        description: Description,
        pausable: bool,
        channel: Channel<Progress>,
        work: F,
    ) -> ResultOf<u64>
    where
        F: FnOnce(Job) -> Fut + Send + 'static,
        Fut: Future<Output = ResultOf<String>> + Send + 'static,
    {
        let reporter = Reporter {
            app,
            ledger: self.ledger.clone(),
        };
        let worker = reporter.clone();
        // Register the ledger entry before allowing a tiny task to finish.
        let (ready, wait) = tokio::sync::oneshot::channel();
        let (id, task) = self.submit(Some(channel), move |mut job| async move {
            wait.await
                .map_err(|_| AppError::Cancelled("Window closed.".into()))?;
            worker.update(job.id, |item| {
                if item.status == Status::Queued {
                    item.transition(Status::Running, Instant::now());
                }
            });
            job.reporter = Some(worker);
            work(job).await
        })?;
        {
            let mut history = self.ledger.0.lock();
            let generation = history.generation;
            let entries = &mut history.rows;
            while entries.len() >= 100 {
                let Some(old) = entries
                    .values()
                    .find(|i| i.status.finished())
                    .map(|i| i.job_id)
                else {
                    break;
                };
                entries.remove(&old);
            }
            entries.insert(id, Activity::queued(id, description, pausable, generation));
        }
        reporter.update(id, |_| {});
        let _ = ready.send(());
        tokio::spawn(async move {
            let result = task
                .await
                .unwrap_or_else(|_| Err(AppError::Worker("A worker stopped unexpectedly.".into())));
            reporter.update(id, |item| {
                let (status, detail) = match result {
                    Ok(message) => (Status::Done, message),
                    Err(AppError::Cancelled(message)) => (Status::Cancelled, message),
                    Err(e) => (Status::Failed, e.to_string()),
                };
                item.transition(status, Instant::now());
                item.detail = detail;
                if status == Status::Done {
                    item.bytes_done = item.bytes_total.unwrap_or(item.bytes_done);
                }
            });
        });
        Ok(id)
    }
}

#[tauri::command]
pub fn job_list(state: State<'_, AppState>) -> Vec<Activity> {
    state.jobs.ledger.0.lock().rows.values().cloned().collect()
}
#[tauri::command]
pub fn job_clear(state: State<'_, AppState>, app: AppHandle) {
    let event = state.jobs.ledger.0.lock().clear_finished();
    let _ = app.emit("jobs:cleared", event);
}
#[tauri::command]
pub fn job_cancel(state: State<'_, AppState>, app: AppHandle, job_id: u64) {
    if state.jobs.cancel(job_id) {
        Reporter {
            app,
            ledger: state.jobs.ledger.clone(),
        }
        .update(job_id, |item| {
            item.transition(Status::Cancelling, Instant::now())
        });
    }
}
#[tauri::command]
pub fn job_pause(state: State<'_, AppState>, app: AppHandle, job_id: u64, paused: bool) {
    let Some(control) = state.jobs.active.lock().get(&job_id).cloned() else {
        return;
    };
    Reporter {
        app,
        ledger: state.jobs.ledger.clone(),
    }
    .update(job_id, |item| {
        if item.pausable && matches!(item.status, Status::Running | Status::Paused) {
            control.hold.store(paused, Ordering::Release);
            item.transition(
                if paused {
                    Status::Paused
                } else {
                    Status::Running
                },
                Instant::now(),
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn task(id: u64) -> Activity {
        Activity::queued(id, Description::new("Copy · Map.tif".into(), None), true, 0)
    }
    #[test]
    fn progress_counts_running_time_only_and_discards_stale_estimates() {
        let mut row = task(22);
        let time = Instant::now();
        let at = |s| time + Duration::from_secs(s);
        row.transition(Status::Running, at(10));
        row.progress(200, Some(1000), None, at(12));
        assert_eq!((row.speed_bps, row.eta_sec), (100, Some(8)));
        row.transition(Status::Paused, at(12));
        row.transition(Status::Paused, at(80));
        row.progress(200, Some(1000), Some((400, Some(3))), at(90));
        assert_eq!((row.speed_bps, row.eta_sec), (0, None));
        row.transition(Status::Running, at(112));
        row.transition(Status::Running, at(113));
        row.progress(500, Some(1000), None, at(115));
        assert_eq!((row.speed_bps, row.eta_sec), (100, Some(5)));
        row.progress(600, Some(1000), Some((25, Some(16))), at(116));
        assert_eq!((row.speed_bps, row.eta_sec), (25, Some(16)));
        row.transition(Status::Cancelling, at(117));
        assert_eq!((row.speed_bps, row.eta_sec), (0, None));
    }
    #[test]
    fn clearing_history_advances_pending_jobs_and_preserves_running_work() {
        let mut history = History::default();
        for (id, status) in [
            (1, Status::Done),
            (2, Status::Cancelled),
            (3, Status::Running),
            (4, Status::Failed),
            (5, Status::Queued),
            (6, Status::Paused),
        ] {
            let mut row = task(id);
            row.transition(status, Instant::now());
            history.rows.insert(id, row);
        }
        let first = history.clear_finished();
        assert_eq!(first.active, [3, 5, 6]);
        assert_eq!(first.generation, 1);
        assert!(history.rows.values().all(|r| r.generation == 1));
        let old = serde_json::to_value(history.rows.get(&3).unwrap()).unwrap();
        assert_eq!(old["label"], "Copy · Map.tif");
        assert!(old.get("clock").is_none());
        history
            .rows
            .get_mut(&3)
            .unwrap()
            .transition(Status::Done, Instant::now());
        let next = history.clear_finished();
        assert_eq!(next.active, [5, 6]);
        assert_eq!(next.generation, 2);
        assert_eq!(old["generation"], 1);
    }
}
