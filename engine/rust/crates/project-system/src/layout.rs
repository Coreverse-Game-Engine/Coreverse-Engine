//! The folders of a project (P3): which folder each [`Root`] is, and which of them a project keeps in version
//! control.
//!
//! The names are the ones `project-generator` creates and `vfs` registers as `RootDescriptor::dev_path`;
//! `tests/layout_matches_vfs.rs` fails if this table and the registry of `vfs` drift apart.

use root::Root;

/// One folder of the project layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootLayout {
    /// The root.
    pub root: Root,
    /// The name of the folder, directly inside the project folder.
    pub dir_name: &'static str,
    /// Whether the project keeps the folder in version control. A folder that is *not* tracked (`Build`, `Cache`,
    /// `Logs`, `Temp`) holds generated files and is ignored by the `.gitignore` of a new project, so it is missing
    /// in a fresh clone; that is normal and not a warning.
    pub tracked: bool,
}

/// Every root with its folder, in the order of the numeric ids of the roots.
pub const ROOT_LAYOUT: [RootLayout; 9] = [
    RootLayout::new(Root::Assets, "Assets", true),
    RootLayout::new(Root::Build, "Build", false),
    RootLayout::new(Root::Cache, "Cache", false),
    RootLayout::new(Root::Config, "Config", true),
    RootLayout::new(Root::Logs, "Logs", false),
    RootLayout::new(Root::Mods, "Mods", true),
    RootLayout::new(Root::Packages, "Packages", true),
    RootLayout::new(Root::Source, "Source", true),
    RootLayout::new(Root::Temp, "Temp", false),
];

impl RootLayout {
    const fn new(root: Root, dir_name: &'static str, tracked: bool) -> Self {
        Self {
            root,
            dir_name,
            tracked,
        }
    }

    /// The layout of one root.
    pub const fn of(root: Root) -> &'static RootLayout {
        // An exhaustive `match` (no `_` arm): a new `Root` does not compile until it has a folder here.
        let index = match root {
            Root::Assets => 0,
            Root::Build => 1,
            Root::Cache => 2,
            Root::Config => 3,
            Root::Logs => 4,
            Root::Mods => 5,
            Root::Packages => 6,
            Root::Source => 7,
            Root::Temp => 8,
        };
        &ROOT_LAYOUT[index]
    }
}

/// The name of the folder of a root, for example `"Assets"`.
pub const fn root_dir_name(root: Root) -> &'static str {
    RootLayout::of(root).dir_name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_in_id_order_and_complete() {
        let mut ids = 0;
        while let Some(root) = Root::from_u8(ids) {
            assert_eq!(
                ROOT_LAYOUT[usize::from(ids)].root,
                root,
                "entry {ids} of ROOT_LAYOUT is not {root:?}"
            );
            assert_eq!(RootLayout::of(root).root, root);
            ids += 1;
        }
        assert_eq!(usize::from(ids), ROOT_LAYOUT.len());
    }

    #[test]
    fn folder_names_are_unique_and_plain() {
        for (i, a) in ROOT_LAYOUT.iter().enumerate() {
            assert!(!a.dir_name.is_empty() && !a.dir_name.contains(['/', '\\', '.']));
            for b in &ROOT_LAYOUT[i + 1..] {
                assert!(!a.dir_name.eq_ignore_ascii_case(b.dir_name));
            }
        }
    }

    #[test]
    fn generated_folders_are_not_tracked() {
        for root in [Root::Build, Root::Cache, Root::Logs, Root::Temp] {
            assert!(!RootLayout::of(root).tracked, "{root:?}");
        }
        for root in [
            Root::Assets,
            Root::Config,
            Root::Mods,
            Root::Packages,
            Root::Source,
        ] {
            assert!(RootLayout::of(root).tracked, "{root:?}");
        }
    }
}
