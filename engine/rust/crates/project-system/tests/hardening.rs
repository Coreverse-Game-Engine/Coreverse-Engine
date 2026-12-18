//! Hostile and damaged input: the readers never panic, and what they accept can be written and read back.
//!
//! A small deterministic mutator (no external fuzzer) damages valid files in many ways: flipped and inserted bytes,
//! cut-out ranges, truncation, repeated chunks, a byte order mark in front, random text. Every result must be an
//! `Ok` or an `Err`, never a panic; and an `Ok` must survive a write and a read.

use camino::Utf8Path;
use ccore::Version;
use project_system::{
    BuildConfig, Platform, ProjectManifest, ProjectSettings, RecentProjects, UserSettings,
    manifest_from_str, manifest_to_string, recents_from_str, recents_to_string, settings_from_str,
    settings_to_string, user_settings_from_str, user_settings_to_string,
};

const ROUNDS: usize = if cfg!(miri) { 12 } else { 4000 };

/// xorshift64*: enough randomness for damaging text, and the same on every machine.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// One random damage to `bytes`.
fn damage(rng: &mut Rng, bytes: &[u8]) -> Vec<u8> {
    const JUNK: &[&str] = &[
        "\"",
        "\\",
        "{",
        "}",
        "[",
        "]",
        ",",
        ":",
        "null",
        "true",
        "-1",
        "1e999",
        "\u{0}",
        "\u{feff}",
        "\u{202e}",
        "\r\n",
        "\u{1f600}",
        "../",
        "00000000-0000-0000-0000-000000000000",
    ];
    let mut out = bytes.to_vec();
    match rng.below(8) {
        0 if !out.is_empty() => {
            let i = rng.below(out.len());
            out[i] ^= 1 << rng.below(8);
        }
        1 => {
            let i = rng.below(out.len() + 1);
            let junk = JUNK[rng.below(JUNK.len())];
            out.splice(i..i, junk.bytes());
        }
        2 if !out.is_empty() => {
            let i = rng.below(out.len());
            let j = (i + rng.below(out.len() - i + 1)).min(out.len());
            out.drain(i..j);
        }
        3 => out.truncate(rng.below(out.len() + 1)),
        4 if !out.is_empty() => {
            let i = rng.below(out.len());
            let j = (i + rng.below(32)).min(out.len());
            let chunk = out[i..j].to_vec();
            out.splice(i..i, chunk);
        }
        5 => {
            let mut with_bom = "\u{feff}".as_bytes().to_vec();
            with_bom.extend_from_slice(&out);
            out = with_bom;
        }
        6 => {
            let n = rng.below(40);
            out = (0..n).map(|_| (rng.next() & 0xff) as u8).collect();
        }
        _ => {
            // Several small damages at once.
            for _ in 0..1 + rng.below(4) {
                out = damage(rng, &out);
            }
        }
    }
    out
}

fn mutations(seed: u64, valid: &str) -> impl Iterator<Item = String> + '_ {
    let mut rng = Rng(seed);
    (0..ROUNDS)
        .map(move |_| String::from_utf8_lossy(&damage(&mut rng, valid.as_bytes())).into_owned())
}

fn origin() -> &'static Utf8Path {
    Utf8Path::new("hostile")
}

#[test]
fn manifests_never_panic_and_what_is_accepted_round_trips() {
    let valid = manifest_to_string(
        &ProjectManifest::new("My Game", Version::new(0, 1, 0))
            .unwrap()
            .with_description("line one\nline two")
            .unwrap()
            .with_author("Ada")
            .unwrap()
            .with_created_at("2026-12-12T09:30:00Z")
            .unwrap(),
    )
    .unwrap();
    let mut accepted = 0;
    for text in mutations(0xC0FFEE, &valid) {
        if let Ok(read) = manifest_from_str(&text, origin()) {
            accepted += 1;
            let again = manifest_to_string(&read.manifest).unwrap();
            let back = manifest_from_str(&again, origin()).unwrap();
            assert_eq!(back.manifest, read.manifest, "{text:?}");
        }
    }
    // The mutator is not so violent that it never leaves a valid file.
    assert!(cfg!(miri) || accepted > 0);
}

