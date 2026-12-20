//! Runs blocking work (network, store, catalog) off the GTK thread and hands the result back on it.

use std::sync::mpsc::{self, TryRecvError};
use std::time::Duration;

/// Spawns `work` on a worker thread and calls `done` on the GTK main loop with its result.
pub fn run_blocking<T, F, D>(name: &'static str, work: F, done: D)
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    D: FnOnce(T) + 'static,
{
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _ = tx.send(work());
        });
    if spawned.is_err() {
        eprintln!("[gtk4] cannot spawn {name}");
        return;
    }
    let mut done = Some(done);
    glib::timeout_add_local(Duration::from_millis(40), move || match rx.try_recv() {
        Ok(value) => {
            if let Some(done) = done.take() {
                done(value);
            }
            glib::ControlFlow::Break
        }
        Err(TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(TryRecvError::Disconnected) => {
            eprintln!("[gtk4] worker {name} ended without a result");
            done.take();
            glib::ControlFlow::Break
        }
    });
}
