//! Type quotation, the marked list splice and `append`: which splices a
//! quotation admits, checked where the quotation is written.

use fe_hir::{
    analysis::{diagnostics::DiagnosticVoucher, ty::ty_check::check_func_body},
    hir_def::Func,
    test_db::{HirAnalysisTestDb, find_func, format_diagnostics},
};

const TYPE_HOLE: &str =
    "type quotation hole requires a `core::meta::Type` splice or a `Code<Ty>` splice";
const TYPE_LIST: &str = "type list splice requires a `Code<TyList>` splice";
const EXPR_LIST: &str = "expression list splice requires a `Code<Init>` splice";
const EXPR_HOLE: &str =
    "expression quotation hole requires `Code<Expr>` or a Boolean or integer splice";
const ARM_HOLE: &str = "match-arm quotation hole requires `Code<Arm>` splice";

fn format_body_diags<'db>(db: &'db HirAnalysisTestDb, func: Func<'db>) -> String {
    let vouchers: Vec<Box<dyn DiagnosticVoucher + 'db>> = check_func_body(db, func)
        .0
        .iter()
        .cloned()
        .map(|diag| Box::new(diag) as Box<dyn DiagnosticVoucher + 'db>)
        .collect();
    format_diagnostics(db, &vouchers)
}

fn diags_of(source: &str, names: &[&str]) -> Vec<(String, String)> {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("type_quote.fe".into(), source);
    let (module, _) = db.top_mod(file);
    names
        .iter()
        .map(|name| {
            (
                name.to_string(),
                format_body_diags(&db, find_func(&db, module, name)),
            )
        })
        .collect()
}

#[test]
fn a_type_fragment_and_a_list_are_checked_and_admitted() {
    let source = r#"
use core::meta::{Code, Expr, Init, Item, Ty, TyList, Type, append, empty}

const fn fragment(_ h: Type) -> Code<Ty> { quote type { (u8, ${h}) } }
const fn singleton(_ h: Type) -> Code<TyList> { quote type { ${h} } }
const fn pair(_ a: Type, _ b: Type) -> Code<TyList> { quote type { ${a}, ${b} } }
const fn nothing() -> Code<TyList> { quote type { } }
const fn listed(_ xs: Code<TyList>) -> Code<TyList> { quote type { u8, ${..xs}, bool } }
const fn joined(_ a: Code<TyList>, _ b: Code<TyList>) -> Code<TyList> { append(a, b) }
const fn nested_spread(_ xs: Code<TyList>) -> Code<Ty> { quote type { (u8, ${..xs}) } }
const fn nested(_ t: Code<Ty>) -> Code<Item> { quote { type S = (u8, ${t}) } }
const fn tuple_of(_ xs: Code<TyList>) -> Code<Item> { quote { type S = (${..xs}) } }
const fn args_of(_ xs: Code<TyList>) -> Code<Item> { quote { type S = Option<${..xs}> } }
const fn values(_ xs: Code<Init>) -> Code<Item> { quote { const fn f() -> u8 { (${..xs}).0 } } }
const fn calls(_ xs: Code<Init>) -> Code<Item> { quote { const fn f() -> u8 { g(${..xs}) } } }
const fn arm_lists(_ a: Code<core::meta::Arm>, _ b: Code<core::meta::Arm>) -> Code<core::meta::Arm> {
    append(a, b)
}
const fn item_lists(_ a: Code<Item>, _ b: Code<Item>) -> Code<Item> { append(a, b) }
const fn init_lists(_ a: Code<Init>, _ b: Code<Init>) -> Code<Init> { append(a, b) }
const fn empties() -> Code<Item> { append(empty<Item>(), empty<Item>()) }
"#;
    let names = [
        "fragment",
        "singleton",
        "pair",
        "nothing",
        "listed",
        "joined",
        "nested",
        "nested_spread",
        "tuple_of",
        "args_of",
        "values",
        "calls",
        "arm_lists",
        "item_lists",
        "init_lists",
        "empties",
    ];
    for (name, diags) in diags_of(source, &names) {
        assert!(diags.is_empty(), "{name}: {diags}");
    }
}

