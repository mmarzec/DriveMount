// SPDX-License-Identifier: GPL-3.0-or-later

//! Reads the room left on mounted drives for the window's free-space bars. Windows asks the server,
//! which can take as long as the server does, so each reading is made on a blocking thread of the
//! runtime and its answer posted back to the UI thread (NFR-PERF-10).

use std::collections::HashSet;
use std::io;
use std::sync::{Arc, Mutex, PoisonError};

use drivemount_vfs::DriveLetter;
use drivemount_win::drives::Space;
use tokio::runtime::Handle;
use uuid::Uuid;

use super::engine::ToUi;

/// How a drive is measured: `drivemount_win::drives::space` in the app. Blocks.
pub(super) type Measure = fn(DriveLetter) -> io::Result<Space>;

/// What [`MainUi::set_space_reader`](crate::ui::MainUi::set_space_reader) is given. A drive still
/// being read is not asked again, so that one whose server does not answer takes one thread, not
/// one more each round; its row keeps the reading it had.
pub(super) fn reader(
    runtime: Handle,
    to_ui: ToUi,
    measure: Measure,
) -> impl Fn(Vec<(Uuid, DriveLetter)>) + 'static {
    let reading: Arc<Mutex<HashSet<DriveLetter>>> = Arc::default();
    move |drives| {
        for (id, letter) in drives {
            let started = reading
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(letter);
            if !started {
                continue;
            }
            let reading = Arc::clone(&reading);
            let to_ui = Arc::clone(&to_ui);
            runtime.spawn_blocking(move || {
                let space = measure(letter)
                    .inspect_err(|error| {
                        tracing::debug!(%letter, %error, "could not read the room left on a drive");
                    })
                    .ok();
                reading
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&letter);
                to_ui(Box::new(move |ui| ui.set_space(id, letter, space)));
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Condvar;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;

    static MEASURED: AtomicUsize = AtomicUsize::new(0);
    static GATE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

    /// Answers only once the gate is open, as a server that is slow to.
    fn slow(_letter: DriveLetter) -> io::Result<Space> {
        MEASURED.fetch_add(1, Ordering::SeqCst);
        let (open, opened) = &GATE;
        let guard = open.lock().unwrap();
        drop(opened.wait_while(guard, |open| !*open).unwrap());
        Ok(Space {
            total: 100,
            free: 30,
        })
    }

    #[test]
    fn a_drive_still_being_read_is_not_asked_again() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .build()
            .unwrap();
        let answered = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&answered);
        let to_ui: ToUi = Arc::new(move |_action| {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        let read = reader(runtime.handle().clone(), to_ui, slow);
        let (m, n) = (
            DriveLetter::new('M').unwrap(),
            DriveLetter::new('N').unwrap(),
        );
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());

        read(vec![(a, m), (b, n)]);
        read(vec![(a, m), (b, n)]);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while MEASURED.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(MEASURED.load(Ordering::SeqCst), 2, "one reading per drive");

        let (open, opened) = &GATE;
        *open.lock().unwrap() = true;
        opened.notify_all();
        while answered.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(answered.load(Ordering::SeqCst), 2);

        // Answered, so asked again.
        read(vec![(a, m)]);
        while answered.load(Ordering::SeqCst) < 3 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(MEASURED.load(Ordering::SeqCst), 3);
    }
}
