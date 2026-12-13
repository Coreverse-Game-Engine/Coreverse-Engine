//! The platforms a project builds for (P5).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::ProjectError;

/// A build target platform. `Build/` has one folder per platform, named by [`Platform::dir_name`] (with the usual
/// casing: `macOS`, `iOS`).
///
/// In `Build.toml` the platform is written as its variant name (`MacOS`, `IOS`, as `project-generator` always
/// did); the folder spellings `macOS` and `iOS` are accepted when reading.
///
/// ```
/// use project_system::Platform;
///
/// assert_eq!(Platform::MacOS.dir_name(), "macOS");
/// assert_eq!("ios".parse::<Platform>().unwrap(), Platform::IOS);
/// assert_eq!(Platform::Linux.to_string(), "Linux");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Platform {
    /// Windows.
    Windows,
    /// Linux.
    Linux,
    /// macOS.
    #[serde(alias = "macOS")]
    MacOS,
    /// Android.
    Android,
    /// iOS.
    #[serde(alias = "iOS")]
    IOS,
}

impl Platform {
    /// Every platform, in the order projects list them.
    pub const ALL: [Platform; 5] = [
        Platform::Windows,
        Platform::Linux,
        Platform::MacOS,
        Platform::Android,
        Platform::IOS,
    ];

    /// The folder under `Build/`.
    pub const fn dir_name(self) -> &'static str {
        match self {
            Platform::Windows => "Windows",
            Platform::Linux => "Linux",
            Platform::MacOS => "macOS",
            Platform::Android => "Android",
            Platform::IOS => "iOS",
        }
    }

    /// A reasonable starting target triple for a `Build.toml`; meant to be edited per project (MSVC or GNU, which
    /// Apple silicon or Android ABI).
    pub const fn default_target_triple(self) -> &'static str {
        match self {
            Platform::Windows => "x86_64-pc-windows-msvc",
            Platform::Linux => "x86_64-unknown-linux-gnu",
            Platform::MacOS => "aarch64-apple-darwin",
            Platform::Android => "aarch64-linux-android",
            Platform::IOS => "aarch64-apple-ios",
        }
    }

    /// The platform this program was built for, if it is one of the five (`None` on other systems).
    pub const fn host() -> Option<Platform> {
        if cfg!(target_os = "windows") {
            Some(Platform::Windows)
        } else if cfg!(target_os = "macos") {
            Some(Platform::MacOS)
        } else if cfg!(target_os = "android") {
            Some(Platform::Android)
        } else if cfg!(target_os = "ios") {
            Some(Platform::IOS)
        } else if cfg!(target_os = "linux") {
            Some(Platform::Linux)
        } else {
            None
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.dir_name())
    }
}

impl FromStr for Platform {
    type Err = ProjectError;

    /// Reads a platform by its folder name, without regard to case (`windows`, `macOS`, `macos`, `iOS`, ...).
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        Platform::ALL
            .into_iter()
            .find(|platform| platform.dir_name().eq_ignore_ascii_case(text))
            .ok_or_else(|| {
                ProjectError::field(
                    "platform",
                    format!(
                        "`{text}` is not a platform (one of Windows, Linux, macOS, Android, iOS)"
                    ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_platform_has_a_plain_unique_folder_and_a_triple() {
        for (i, a) in Platform::ALL.iter().enumerate() {
            assert!(!a.dir_name().is_empty() && !a.dir_name().contains(['/', '\\', '.']));
            assert!(!a.default_target_triple().is_empty());
            for b in &Platform::ALL[i + 1..] {
                assert!(!a.dir_name().eq_ignore_ascii_case(b.dir_name()));
                assert_ne!(a.default_target_triple(), b.default_target_triple());
            }
        }
    }

    #[test]
    fn parses_what_it_prints_in_any_case() {
        for platform in Platform::ALL {
            assert_eq!(platform.to_string().parse::<Platform>().unwrap(), platform);
            let lower = platform.dir_name().to_lowercase();
            assert_eq!(lower.parse::<Platform>().unwrap(), platform);
            let upper = platform.dir_name().to_uppercase();
            assert_eq!(format!(" {upper} ").parse::<Platform>().unwrap(), platform);
        }
        for bad in ["", "win", "MacOSX", "ios14", "Linux/"] {
            assert!(bad.parse::<Platform>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_host_is_known_on_the_systems_the_tests_run_on() {
        if cfg!(any(
            target_os = "windows",
            target_os = "linux",
            target_os = "macos"
        )) {
            assert!(Platform::host().is_some());
        }
    }
}