#[test]
fn a_wrong_category_in_a_type_position_is_refused_once_at_the_operand() {
    let source = r#"
use core::meta::{Code, Expr, Field, Init, Item, Pat, Ty, TyList, Type, Variant, Arm, Where}

const fn expr_in_type(_ x: Code<Expr>) -> Code<Item> { quote { type S = ${x} } }
const fn list_in_type(_ x: Code<TyList>) -> Code<Item> { quote { type S = ${x} } }
const fn init_in_type(_ x: Code<Init>) -> Code<Item> { quote { type S = ${x} } }
const fn item_in_type(_ x: Code<Item>) -> Code<Item> { quote { type S = ${x} } }
const fn arm_in_type(_ x: Code<Arm>) -> Code<Item> { quote { type S = ${x} } }
const fn field_in_type(_ x: Field) -> Code<Item> { quote { type S = ${x} } }
const fn variant_in_type(_ x: Variant) -> Code<Item> { quote { type S = ${x} } }
const fn scalar_in_type(_ n: u256) -> Code<Item> { quote { type S = String<${n}> } }
const fn handle_in_type(_ x: Type) -> Code<Item> { quote { type S = ${x} } }
const fn ty_in_type(_ x: Code<Ty>) -> Code<Item> { quote { type S = ${x} } }
"#;
    let diags = diags_of(
        source,
        &[
            "expr_in_type",
            "list_in_type",
            "init_in_type",
            "item_in_type",
            "arm_in_type",
            "field_in_type",
            "variant_in_type",
            "scalar_in_type",
            "handle_in_type",
            "ty_in_type",
        ],
    );
    for (name, text) in &diags {
        if name == "handle_in_type" || name == "ty_in_type" {
            assert!(text.is_empty(), "{name}: {text}");
        } else {
            assert_eq!(text.matches(TYPE_HOLE).count(), 1, "{name}: {text}");
            assert_eq!(text.matches("error[8-0165]").count(), 1, "{name}: {text}");
        }
    }
}

#[test]
fn a_type_fragment_is_refused_in_every_other_hole() {
    let source = r#"
use core::meta::{Code, Item, Ty, TyList}

const fn in_expression(_ t: Code<Ty>) -> Code<Item> { quote { fn f() -> u8 { ${t} } } }
const fn in_arm_list(_ t: Code<Ty>) -> Code<Item> { quote { fn f(x: u8) -> u8 { match x { ${t} } } } }
const fn in_where(_ t: Code<Ty>) -> Code<Item> { quote { fn f() where ${t} {} } }
const fn in_items(_ t: Code<Ty>) -> Code<Item> { quote { fn f() {}
 ${t} } }
const fn list_in_expression(_ t: Code<TyList>) -> Code<Item> { quote { fn f() -> u8 { ${t} } } }
"#;
    let diags = diags_of(
        source,
        &[
            "in_expression",
            "in_arm_list",
            "in_where",
            "in_items",
            "list_in_expression",
        ],
    );
    let expectations = [
        ("in_expression", EXPR_HOLE),
        ("in_arm_list", ARM_HOLE),
        (
            "in_where",
            "where-clause quotation hole requires `Code<Where>` splice",
        ),
        (
            "in_items",
            "item quotation hole requires `Code<Item>` splice",
        ),
        ("list_in_expression", EXPR_HOLE),
    ];
    for ((name, text), (expected_name, expected)) in diags.iter().zip(expectations) {
        assert_eq!(name, expected_name);
        assert_eq!(text.matches(expected).count(), 1, "{name}: {text}");
    }
}

