//! R6 tests: `Arc`, `Cow`, paths, recursive types and nested generics.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;

use reflection::{
    GetPath, Reflect, ReflectKind, ReflectMut, ReflectRef, ReflectVisitor, TypeRegistry, Typed,
    VisitControl, VisitNode, visit,
};

#[derive(Reflect, Debug, PartialEq, Clone, Default)]
struct Tree {
    value: u32,
    children: Vec<Tree>,
    next: Option<Box<Tree>>,
}

#[derive(Reflect, Debug, PartialEq, Clone)]
enum Expr {
    Num(f64),
    Add(Box<Expr>, Box<Expr>),
    Neg(Box<Expr>),
}

#[derive(Reflect, Debug, PartialEq, Clone)]
struct Pair<A, B> {
    first: A,
    second: B,
}

#[derive(Reflect, Debug, PartialEq, Clone)]
struct Forest {
    trees: BTreeMap<String, Tree>,
}

#[derive(Reflect, Debug, PartialEq, Clone, Default)]
#[reflect(Default)]
struct Shared {
    data: Arc<Vec<u32>>,
    name: Cow<'static, str>,
    file: PathBuf,
}

fn chain(depth: u32) -> Tree {
    let mut tree = Tree::default();
    for value in 1..depth {
        tree = Tree {
            value,
            children: Vec::new(),
            next: Some(Box::new(tree)),
        };
    }
    tree
}

fn leaf(value: u32) -> Tree {
    Tree {
        value,
        children: Vec::new(),
        next: None,
    }
}

// ---- Arc ----

#[test]
fn an_arc_is_a_tuple_struct_around_its_value() {
    let arc = Arc::new(5_u32);
    assert_eq!(<Arc<u32>>::static_type_info().path(), "Arc<u32>");
    assert_eq!(arc.kind(), ReflectKind::TupleStruct);
    let ReflectRef::TupleStruct(view) = arc.reflect_ref() else {
        panic!("not a tuple struct");
    };
    assert_eq!(view.field_len(), 1);
    assert_eq!(view.field(0).unwrap().downcast_ref::<u32>(), Some(&5));
    assert!(view.field(1).is_none());
}

#[test]
fn a_unique_arc_is_writable_a_shared_one_is_not() {
    let mut unique = Arc::new(1_u32);
    if let ReflectMut::TupleStruct(view) = unique.reflect_mut() {
        *view.field_mut(0).unwrap().downcast_mut::<u32>().unwrap() = 9;
    }
    assert_eq!(*unique, 9);

    let other_owner = Arc::clone(&unique);
    if let ReflectMut::TupleStruct(view) = unique.reflect_mut() {
        assert!(view.field_mut(0).is_none());
    }
    assert_eq!(*other_owner, 9);
}

#[test]
fn replacing_an_arc_leaves_the_other_owners_alone() {
    let original = Arc::new(1_u32);
    let mut shared = Arc::clone(&original);
    shared.try_replace(&Arc::new(7_u32)).unwrap();
    assert_eq!(*shared, 7);
    assert_eq!(*original, 1);
    assert!(!Arc::ptr_eq(&shared, &original));
}

#[test]
fn an_arc_is_built_from_and_cloned_as_a_value() {
    let arc = Arc::new(vec![1_u32, 2, 3]);
    let snapshot = arc.clone_value().unwrap();
    let rebuilt = <Arc<Vec<u32>>>::from_reflect(&*snapshot).unwrap();
    assert_eq!(*rebuilt, vec![1, 2, 3]);
    assert!(!Arc::ptr_eq(&arc, &rebuilt));
}

// ---- Cow and paths ----

