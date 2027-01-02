//! Root byte and path string as a C++ caller would hand them to the FFI.
#![no_main]

use std::ffi::CString;
use std::sync::Once;

use ffi::vfs::{ffi_vfs_exists, ffi_vfs_init};
use libfuzzer_sys::fuzz_target;

static INIT: Once = Once::new();

fuzz_target!(|input: (u8, Vec<u8>)| {
    // The VFS can be initialised once per process; an empty directory is enough to resolve paths.
    INIT.call_once(|| {
        let dir = std::env::temp_dir().join(format!("cv-fuzz-vfs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temporary project directory");
        let root = CString::new(dir.to_str().expect("UTF-8 temporary directory")).expect("no NUL");
        // SAFETY: `root` is a valid C string for the duration of the call.
        assert!(unsafe { ffi_vfs_init(root.as_ptr(), std::ptr::null(), 0) });
    });

    let (root, mut path) = input;
    path.retain(|&byte| byte != 0);
    let path = CString::new(path).expect("NUL bytes were removed");
    let mut exists = false;
    // SAFETY: `path` is a valid C string and `exists` a valid out pointer.
    let _ = unsafe { ffi_vfs_exists(root, path.as_ptr(), &raw mut exists) };
});