#[test]
fn a_list_splice_needs_the_list_of_its_position() {
    let source = r#"
use core::meta::{Arm, Code, Expr, Field, Init, Item, Ty, TyList, Type, Where}

const fn arms_in_tuple_type(_ x: Code<Arm>) -> Code<Item> { quote { type S = (${..x}) } }
const fn ty_in_tuple_type(_ x: Code<Ty>) -> Code<Item> { quote { type S = (${..x}) } }
const fn init_in_tuple_type(_ x: Code<Init>) -> Code<Item> { quote { type S = (${..x}) } }
const fn handle_in_tuple_type(_ x: Type) -> Code<Item> { quote { type S = (${..x}) } }
const fn ok_list_in_generic_args(_ x: Code<TyList>) -> Code<Item> { quote { type S = Option<${..x}> } }
const fn arms_in_generic_args(_ x: Code<Arm>) -> Code<Item> { quote { type S = Option<${..x}> } }
const fn list_in_tuple_expr(_ x: Code<TyList>) -> Code<Item> { quote { const fn f() { (${..x}) } } }
const fn expr_in_tuple_expr(_ x: Code<Expr>) -> Code<Item> { quote { const fn f() { (${..x}) } } }
const fn scalar_in_call(_ n: u256) -> Code<Item> { quote { const fn f() { g(${..n}) } } }
const fn items_in_arms(_ x: Code<Item>) -> Code<Item> { quote { fn f(y: u8) -> u8 { match y { ${..x} } } } }
const fn ok_type_list(_ x: Code<TyList>) -> Code<Item> { quote { type S = (${..x}) } }
const fn ok_init_list(_ x: Code<Init>) -> Code<Item> { quote { const fn f() { (${..x}) } } }
const fn ok_arms(_ x: Code<Arm>) -> Code<Item> { quote { fn f(y: u8) -> u8 { match y { ${..x} } } } }
const fn ok_items(_ x: Code<Item>) -> Code<Item> { quote { fn f() {}
 ${..x} } }
const fn ok_where(_ x: Code<Where>) -> Code<Item> { quote { fn f<T>() where ${..x} {} } }
"#;
    let names = [
        "arms_in_tuple_type",
        "ty_in_tuple_type",
        "init_in_tuple_type",
        "handle_in_tuple_type",
        "ok_list_in_generic_args",
        "arms_in_generic_args",
        "list_in_tuple_expr",
        "expr_in_tuple_expr",
        "scalar_in_call",
        "items_in_arms",
        "ok_type_list",
        "ok_init_list",
        "ok_arms",
        "ok_items",
        "ok_where",
    ];
    for (name, text) in diags_of(source, &names) {
        if name.starts_with("ok_") {
            assert!(text.is_empty(), "{name}: {text}");
        } else if name.contains("tuple_type") || name.contains("generic_args") {
            assert_eq!(text.matches(TYPE_LIST).count(), 1, "{name}: {text}");
        } else if name.contains("tuple_expr") || name.contains("in_call") {
            assert_eq!(text.matches(EXPR_LIST).count(), 1, "{name}: {text}");
        } else {
            assert_eq!(text.matches(ARM_HOLE).count(), 1, "{name}: {text}");
        }
    }
}

#[test]
fn append_needs_one_list_kind_for_both_operands() {
    let source = r#"
use core::meta::{Arm, Code, Expr, Item, Ty, TyList, append}

const fn mixed(_ a: Code<Item>, _ b: Code<Arm>) -> Code<Item> { append(a, b) }
const fn not_a_list(_ a: Code<Expr>, _ b: Code<Expr>) -> Code<Expr> { append(a, b) }
const fn not_a_list_type(_ a: Code<Ty>, _ b: Code<Ty>) -> Code<Ty> { append(a, b) }
const fn lists(_ a: Code<TyList>, _ b: Code<TyList>) -> Code<TyList> { append(a, b) }
"#;
    let diags = diags_of(source, &["mixed", "not_a_list", "not_a_list_type", "lists"]);
    assert!(diags[0].1.contains("type mismatch"), "{}", diags[0].1);
    assert!(
        !diags[1].1.is_empty(),
        "append is for lists: {}",
        diags[1].1
    );
    assert!(
        !diags[2].1.is_empty(),
        "append is for lists: {}",
        diags[2].1
    );
    assert!(diags[3].1.is_empty(), "{}", diags[3].1);
}

