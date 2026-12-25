//! The events of the project manager on an event bus (feature `events`).
#![cfg(feature = "events")]

use std::sync::{Arc, Mutex};

use camino::Utf8Path;
use ccore::Version;
use event::EventBus;
use fs::{FileSystem, MemoryFileSystem};
use project_system::{
    BuildConfig, BuildConfigSaved, CreateOptions, ManifestSaved, OpenOptions, Platform,
    ProjectClosed, ProjectCreated, ProjectManager, ProjectOpened, ProjectSettings,
    RecentProjectsChanged, SettingsSaved, UserSettings, UserSettingsSaved,
};

const V010: Version = Version::new(0, 1, 0);

/// A fixed time, so that no test reads the clock.
fn clock() -> String {
    "2026-12-12T09:30:00Z".to_owned()
}

fn new_manager(fs: Arc<dyn FileSystem>) -> ProjectManager {
    ProjectManager::new(fs).with_clock(clock)
}

fn options(name: &str) -> CreateOptions {
    CreateOptions::new(name)
        .with_engine_version(V010)
        .with_created_at("2026-12-12T09:30:00Z")
}

/// A manager whose events land in a list of short descriptions.
fn recording() -> (
    ProjectManager,
    Arc<Mutex<Vec<String>>>,
    Vec<event::Subscription>,
) {
    let bus = EventBus::new();
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut subscriptions = Vec::new();

    macro_rules! record {
        ($ty:ty, |$e:ident| $text:expr) => {{
            let log = Arc::clone(&log);
            subscriptions.push(bus.subscribe::<$ty, _>(move |$e| {
                log.lock().unwrap().push($text);
            }));
        }};
    }
    record!(ProjectCreated, |e| format!("created {}", e.name));
    record!(ProjectOpened, |e| format!("opened {}", e.name));
    record!(ProjectClosed, |e| format!("closed {}", e.name));
    record!(ManifestSaved, |_e| "manifest".to_owned());
    record!(SettingsSaved, |_e| "settings".to_owned());
    record!(UserSettingsSaved, |_e| "user".to_owned());
    record!(BuildConfigSaved, |e| format!("build {}", e.platform));
    record!(RecentProjectsChanged, |_e| "recents".to_owned());

    let fs: Arc<dyn FileSystem> = Arc::new(MemoryFileSystem::new());
    (
        ProjectManager::new(fs).with_event_bus(bus),
        log,
        subscriptions,
    )
}

fn take(log: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    std::mem::take(&mut *log.lock().unwrap())
}

#[test]
fn create_and_open_publish_in_the_documented_order() {
    let (mut manager, log, _subscriptions) = recording();

    manager.create(Utf8Path::new("g"), &options("A")).unwrap();
    assert_eq!(take(&log), ["created A", "opened A", "recents"]);

    manager.create(Utf8Path::new("g"), &options("B")).unwrap();
    assert_eq!(take(&log), ["closed A", "created B", "opened B", "recents"]);

    manager
        .open(
            Utf8Path::new("g/A"),
            &OpenOptions::default().with_engine_version(V010),
        )
        .unwrap();
    assert_eq!(take(&log), ["closed B", "opened A", "recents"]);

    manager.close().unwrap();
    assert_eq!(take(&log), ["closed A"]);
    assert!(manager.close().is_none());
    assert!(take(&log).is_empty());
}

#[test]
fn a_failed_operation_publishes_nothing() {
    let (mut manager, log, _subscriptions) = recording();
    manager.create(Utf8Path::new("g"), &options("A")).unwrap();
    take(&log);

    assert!(
        manager
            .open(Utf8Path::new("g/missing"), &OpenOptions::default())
            .is_err()
    );
    assert!(manager.create(Utf8Path::new("g"), &options("A")).is_err());
    assert!(
        manager
            .save_settings(&ProjectSettings {
                startup_scene: Some("../up".into()),
                ..ProjectSettings::default()
            })
            .is_err()
    );
    assert!(take(&log).is_empty());
}

#[test]
fn every_save_says_what_it_saved() {
    let (mut manager, log, _subscriptions) = recording();
    manager.create(Utf8Path::new("g"), &options("A")).unwrap();
    take(&log);

    manager.save_manifest().unwrap();
    manager.save_settings(&ProjectSettings::default()).unwrap();
    manager
        .save_user_settings(&UserSettings::default())
        .unwrap();
    manager
        .save_build_config(&BuildConfig::defaults_for(Platform::MacOS))
        .unwrap();
    assert_eq!(take(&log), ["manifest", "settings", "user", "build macOS"]);
}

#[test]
fn the_recents_changes_are_announced() {
    let (mut manager, log, _subscriptions) = recording();
    let id = manager
        .create(Utf8Path::new("g"), &options("A"))
        .unwrap()
        .project
        .manifest()
        .id();
    take(&log);

    assert!(manager.forget_recent(id).unwrap());
    assert!(
        !manager.forget_recent(id).unwrap(),
        "nothing changed, nothing published"
    );
    manager.clear_recents().unwrap();
    assert_eq!(take(&log), ["recents"]);
}

#[test]
fn the_events_carry_the_project() {
    let bus = EventBus::new();
    let seen = Arc::new(Mutex::new(None));
    let _subscription = {
        let seen = Arc::clone(&seen);
        bus.subscribe::<ProjectOpened, _>(move |e| *seen.lock().unwrap() = Some(e.clone()))
    };
    let fs: Arc<dyn FileSystem> = Arc::new(MemoryFileSystem::new());
    let mut manager = new_manager(fs).with_event_bus(bus);
    let id = manager
        .create(Utf8Path::new("g"), &options("A"))
        .unwrap()
        .project
        .manifest()
        .id();

    let event = seen.lock().unwrap().take().expect("an event");
    assert_eq!(event.project, id);
    assert_eq!(event.name, "A");
    assert_eq!(event.root_dir, "g/A");
}

#[test]
fn a_manager_without_a_bus_works_the_same() {
    let fs: Arc<dyn FileSystem> = Arc::new(MemoryFileSystem::new());
    let mut manager = new_manager(fs);
    manager.create(Utf8Path::new("g"), &options("A")).unwrap();
    assert_eq!(manager.current().unwrap().manifest().name(), "A");
}
