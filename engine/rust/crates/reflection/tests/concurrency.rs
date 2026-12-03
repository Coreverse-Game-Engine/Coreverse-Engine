//! R8 tests: the caches that are shared between threads (descriptions of generic types, interned keys) and a
//! registry that is read from several threads. The work is scaled down under Miri
//! (`cargo +nightly miri test -p reflection --test concurrency`).

use std::collections::HashMap;
use std::sync::Arc;
use std::thread;

use reflection::{Reflect, TypeInfo, TypeKey, TypeRegistry, Typed};

const THREADS: usize = if cfg!(miri) { 3 } else { 8 };
const ROUNDS: usize = if cfg!(miri) { 4 } else { 200 };

#[derive(Reflect)]
#[reflect(name = "t::Cell")]
struct Cell<T> {
    value: T,
}

#[derive(Reflect)]
#[reflect(name = "t::Plain")]
struct Plain {
    cells: Vec<Cell<u32>>,
    label: String,
}

fn infos() -> [&'static TypeInfo; 4] {
    [
        <Vec<u8>>::static_type_info(),
        <Vec<Cell<u32>>>::static_type_info(),
        <HashMap<String, Cell<f32>>>::static_type_info(),
        <Cell<(u8, u8)>>::static_type_info(),
    ]
}

#[test]
fn generic_descriptions_are_built_once_whatever_thread_asks_first() {
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            thread::spawn(|| {
                let mut last = infos();
                for _ in 0..ROUNDS {
                    let now = infos();
                    for (a, b) in last.iter().zip(&now) {
                        assert!(std::ptr::eq(*a, *b));
                    }
                    last = now;
                }
                last
            })
        })
        .collect();
    let mine = infos();
    for handle in handles {
        let theirs = handle.join().unwrap();
        for (a, b) in mine.iter().zip(&theirs) {
            assert!(std::ptr::eq(*a, *b));
        }
    }
    assert_eq!(mine[1].path(), "Vec<t::Cell<u32>>");
}

#[test]
fn interned_keys_share_one_string_across_threads() {
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            thread::spawn(|| {
                (0..ROUNDS)
                    .map(|n| TypeKey::from_owned(&format!("t::Interned{}", n % 5)).path())
                    .collect::<Vec<&'static str>>()
            })
        })
        .collect();
    let results: Vec<Vec<&'static str>> =
        handles.into_iter().map(|h| h.join().unwrap()).collect();
    for round in 0..ROUNDS {
        let first = results[0][round];
        assert_eq!(first, format!("t::Interned{}", round % 5));
        for other in &results {
            // The same text gives the same allocation, not just an equal string.
            assert_eq!(other[round].as_ptr(), first.as_ptr());
        }
    }
}

#[test]
fn a_registry_can_be_read_from_several_threads() {
    let mut registry = TypeRegistry::new();
    registry.register::<Plain>().unwrap();
    let registry = Arc::new(registry);
    let expected = registry.len();
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let registry = Arc::clone(&registry);
            thread::spawn(move || {
                for _ in 0..ROUNDS {
                    assert!(registry.get_by_path("t::Plain").is_some());
                    assert!(registry.get_by_type::<Cell<u32>>().is_some());
                    assert!(registry.validate().is_empty());
                    assert_eq!(registry.len(), expected);
                }
                registry.to_json().len()
            })
        })
        .collect();
    let sizes: Vec<usize> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert!(sizes.iter().all(|size| *size == sizes[0]));
}