#[test]
fn a_type_fragment_is_judged_once_where_it_is_written_even_when_unused() {
    let source = r#"
use core::meta::{Code, Ty, TyList}

const fn unused_constructor() { let _: Code<Ty> = quote type { Option } }
const fn constructor_fragment() -> Code<Ty> { quote type { Option } }
const fn constructor_in_list() -> Code<TyList> { quote type { u8, Option, bool } }
const fn unknown_name() -> Code<Ty> { quote type { NoSuchType } }
const fn applied() -> Code<Ty> { quote type { Option<u8> } }
const fn plain() -> Code<Ty> { quote type { (u8, bool) } }
const fn the_destination() -> Code<Ty> { quote type { Self } }
const fn destination_member() -> Code<Ty> { quote type { Self::Elem } }
const fn destination_in_list() -> Code<TyList> { quote type { u8, Self::Elem } }
const fn unused_plain() { let _: Code<Ty> = quote type { u8 } }
"#;
    let diags = diags_of(
        source,
        &[
            "unused_constructor",
            "constructor_fragment",
            "constructor_in_list",
            "unknown_name",
            "applied",
            "plain",
            "the_destination",
            "destination_member",
            "destination_in_list",
            "unused_plain",
        ],
    );
    for (name, text) in &diags {
        match name.as_str() {
            "unused_constructor" | "constructor_fragment" | "constructor_in_list" => {
                assert_eq!(
                    text.matches("error[").count(),
                    1,
                    "a constructor fragment is refused once at the quotation, `{name}`: {text}"
                );
            }
            "unknown_name" => {
                assert_eq!(text.matches("error[2-0002]").count(), 1, "{name}: {text}");
            }
            _ => assert!(text.is_empty(), "{name}: {text}"),
        }
    }
}

#[test]
fn a_bare_constructor_gets_the_handwritten_twins_code_and_names_its_kind() {
    // The handwritten twin `type S = Option` is `3-0001`, "expected `*` kind, but
    // `Option` has `(* -> *)` kind". A fragment is refused with the same code and
    // text, once, whether it is returned, unused, one element of a list, or nested.
    let source = r#"
use core::meta::{Code, Ty, TyList}

struct Pair2<A, B> { first: A, second: B }

const fn unused() { let _: Code<Ty> = quote type { Option } }
const fn returned() -> Code<Ty> { quote type { Option } }
const fn in_list() -> Code<TyList> { quote type { u8, Option, bool } }
const fn nested() -> Code<Ty> { quote type { Pair2<Option, u8> } }
"#;
    let at = |context: &str, mark: &str| {
        let start = source.find(context).expect("context");
        let offset = start + context.find(mark).expect("mark");
        let before = &source[..offset];
        let line = before.matches('\n').count() + 1;
        let column = before
            .rsplit('\n')
            .next()
            .map_or(0, |last| last.chars().count())
            + 1;
        format!("type_quote.fe:{line}:{column}")
    };
    let places = [
        at("quote type { Option } }\nconst fn returned", "Option"),
        at(
            "-> Code<Ty> { quote type { Option } }\nconst fn in_list",
            "Option",
        ),
        at("{ u8, Option, bool }", "Option"),
        // As the twin `type S = Pair2<Option, u8>`, the error is at the whole written type.
        at("{ Pair2<Option, u8> }", "Pair2<"),
    ];
    for ((name, text), place) in diags_of(source, &["unused", "returned", "in_list", "nested"])
        .into_iter()
        .zip(places)
    {
        assert!(
            text.contains(&place),
            "the error is at the written `Option` ({place}), {name}: {text}"
        );
        assert_eq!(text.matches("error[").count(), 1, "{name}: {text}");
        assert_eq!(text.matches("error[3-0001]").count(), 1, "{name}: {text}");
        assert!(
            text.contains("`Option` has `(* -> *)` kind"),
            "the actual kind is named, {name}: {text}"
        );
        assert!(!text.contains("3-0000"), "{name}: {text}");
    }
}