#[test]
fn a_cow_is_an_opaque_string_value() {
    let mut name: Cow<'static, str> = Cow::Borrowed("a");
    assert_eq!(<Cow<'static, str>>::static_type_info().path(), "Cow<str>");
    assert_eq!(name.kind(), ReflectKind::Opaque);
    name.try_replace(&Cow::<'static, str>::Owned("b".to_string()))
        .unwrap();
    assert_eq!(name, "b");
    // a `String` is another type
    assert!(name.try_replace(&"c".to_string()).is_err());
}

#[test]
fn a_path_buf_is_an_opaque_value() {
    let path = PathBuf::from("assets/model.mesh");
    assert_eq!(PathBuf::static_type_info().path(), "PathBuf");
    assert_eq!(path.kind(), ReflectKind::Opaque);
    let snapshot = path.clone_value().unwrap();
    assert_eq!(PathBuf::from_reflect(&*snapshot), Some(path));
}

#[test]
fn arc_cow_and_path_work_as_fields() {
    let shared = Shared {
        data: Arc::new(vec![1, 2]),
        name: Cow::Borrowed("hero"),
        file: PathBuf::from("a/b"),
    };
    assert_eq!(
        shared.get_path::<Cow<'static, str>>("name").unwrap(),
        "hero"
    );
    assert_eq!(
        shared.get_path::<PathBuf>("file").unwrap(),
        &PathBuf::from("a/b")
    );
    assert_eq!(*shared.get_path::<u32>("data.0[1]").unwrap(), 2);

    let snapshot = shared.clone_value().unwrap();
    assert_eq!(Shared::from_reflect(&*snapshot), Some(shared));

    let registry = TypeRegistry::from_inventory().unwrap();
    let made = registry
        .create_default(Shared::static_type_info().path())
        .unwrap();
    assert_eq!(made.downcast_ref::<Shared>(), Some(&Shared::default()));
}

// ---- recursive types ----

#[test]
fn a_recursive_struct_builds_its_description_and_registers() {
    let info = Tree::static_type_info().as_struct().unwrap();
    assert!(info.field("children").is_some());
    assert!(info.field("next").is_some());

    let mut registry = TypeRegistry::new();
    registry.register::<Tree>().unwrap();
    assert!(registry.contains::<Vec<Tree>>());
    assert!(registry.contains::<Option<Box<Tree>>>());
    assert!(registry.contains::<Box<Tree>>());
}

#[test]
fn a_recursive_enum_builds_its_description_and_registers() {
    let info = Expr::static_type_info().as_enum().unwrap();
    assert!(info.variant("Add").is_some());
    let mut registry = TypeRegistry::new();
    registry.register::<Expr>().unwrap();
    assert!(registry.contains::<Box<Expr>>());
}

#[test]
fn a_deep_value_round_trips() {
    let tree = chain(100);
    let snapshot = tree.clone_value().unwrap();
    assert_eq!(Tree::from_reflect(&*snapshot), Some(tree.clone()));
    assert_eq!(*tree.get_path::<u32>("next.0.0.value").unwrap(), 98);
}

#[test]
fn a_deep_value_can_be_visited() {
    struct Deepest(usize);
    impl ReflectVisitor for Deepest {
        type Error = Infallible;
        fn enter(
            &mut self,
            node: &VisitNode<'_>,
            _value: &dyn Reflect,
        ) -> Result<VisitControl, Infallible> {
            self.0 = self.0.max(node.depth());
            Ok(VisitControl::Continue)
        }
    }
    let mut deepest = Deepest(0);
    visit(&chain(100), &mut deepest).unwrap();
    // every link adds three levels (the `Option`, the `Box` and the `Tree`): 99 links reach level 297
    assert!(deepest.0 >= 297, "{}", deepest.0);
}

#[test]
fn a_recursive_enum_round_trips() {
    let expr = Expr::Add(
        Box::new(Expr::Num(1.0)),
        Box::new(Expr::Neg(Box::new(Expr::Add(
            Box::new(Expr::Num(2.0)),
            Box::new(Expr::Num(3.0)),
        )))),
    );
    let snapshot = expr.clone_value().unwrap();
    assert_eq!(Expr::from_reflect(&*snapshot), Some(expr));
}

#[test]
fn a_map_of_recursive_values_round_trips() {
    let forest = Forest {
        trees: BTreeMap::from([
            ("a".to_string(), chain(5)),
            (
                "b".to_string(),
                Tree {
                    value: 1,
                    children: vec![leaf(2), leaf(3)],
                    next: None,
                },
            ),
        ]),
    };
    let snapshot = forest.clone_value().unwrap();
    assert_eq!(Forest::from_reflect(&*snapshot), Some(forest));
}

// ---- nested generics ----

#[test]
fn nested_generic_names_follow_the_arguments() {
    assert_eq!(
        <Option<Arc<u32>>>::static_type_info().path(),
        "Option<Arc<u32>>"
    );
    assert_eq!(
        <Vec<Option<Vec<Arc<String>>>>>::static_type_info().path(),
        "Vec<Option<Vec<Arc<String>>>>"
    );
    assert_eq!(
        <Pair<u8, String>>::static_type_info().path(),
        "edge_cases::Pair<u8,String>"
    );
    let nested = <Pair<Pair<u8, String>, Vec<u32>>>::static_type_info().path();
    assert_eq!(
        nested,
        "edge_cases::Pair<edge_cases::Pair<u8,String>,Vec<u32>>"
    );
}

#[test]
fn nested_generic_values_round_trip() {
    let value = Pair {
        first: Pair {
            first: 1_u8,
            second: "x".to_string(),
        },
        second: vec![Some(Arc::new(1_u32)), None, Some(Arc::new(3))],
    };
    let snapshot = value.clone_value().unwrap();
    let back = <Pair<Pair<u8, String>, Vec<Option<Arc<u32>>>>>::from_reflect(&*snapshot).unwrap();
    assert_eq!(back, value);
    assert_eq!(*value.get_path::<u8>("first.first").unwrap(), 1);
}

#[test]
fn tuples_and_arrays_of_generics_round_trip() {
    let tuple: (Option<Arc<u8>>, Vec<Cow<'static, str>>) = (
        Some(Arc::new(4)),
        vec![Cow::Borrowed("a"), Cow::Owned("b".to_string())],
    );
    let snapshot = tuple.clone_value().unwrap();
    assert_eq!(
        <(Option<Arc<u8>>, Vec<Cow<'static, str>>)>::from_reflect(&*snapshot),
        Some(tuple)
    );

    let array = [
        Pair {
            first: 1_u8,
            second: 2_u8,
        },
        Pair {
            first: 3,
            second: 4,
        },
        Pair {
            first: 5,
            second: 6,
        },
    ];
    let snapshot = array.clone_value().unwrap();
    assert_eq!(<[Pair<u8, u8>; 3]>::from_reflect(&*snapshot), Some(array));
}

#[test]
fn different_instantiations_are_different_types() {
    let a = <Pair<u8, u8>>::static_type_info();
    let b = <Pair<u8, u16>>::static_type_info();
    assert_ne!(a.path(), b.path());
    assert_ne!(a.std_type_id(), b.std_type_id());
    // asking twice gives the same description
    assert!(std::ptr::eq(a, <Pair<u8, u8>>::static_type_info()));
}
