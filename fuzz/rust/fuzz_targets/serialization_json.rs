//! The JSON reader, which scene and asset files go through.
#![no_main]

use libfuzzer_sys::fuzz_target;
use serialization::json::{JsonOptions, from_str};

fuzz_target!(|text: &str| {
    let _ = from_str(text, &JsonOptions::default());
});
