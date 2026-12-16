//! The lowering recognizes a primitive operation by what the front end resolved a callee to,
//! never by the spelling of its name. A function of a program that is spelled like a core
//! intrinsic, or a trait of a program that is spelled like a core operator trait, is an
//! ordinary item.

mod common;

use ::common::compilation::Target;
use common::{find_func, with_source};
use fe_gpu::gir::Val;
use fe_gpu::interp::run;
use fe_gpu::lower::lower_function;

/// A body-less extern of a user module with the name of a core arithmetic intrinsic. Core's
/// `__add_u32` is wrapping addition; this one is not, and has no meaning the lowering knows.
#[test]
fn user_extern_named_like_an_intrinsic_is_not_arithmetic() {
    let source = r#"
extern {
    fn __add_u32(_ a: u32, _ b: u32) -> u32
}

pub fn main() -> u32 {
    unsafe { __add_u32(1, 2) }
}
"#;
    with_source("namesake_extern.fe", source, Target::Gpu, |db, top_mod| {
        let main = find_func(db, top_mod, "main").expect("main");
        match lower_function(db, main) {
            Ok(lowered) => {
                let text = fe_gpu::wgsl::print_module(&lowered.module).unwrap_or_default();
                panic!("the extern was lowered as an operation:\n{text}");
            }
            Err(e) => {
                let message = e.to_string();
                println!("NAMESAKE_EXTERN {message}");
                assert!(message.contains("`__add_u32`"), "{message}");
                assert!(message.contains("unsupported extern"), "{message}");
            }
        }
    });
}

/// A trait of a program named `Add`, with a method named `add`, is not `core::ops::Add`: a call
/// of its method is a call of the program's own function, which returns a constant here. The
/// sum of the two wrapped values would be 3.
#[test]
fn user_trait_named_add_is_not_the_operator() {
    let source = r#"
struct Wrapped {
    value: u32,
}

trait Add {
    fn add(own self, _ other: own Wrapped) -> u32
}

impl Add for Wrapped {
    fn add(own self, _ other: own Wrapped) -> u32 {
        77
    }
}

pub fn main() -> u32 {
    let x = Wrapped { value: 1 }
    let y = Wrapped { value: 2 }
    x.add(y)
}
"#;
    with_source("namesake_trait.fe", source, Target::Gpu, |db, top_mod| {
        let main = find_func(db, top_mod, "main").expect("main");
        match lower_function(db, main) {
            Ok(lowered) => {
                let out = run(&lowered.module, lowered.root, vec![]).expect("run");
                println!("NAMESAKE_TRAIT returned {:?}", out.ret);
                assert_eq!(out.ret, Some(Val::U32(77)));
            }
            Err(e) => {
                let message = e.to_string();
                println!("NAMESAKE_TRAIT refused: {message}");
                assert!(!message.contains("Add"), "{message}");
            }
        }
    });
}

/// A method of a core operator trait is an ordinary call. The lowering follows it into the
/// body of core's implementation, which calls the numeric extern that the front end resolves,
/// so the operation is still lowered as the primitive operation.
#[test]
fn core_operator_method_is_lowered_through_its_implementation() {
    let source = r#"
use core::ops::Add

pub fn main() -> u32 {
    let a: u32 = 40
    let b: u32 = 2
    a.add(b)
}
"#;
    with_source(
        "core_operator_method.fe",
        source,
        Target::Gpu,
        |db, top_mod| {
            let main = find_func(db, top_mod, "main").expect("main");
            let lowered = lower_function(db, main).unwrap_or_else(|e| panic!("{e}"));
            let out = run(&lowered.module, lowered.root, vec![]).expect("run");
            assert_eq!(out.ret, Some(Val::U32(42)));
        },
    );
}
