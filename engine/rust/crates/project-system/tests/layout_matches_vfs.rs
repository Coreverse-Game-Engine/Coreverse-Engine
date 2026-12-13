//! The folder names of `project-system` and the root registry of `vfs` must say the same thing.
//!
//! Both are written by hand (`vfs` cannot depend on this crate and this crate does not need `vfs`), so this test
//! is what keeps them from drifting apart.

use project_system::{ROOT_LAYOUT, RootLayout};
use root::Root;

#[test]
fn every_root_has_the_same_folder_in_the_vfs_registry() {
    let descriptors: Vec<&vfs::RootDescriptor> = inventory::iter::<vfs::RootDescriptor>().collect();

    let mut id = 0;
    while let Some(root) = Root::from_u8(id) {
        let layout = RootLayout::of(root);
        let descriptor = descriptors
            .iter()
            .find(|descriptor| descriptor.root == root)
            .unwrap_or_else(|| panic!("`vfs` has no descriptor for {root:?}"));
        assert_eq!(
            descriptor.dev_path, layout.dir_name,
            "{root:?}: the folder of `vfs` and of `project-system` differ"
        );
        id += 1;
    }
    assert_eq!(usize::from(id), ROOT_LAYOUT.len());
}

#[test]
fn folders_that_are_not_packed_in_release_are_the_generated_ones_or_loose_settings() {
    // `Mods` and `Config` are loose in a release build (they change after shipping) but are still part of the
    // project in version control; only the generated folders are untracked.
    for descriptor in inventory::iter::<vfs::RootDescriptor>() {
        let layout = RootLayout::of(descriptor.root);
        if layout.tracked {
            continue;
        }
        assert!(
            !descriptor.packed,
            "{:?} is not tracked but is packed into the archive",
            descriptor.root
        );
    }
}
