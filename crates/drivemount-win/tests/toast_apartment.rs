// SPDX-License-Identifier: GPL-3.0-or-later

//! Notifications go on working once the COM class's thread has gone. It may have been the only one in
//! COM's multithreaded apartment; when that ends, Windows unloads the notification libraries, and the
//! next call, or one still running on another thread, crashed the process.
//!
//! In a file, so a process, of its own: it only shows if the class comes before any other use of
//! Windows Runtime, as the first use without an apartment makes one that stays.
#![cfg(windows)]

use std::sync::Arc;

use drivemount_win::toast::{AppId, Toasts, unregister};
use uuid::Uuid;

#[test]
fn notifications_outlive_the_class() {
    let app = AppId {
        aumid: format!("DriveMount.Test.apartment.{}", std::process::id()),
        display_name: "DriveMount test: apartment".to_owned(),
        activator: Uuid::new_v4(),
    };
    for _ in 0..20 {
        let toasts = Toasts::start(&app, Arc::new(|_| {})).unwrap();
        // Uses the notification history, on this thread, which has no apartment of its own.
        unregister(&app).unwrap();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..20 {
                        unregister(&app).unwrap();
                    }
                });
            }
            drop(toasts);
        });
        unregister(&app).unwrap();
    }
}
