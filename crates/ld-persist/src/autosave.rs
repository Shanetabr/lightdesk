use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, select, unbounded, Receiver, Sender, TrySendError};
use ld_core::Project;

use crate::file::save;

/// Background autosave. `submit` never blocks; the newest snapshot wins and
/// writes happen at most once per `interval`. Pending work is flushed on drop.
pub struct Autosaver {
    tx: Sender<Project>,
    /// Used only to evict a stale queued snapshot (replace semantics).
    evict: Receiver<Project>,
    stop: Sender<()>,
    handle: Option<JoinHandle<()>>,
}

impl Autosaver {
    pub fn new(path: impl Into<PathBuf>, interval: Duration) -> Self {
        let path = path.into();
        let (tx, rx) = bounded::<Project>(1);
        let (stop, stop_rx) = unbounded::<()>();
        let evict = rx.clone();
        let handle = match thread::Builder::new()
            .name("ld-autosave".into())
            .spawn(move || run(path, interval, rx, stop_rx))
        {
            Ok(h) => Some(h),
            Err(e) => {
                log::error!("could not start autosave thread: {e}");
                None
            }
        };
        Self {
            tx,
            evict,
            stop,
            handle,
        }
    }

    /// Queue a snapshot, replacing any not-yet-written one.
    pub fn submit(&self, project: Project) {
        let mut p = project;
        for _ in 0..2 {
            match self.tx.try_send(p) {
                Ok(()) | Err(TrySendError::Disconnected(_)) => return,
                Err(TrySendError::Full(back)) => {
                    let _ = self.evict.try_recv();
                    p = back;
                }
            }
        }
    }
}

fn write(path: &PathBuf, p: &Project) {
    if let Err(e) = save(path, p) {
        log::error!("autosave to {} failed: {e}", path.display());
    }
}

fn run(path: PathBuf, interval: Duration, rx: Receiver<Project>, stop: Receiver<()>) {
    let mut last_write: Option<Instant> = None;
    let mut pending: Option<Project> = None;
    loop {
        match pending.take() {
            None => {
                select! {
                    recv(rx) -> m => match m { Ok(p) => pending = Some(p), Err(_) => return },
                    recv(stop) -> _ => {
                        // select! picks randomly among ready arms: a snapshot
                        // queued just before drop must still be flushed.
                        if let Ok(p) = rx.try_recv() {
                            write(&path, &p);
                        }
                        return;
                    }
                }
            }
            Some(p) => {
                let due =
                    last_write.map_or(Duration::ZERO, |t| interval.saturating_sub(t.elapsed()));
                if due.is_zero() {
                    write(&path, &p);
                    last_write = Some(Instant::now());
                } else {
                    pending = Some(p);
                    select! {
                        recv(rx) -> m => match m { Ok(p) => pending = Some(p), Err(_) => return },
                        recv(stop) -> _ => {
                            // Anything still queued is newer than `pending`.
                            if let Some(p) = rx.try_recv().ok().or(pending.take()) {
                                write(&path, &p);
                            }
                            return;
                        }
                        default(due) => {}
                    }
                }
            }
        }
    }
}

impl Drop for Autosaver {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::load;

    #[test]
    fn debounces_and_latest_wins() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.ldshow");
        let a = Autosaver::new(&p, Duration::from_millis(300));
        a.submit(Project::new("first"));
        thread::sleep(Duration::from_millis(100));
        // First write happened immediately; these are debounced.
        assert_eq!(load(&p).unwrap().name, "first");
        a.submit(Project::new("second"));
        a.submit(Project::new("third"));
        thread::sleep(Duration::from_millis(50));
        assert_eq!(load(&p).unwrap().name, "first");
        thread::sleep(Duration::from_millis(400));
        assert_eq!(load(&p).unwrap().name, "third");
    }

    #[test]
    fn flushes_pending_on_drop() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.ldshow");
        let a = Autosaver::new(&p, Duration::from_secs(60));
        a.submit(Project::new("one"));
        thread::sleep(Duration::from_millis(100));
        a.submit(Project::new("two"));
        drop(a);
        assert_eq!(load(&p).unwrap().name, "two");
    }

    #[test]
    fn idle_queued_snapshot_flushed_on_drop() {
        // Repeat to exercise the race between the queued snapshot and stop.
        for i in 0..50 {
            let d = tempfile::tempdir().unwrap();
            let p = d.path().join("a.ldshow");
            let a = Autosaver::new(&p, Duration::from_secs(60));
            a.submit(Project::new(format!("v{i}")));
            drop(a);
            assert_eq!(load(&p).unwrap().name, format!("v{i}"));
        }
    }

    #[test]
    fn drop_flushes_newest_not_pending() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.ldshow");
        let a = Autosaver::new(&p, Duration::from_secs(60));
        a.submit(Project::new("one"));
        thread::sleep(Duration::from_millis(100));
        a.submit(Project::new("two"));
        thread::sleep(Duration::from_millis(100)); // worker now holds "two" as pending
        a.submit(Project::new("three"));
        drop(a);
        assert_eq!(load(&p).unwrap().name, "three");
    }

    #[test]
    fn submit_never_blocks() {
        let d = tempfile::tempdir().unwrap();
        let a = Autosaver::new(d.path().join("a.ldshow"), Duration::from_secs(60));
        let t = Instant::now();
        for i in 0..1000 {
            a.submit(Project::new(format!("p{i}")));
        }
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}