#[test]
fn a_placeholder_is_open_where_written_and_never_an_invented_unit() {
    // A splice or `Self` is not known where the quotation is written, so it has no
    // kind of its own there: it fits any position, a constructor's or a `*`'s, and the
    // position is held to the value where the value is known (the hole mapping).
    // Nothing is refused for the kind of a placeholder, and nothing names a unit.
    let source = r#"
use core::meta::{Code, Ty, TyList, Type}

struct Hk<F, U> where F: * -> * { val: F<U> }
trait Shape { type Elem }

const fn splice_as_constructor(_ h: Type) -> Code<Ty> { quote type { Hk<${h}, u8> } }
const fn fragment_as_constructor(_ t: Code<Ty>) -> Code<Ty> { quote type { Hk<${t}, u8> } }
const fn destination_as_constructor() -> Code<Ty> { quote type { Hk<Self, u8> } }
const fn destination_member_as_constructor() -> Code<Ty> { quote type { Hk<Self::Elem, u8> } }
const fn splice_in_star() -> Code<Ty> { quote type { Option<Self> } }
const fn qualified_destination() -> Code<Ty> { quote type { <Self as Shape>::Elem } }
const fn qualified_in_list(_ h: Type) -> Code<TyList> { quote type { <${h} as Shape>::Elem, Self } }
"#;
    for (name, text) in diags_of(
        source,
        &[
            "splice_as_constructor",
            "fragment_as_constructor",
            "destination_as_constructor",
            "destination_member_as_constructor",
            "splice_in_star",
            "qualified_destination",
            "qualified_in_list",
        ],
    ) {
        assert!(text.is_empty(), "{name}: {text}");
    }
}

#[test]
fn a_hole_fits_any_position_where_written_but_what_is_written_around_it_is_judged() {
    // The same splice is accepted at a position of kind `*`, of kind `* -> *`, in a
    // tuple, after a list splice and twice in one quotation: its kind is not known
    // where the quotation is written. The types written next to it are still checked
    // there, once: a name that does not exist, and an application the handwritten
    // twin refuses.
    let source = r#"
use core::meta::{Code, Ty, TyList, Type}

struct Pair2<A, B> { first: A, second: B }
struct Hk<F, U> where F: * -> * { val: F<U> }
struct Q<A, F> where F: * -> * { a: A, f: F<u8> }

const fn at_star(_ h: Type) -> Code<Ty> { quote type { Pair2<${h}, u8> } }
const fn at_constructor(_ h: Type) -> Code<Ty> { quote type { Hk<${h}, u8> } }
const fn in_tuple(_ t: Code<Ty>) -> Code<Ty> { quote type { (u8, ${t}) } }
const fn list_in_tuple(_ ts: Code<TyList>) -> Code<Ty> { quote type { (u8, ${..ts}) } }
const fn after_list(_ ts: Code<TyList>, _ h: Type) -> Code<Ty> { quote type { Q<${..ts}, ${h}> } }
const fn at_both(_ h: Type) -> Code<Ty> { quote type { Pair2<${h}, Hk<${h}, u8>> } }
const fn unknown_beside(_ h: Type) -> Code<Ty> { quote type { Pair2<${h}, NoSuchType> } }
const fn wrong_beside(_ h: Type) -> Code<Ty> { quote type { Pair2<${h}, Hk<u8, u8>> } }
"#;
    for (name, text) in diags_of(
        source,
        &[
            "at_star",
            "at_constructor",
            "in_tuple",
            "list_in_tuple",
            "after_list",
            "at_both",
            "unknown_beside",
            "wrong_beside",
        ],
    ) {
        match name.as_str() {
            "unknown_beside" => {
                assert_eq!(text.matches("error[").count(), 1, "{name}: {text}");
                assert_eq!(text.matches("error[2-0002]").count(), 1, "{name}: {text}");
            }
            "wrong_beside" => {
                assert_eq!(text.matches("error[").count(), 1, "{name}: {text}");
                assert_eq!(text.matches("error[3-0001]").count(), 1, "{name}: {text}");
            }
            _ => assert!(text.is_empty(), "{name}: {text}"),
        }
    }
}

