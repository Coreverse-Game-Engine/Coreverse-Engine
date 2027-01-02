//! The TOML documents of a project. The first byte picks the parser, the rest is the text.
#![no_main]

use camino::Utf8Path;
use libfuzzer_sys::fuzz_target;
use project_system::{BuildConfig, manifest_from_str, recents_from_str, settings_from_str, user_settings_from_str};

fuzz_target!(|data: &[u8]| {
    let Some((&selector, rest)) = data.split_first() else {
        return;
    };
    let Ok(text) = std::str::from_utf8(rest) else {
        return;
    };
    let origin = Utf8Path::new("fuzz.toml");
    // Errors are expected; a panic, a hang or running out of memory is the finding.
    match selector % 5 {
        0 => drop(manifest_from_str(text, origin)),
        1 => drop(settings_from_str(text, origin)),
        2 => drop(user_settings_from_str(text, origin)),
        3 => drop(recents_from_str(text, origin)),
        _ => drop(BuildConfig::from_toml_str(text, origin)),
    }
});