#[test]
fn settings_never_panic_and_what_is_accepted_round_trips() {
    let valid = settings_to_string(&ProjectSettings {
        startup_scene: Some("Scenes/Main.scene".into()),
        default_platform: Some(Platform::Linux),
        packages: vec!["core-ui".into(), "physics".into()],
    })
    .unwrap();
    for text in mutations(0xBADC0DE, &valid) {
        if let Ok(read) = settings_from_str(&text, origin()) {
            let again = settings_to_string(&read.settings).unwrap();
            assert_eq!(
                settings_from_str(&again, origin()).unwrap().settings,
                read.settings,
                "{text:?}"
            );
        }
    }
}

#[test]
fn user_settings_never_panic_and_what_is_accepted_round_trips() {
    let valid = user_settings_to_string(&UserSettings {
        startup_scene: Some("Scenes/Sandbox.scene".into()),
        default_platform: Some(Platform::MacOS),
    })
    .unwrap();
    for text in mutations(0xFEED, &valid) {
        if let Ok(read) = user_settings_from_str(&text, origin()) {
            let again = user_settings_to_string(&read.settings).unwrap();
            assert_eq!(
                user_settings_from_str(&again, origin()).unwrap().settings,
                read.settings,
                "{text:?}"
            );
        }
    }
}

#[test]
fn build_configs_never_panic_and_what_is_accepted_round_trips() {
    let mut config = BuildConfig::defaults_for(Platform::Windows);
    config.output_name = Some("My Game".into());
    let valid = config.to_toml_string().unwrap();
    for text in mutations(0xD15EA5E, &valid) {
        if let Ok(read) = BuildConfig::from_toml_str(&text, origin()) {
            let again = read.to_toml_string().unwrap();
            assert_eq!(
                BuildConfig::from_toml_str(&again, origin()).unwrap(),
                read,
                "{text:?}"
            );
        }
    }
}

#[test]
fn recent_projects_never_panic_and_what_is_accepted_round_trips() {
    let valid = r#"{
  "format_version": 1,
  "projects": [
    { "id": "67e55044-10b1-426f-9247-bb680e5fe0c8", "name": "My Game", "path": "/g/My Game", "last_opened": "2026-12-12T09:30:00Z" },
    { "id": "11111111-1111-4111-8111-111111111111", "name": "Other", "path": "/g/Other", "last_opened": "" }
  ]
}"#;
    let mut base = recents_from_str(valid, origin()).unwrap();
    assert_eq!(base.recents.len(), 2);
    assert!(base.warnings.is_empty());
    base.recents = base.recents.with_max(5);
    assert!(recents_to_string(&base.recents).is_ok());
    for text in mutations(0xABCDEF, valid) {
        if let Ok(read) = recents_from_str(&text, origin()) {
            let again = recents_to_string(&read.recents).unwrap();
            let back = recents_from_str(&again, origin()).unwrap();
            assert_eq!(back.recents.entries(), read.recents.entries(), "{text:?}");
        }
    }
}

#[test]
fn a_gigantic_or_deep_file_is_refused_not_built() {
    let deep = format!(
        "{{\"format_version\": 1, \"x\": {}{}}}",
        "[".repeat(100_000),
        "]".repeat(100_000)
    );
    assert!(manifest_from_str(&deep, origin()).is_err());
    assert!(settings_from_str(&deep, origin()).is_err());
    assert!(recents_from_str(&deep, origin()).is_err());

    let many = format!(
        "{{\"format_version\": 1, \"projects\": [{}]}}",
        vec!["{\"id\": 1}"; 5000].join(",")
    );
    assert!(recents_from_str(&many, origin()).is_err());
}

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn the_data_types_can_cross_threads() {
    assert_send_sync::<project_system::Project>();
    assert_send_sync::<ProjectManifest>();
    assert_send_sync::<ProjectSettings>();
    assert_send_sync::<UserSettings>();
    assert_send_sync::<BuildConfig>();
    assert_send_sync::<RecentProjects>();
    assert_send_sync::<project_system::OpenReport>();
    assert_send_sync::<project_system::OpenOptions>();
    assert_send_sync::<project_system::CreateOptions>();
    assert_send_sync::<project_system::ProjectError>();
    fn assert_send<T: Send>() {}
    assert_send::<project_system::ProjectManager>();
}