#[test]
fn a_list_splice_in_a_written_type_leaves_arity_and_kind_to_its_expansion() {
    // A list splice has no length where the quotation is written. The types that
    // hold it are not judged for arity or kind there (their expansion is, where it is
    // spliced); every other part of the written type is.
    let source = r#"
use core::meta::{Code, Ty, TyList}

struct Pair2<A, B> { first: A, second: B }
struct Hk<F, U> where F: * -> * { val: F<U> }

const fn all(_ ts: Code<TyList>) -> Code<Ty> { quote type { Pair2<${..ts}> } }
const fn leading(_ ts: Code<TyList>) -> Code<Ty> { quote type { Pair2<u8, ${..ts}> } }
const fn trailing(_ ts: Code<TyList>) -> Code<Ty> { quote type { Pair2<${..ts}, bool> } }
const fn in_list(_ ts: Code<TyList>) -> Code<TyList> { quote type { u8, Pair2<${..ts}>, bool } }
const fn as_argument(_ ts: Code<TyList>) -> Code<Ty> { quote type { Option<Pair2<${..ts}>> } }
const fn in_tuple(_ ts: Code<TyList>) -> Code<Ty> { quote type { (Pair2<${..ts}>, u8) } }
const fn as_constructor(_ ts: Code<TyList>) -> Code<Ty> { quote type { Hk<Pair2<${..ts}>, u8> } }
const fn unused(_ ts: Code<TyList>) { let _: Code<Ty> = quote type { Pair2<${..ts}> } }
const fn unknown_argument(_ ts: Code<TyList>) -> Code<Ty> { quote type { Pair2<NoSuchType, ${..ts}> } }
const fn unknown_head(_ ts: Code<TyList>) -> Code<Ty> { quote type { NoSuchPair<${..ts}> } }
const fn unknown_nested(_ ts: Code<TyList>) -> Code<Ty> {
    quote type { Option<Pair2<NoSuchType, ${..ts}>> }
}
const fn handwritten_constructor() -> Code<Ty> { quote type { Pair2<u8> } }
"#;
    let names = [
        "all",
        "leading",
        "trailing",
        "in_list",
        "as_argument",
        "in_tuple",
        "as_constructor",
        "unused",
        "unknown_argument",
        "unknown_head",
        "unknown_nested",
        "handwritten_constructor",
    ];
    for (name, text) in diags_of(source, &names) {
        match name.as_str() {
            "unknown_argument" | "unknown_head" | "unknown_nested" => {
                assert_eq!(text.matches("error[").count(), 1, "{name}: {text}");
                assert_eq!(text.matches("error[2-0002]").count(), 1, "{name}: {text}");
            }
            // With no list splice the arity is known: a constructor is refused.
            "handwritten_constructor" => {
                assert_eq!(text.matches("error[3-0001]").count(), 1, "{name}: {text}");
            }
            _ => assert!(text.is_empty(), "{name}: {text}"),
        }
    }
}

#[test]
fn an_inline_type_quotation_takes_the_list_category_its_operands_settled() {
    // `append(list, quote type { .. })`: the first operand settles `K`, so the
    // quotation is a list of one element. Where nothing has settled it, the
    // quotation keeps its meaning as one fragment, and a list of another category
    // is refused as before.
    let source = r#"
use core::meta::{Code, Item, Ty, TyList, Type, append}

const fn grow(_ list: Code<TyList>, _ h: Type) -> Code<TyList> {
    append(list, quote type { ${h} })
}
const fn grow_written(_ list: Code<TyList>) -> Code<TyList> {
    append(list, quote type { (u8, bool) })
}
const fn grow_twice(_ list: Code<TyList>, _ h: Type) -> Code<TyList> {
    append(append(list, quote type { ${h} }), quote type { u8 })
}
const fn grow_given(_ list: Code<TyList>, _ h: Type) -> Code<TyList> {
    append<TyList>(list, quote type { ${h} })
}
const fn annotated(_ list: Code<TyList>, _ h: Type) -> Code<TyList> {
    let one: Code<TyList> = quote type { ${h} }
    append(list, one)
}
const fn scalar(_ h: Type) -> Code<Ty> { quote type { ${h} } }
const fn scalar_inferred(_ h: Type) -> Code<Ty> {
    let one = quote type { ${h} }
    one
}
const fn wrong_list(_ items: Code<Item>, _ h: Type) -> Code<Item> {
    append(items, quote type { ${h} })
}
"#;
    let names = [
        "grow",
        "grow_written",
        "grow_twice",
        "grow_given",
        "annotated",
        "scalar",
        "scalar_inferred",
        "wrong_list",
    ];
    for (name, text) in diags_of(source, &names) {
        if name == "wrong_list" {
            assert_eq!(text.matches("error[").count(), 1, "{name}: {text}");
            assert!(
                text.contains("expected `Code<Item>`, but `Code<Ty>` is given"),
                "{name}: {text}"
            );
        } else {
            assert!(text.is_empty(), "{name}: {text}");
        }
    }
}

