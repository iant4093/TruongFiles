//! Coalesce a burst of changes into a single save without doing disk I/O
//! while the UI holds a lock. Each writer has at most one pending signal.
use parking_lot::Mutex;
use std::sync::{
    mpsc::{sync_channel, SyncSender, TrySendError},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_millis(100);

enum Message {
    Save,
    Finish,
}

pub struct Writer {
    sender: SyncSender<Message>,
    worker: Mutex<Option<JoinHandle<()>>>,
    error: Arc<Mutex<Option<String>>>,
}

impl Writer {
    pub fn start(
        name: &'static str,
        save_at_exit: bool,
        mut save_latest: impl FnMut() -> Result<(), String> + Send + 'static,
    ) -> std::io::Result<Self> {
        let (sender, receiver) = sync_channel(1);
        let error = Arc::new(Mutex::new(None));
        let last_error = error.clone();
        let worker = thread::Builder::new().name(name.into()).spawn(move || {
            while let Ok(signal) = receiver.recv() {
                let mut finish = matches!(signal, Message::Finish);
                if finish && !save_at_exit && last_error.lock().is_none() {
                    break;
                }
                // A fixed window avoids postponing saves indefinitely while
                // the user keeps resizing panes or changing folder views.
                let deadline = Instant::now() + INTERVAL;
                while !finish && Instant::now() < deadline {
                    match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    {
                        Ok(Message::Save) => {}
                        Ok(Message::Finish) => finish = true,
                        Err(_) => break,
                    }
                }
                let failure = save_latest().err();
                if let Some(reason) = &failure {
                    tracing::error!("{name} could not persist changes: {reason}");
                }
                *last_error.lock() = failure;
                if finish {
                    break;
                }
            }
        })?;
        Ok(Self {
            sender,
            worker: Mutex::new(Some(worker)),
            error,
        })
    }

    // A full mailbox already contains the wake-up for the latest snapshot.
    pub fn schedule(&self) -> Result<(), String> {
        match self.sender.try_send(Message::Save) {
            Ok(()) | Err(TrySendError::Full(_)) => self.error.lock().clone().map_or(Ok(()), Err),
            Err(TrySendError::Disconnected(_)) => Err("The save worker has stopped.".into()),
        }
    }

    /// Called at application exit. Any queued changes are saved before joining.
    pub fn finish(&self) {
        if let Some(worker) = self.worker.lock().take() {
            let _ = self.sender.send(Message::Finish);
            if worker.join().is_err() {
                tracing::error!("Save worker exited unexpectedly.");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::channel;

    #[test]
    fn slow_disk_never_blocks_updates_and_the_final_value_is_flushed() {
        let count = Arc::new(AtomicUsize::new(0));
        let pending = count.clone();
        let (began, block) = channel();
        let (release, hold) = channel();
        let (saved, results) = channel();
        let writer = Writer::start("slow-disk", false, move || {
            let n = pending.load(Ordering::SeqCst);
            if n == 0 {
                began.send(()).unwrap();
                hold.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            saved.send(n).unwrap();
            Ok(())
        })
        .unwrap();
        writer.schedule().unwrap();
        block.recv_timeout(Duration::from_secs(5)).unwrap();
        for n in 1..=1000 {
            count.store(n, Ordering::SeqCst);
            writer.schedule().unwrap();
        }
        release.send(()).unwrap();
        writer.finish();
        writer.finish();
        assert_eq!(results.into_iter().collect::<Vec<_>>(), [0, 1000]);
        assert!(writer.schedule().is_err());
    }
}
