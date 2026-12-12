// SPDX-License-Identifier: GPL-3.0-or-later

//! `RamFs::find_name`: Windows names found from the directory's own index (spec §5.6, §5.11),
//! agreeing with `resolve_name` over a listing whatever creates, removes and renames came before.

// clippy.toml exempts only code inside #[test] functions, not the helpers.
#![allow(clippy::unwrap_used)]

use drivemount_ram::RamFs;
use drivemount_vfs::{
    Disposition, FsError, NameError, OpenMode, RemoteFs, RemotePath, Resolved, resolve_name,
};
use proptest::prelude::*;

fn path(path: &str) -> RemotePath {
    RemotePath::new(path).unwrap()
}

async fn touch(fs: &RamFs, file: &str) {
    let handle = fs
        .open(&path(file), OpenMode::write(Disposition::CreateNew))
        .await
        .unwrap();
    fs.close(handle).await.unwrap();
}

async fn find(fs: &RamFs, dir: &str, name: &str) -> Option<String> {
    fs.find_name(&path(dir), name).await.unwrap().unwrap()
}

#[tokio::test]
async fn the_exact_name_wins_and_case_is_ignored_only_when_one_name_matches() {
    let fs = RamFs::new(1 << 20);
    fs.mkdir(&path("/d")).await.unwrap();
    touch(&fs, "/d/Report.txt").await;
    touch(&fs, "/d/notes").await;
    touch(&fs, "/d/NOTES").await;

    assert_eq!(
        find(&fs, "/d", "Report.txt").await.as_deref(),
        Some("Report.txt")
    );
    assert_eq!(
        find(&fs, "/d", "REPORT.TXT").await.as_deref(),
        Some("Report.txt")
    );
    assert_eq!(find(&fs, "/d", "notes").await.as_deref(), Some("notes"));
    assert_eq!(find(&fs, "/d", "Notes").await, None, "ambiguous");
    assert_eq!(find(&fs, "/d", "other").await, None);
    // Windows forms of names Windows cannot show.
    touch(&fs, "/d/a:b").await;
    assert_eq!(find(&fs, "/d", "A\u{F03A}B").await.as_deref(), Some("a:b"));
}

#[tokio::test]
async fn the_index_follows_creates_removes_and_renames() {
    let fs = RamFs::new(1 << 20);
    touch(&fs, "/One").await;
    assert_eq!(find(&fs, "/", "one").await.as_deref(), Some("One"));

    fs.rename(&path("/One"), &path("/Two"), false)
        .await
        .unwrap();
    assert_eq!(find(&fs, "/", "one").await, None);
    assert_eq!(find(&fs, "/", "TWO").await.as_deref(), Some("Two"));

    fs.mkdir(&path("/sub")).await.unwrap();
    fs.rename(&path("/Two"), &path("/sub/Three"), false)
        .await
        .unwrap();
    assert_eq!(find(&fs, "/", "two").await, None);
    assert_eq!(find(&fs, "/sub", "three").await.as_deref(), Some("Three"));

    touch(&fs, "/sub/x").await;
    fs.rename(&path("/sub/x"), &path("/sub/Three"), true)
        .await
        .unwrap();
    assert_eq!(find(&fs, "/sub", "X").await, None);
    assert_eq!(find(&fs, "/sub", "three").await.as_deref(), Some("Three"));

    fs.remove_file(&path("/sub/Three")).await.unwrap();
    assert_eq!(find(&fs, "/sub", "three").await, None);
    fs.remove_dir(&path("/sub")).await.unwrap();
    assert_eq!(find(&fs, "/", "SUB").await, None);
}

#[tokio::test]
async fn a_name_with_no_remote_form_and_a_missing_directory_are_errors() {
    let fs = RamFs::new(1 << 20);
    touch(&fs, "/f").await;
    assert_eq!(
        fs.find_name(&RemotePath::root(), "..").await,
        Ok(Err(NameError::DotName))
    );
    assert_eq!(
        fs.find_name(&path("/none"), "x").await,
        Err(FsError::NotFound)
    );
    assert!(fs.find_name(&path("/f"), "x").await.is_err(), "a file");
}

#[tokio::test]
async fn a_folder_of_100_000_names_is_found_in_without_listing() {
    let fs = RamFs::new(1 << 30);
    let started = std::time::Instant::now();
    for index in 0..100_000 {
        let name = format!("File-{index:06}.TXT");
        assert_eq!(fs.find_name(&RemotePath::root(), &name).await, Ok(Ok(None)));
        touch(&fs, &format!("/{name}")).await;
    }
    // Quadratic would be about 5 * 10^9 name comparisons, minutes even in release.
    let took = started.elapsed();
    println!("100,000 creates with a lookup each: {took:?}");
    assert!(took < std::time::Duration::from_secs(20), "took {took:?}");
    assert_eq!(
        find(&fs, "/", "file-099999.txt").await.as_deref(),
        Some("File-099999.TXT")
    );
}

#[derive(Debug, Clone)]
enum Step {
    Create(String),
    Remove(String),
    Rename(String, String, bool),
}

fn name() -> impl Strategy<Value = String> {
    // Few letters, so names clash by case often; plus the characters Windows cannot show.
    prop::sample::select(vec![
        "a",
        "A",
        "b",
        "B",
        "ab",
        "Ab",
        "aB",
        "AB",
        "a:",
        "a\u{F03A}",
        "a.",
        "a\u{F02E}",
    ])
    .prop_map(str::to_owned)
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        name().prop_map(Step::Create),
        name().prop_map(Step::Remove),
        (name(), name(), any::<bool>())
            .prop_map(|(from, to, replace)| Step::Rename(from, to, replace)),
    ]
}

proptest! {
    #[test]
    fn find_name_agrees_with_a_listing(
        steps in prop::collection::vec(step(), 1..40),
        wanted in prop::collection::vec(name(), 8),
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        runtime.block_on(async {
            let fs = RamFs::new(1 << 20);
            for step in steps {
                // Failures (missing, existing) are part of the sequence.
                match step {
                    Step::Create(name) => {
                        let opened = fs
                            .open(&path(&format!("/{name}")), OpenMode::write(Disposition::OpenOrCreate))
                            .await;
                        if let Ok(handle) = opened {
                            fs.close(handle).await.unwrap();
                        }
                    }
                    Step::Remove(name) => {
                        let _ = fs.remove_file(&path(&format!("/{name}"))).await;
                    }
                    Step::Rename(from, to, replace) => {
                        let _ = fs
                            .rename(&path(&format!("/{from}")), &path(&format!("/{to}")), replace)
                            .await;
                    }
                }
                let listing = fs.read_dir(&RemotePath::root()).await.unwrap();
                let names: Vec<&str> = listing.iter().map(|entry| entry.name.as_str()).collect();
                for windows_name in wanted.iter().map(|name| drivemount_vfs::remote_to_windows(name)) {
                    let expected = match resolve_name(&windows_name, names.iter().copied()) {
                        Ok(Resolved::Exact(name) | Resolved::CaseInsensitive(name)) => {
                            Ok(Some(name.to_owned()))
                        }
                        Ok(Resolved::Ambiguous | Resolved::NotFound) => Ok(None),
                        Err(error) => Err(error),
                    };
                    let found = fs.find_name(&RemotePath::root(), &windows_name).await.unwrap();
                    prop_assert_eq!(found, expected, "{} in {:?}", windows_name, names);
                }
            }
            Ok(())
        })?;
    }
}