#[test]
fn the_arguments_before_a_list_splice_are_judged_at_the_quotation_even_when_unused() {
    // What is statically known is judged where the quotation is written, once, used or
    // not: a constructor where an ordinary type is needed, and more arguments than the
    // constructor takes, before the list splice. What depends on the expansion (the final
    // arity, the result kind, and any argument after the splice) is judged where the
    // fragment is spliced, as for the handwritten twin.
    let source = r#"
use core::meta::{Code, Ty, TyList}

struct Pair2<A, B> { first: A, second: B }
struct Hk<F, U> where F: * -> * { val: F<U> }
struct Q<A, F> where F: * -> * { a: A, f: F<u8> }

const fn unused_wrong_prefix(_ xs: Code<TyList>) { let _: Code<Ty> = quote type { Pair2<Option, ${..xs}> } }
const fn returned_wrong_prefix(_ xs: Code<TyList>) -> Code<Ty> { quote type { Pair2<Option, ${..xs}> } }
const fn second_wrong_prefix(_ xs: Code<TyList>) -> Code<Ty> { quote type { Pair2<u8, Option, ${..xs}> } }
const fn nested_wrong_prefix(_ xs: Code<TyList>) -> Code<Ty> { quote type { Option<Pair2<Option, ${..xs}>> } }
const fn tuple_wrong_prefix(_ xs: Code<TyList>) -> Code<Ty> { quote type { (Pair2<Option, ${..xs}>, u8) } }
const fn too_many_in_prefix(_ xs: Code<TyList>) -> Code<Ty> { quote type { Pair2<u8, u8, u8, ${..xs}> } }
const fn constructor_where_one_is_taken(_ xs: Code<TyList>) -> Code<Ty> { quote type { Hk<Option, ${..xs}> } }
const fn star_prefix(_ xs: Code<TyList>) -> Code<Ty> { quote type { Q<u8, ${..xs}> } }
const fn after_the_splice(_ xs: Code<TyList>) -> Code<Ty> { quote type { Pair2<${..xs}, Option> } }
const fn only_the_splice(_ xs: Code<TyList>) -> Code<Ty> { quote type { Pair2<${..xs}> } }
"#;
    for (name, text) in diags_of(
        source,
        &[
            "unused_wrong_prefix",
            "returned_wrong_prefix",
            "second_wrong_prefix",
            "nested_wrong_prefix",
            "tuple_wrong_prefix",
            "too_many_in_prefix",
            "constructor_where_one_is_taken",
            "star_prefix",
            "after_the_splice",
            "only_the_splice",
        ],
    ) {
        match name.as_str() {
            "unused_wrong_prefix"
            | "returned_wrong_prefix"
            | "second_wrong_prefix"
            | "nested_wrong_prefix"
            | "tuple_wrong_prefix" => {
                assert_eq!(text.matches("error[").count(), 1, "{name}: {text}");
                assert_eq!(text.matches("error[3-0001]").count(), 1, "{name}: {text}");
                assert!(
                    text.contains("`Option` has `(* -> *)` kind"),
                    "the constructor is named, {name}: {text}"
                );
            }
            "too_many_in_prefix" => {
                assert_eq!(text.matches("error[").count(), 1, "{name}: {text}");
            }
            _ => assert!(text.is_empty(), "{name}: {text}"),
        }
    }
}
