//! End-to-end tests for type fragments (`quote type { .. }`), the marked list
//! splice `${..xs}` and `core::meta::append`, through derive providers. Each
//! generated type is compared with its handwritten twin by typed assignment.

use common::{
    InputDb,
    diagnostics::Severity,
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::{
    analysis::{
        semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
        ty::ty_check::BodyOwner,
    },
    hir_def::Func,
};
use url::Url;

fn new_db() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn load(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "`{name}` must parse cleanly: {errors:?}");
    let url = Url::parse(&format!("file:///type-quotation-test/{name}.fe")).unwrap();
    db.workspace().update(db, url, source.to_owned())
}

fn diagnostics(db: &DriverDataBase, file: File) -> String {
    let ingot = db.top_mod(file).ingot(db);
    let hir = db.run_on_ingot(ingot);
    if hir.has_errors(db) {
        return hir.format_diags(db);
    }
    let semantic = db.mir_diagnostics_for_ingot(ingot);
    if semantic
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        return db.format_complete_diagnostics(&semantic);
    }
    String::new()
}

/// Prepares the derive requests of `source` and checks the result is clean.
fn accepted(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    let file = load(db, name, source);
    let prepared = prepare_file(db, file).unwrap_or_else(|err| {
        panic!(
            "unexpected generation error in {name}:\n{}",
            err.located(db)
        )
    });
    assert!(prepared, "`{name}` must observe a derive request");
    let diags = diagnostics(db, file);
    assert!(
        diags.is_empty(),
        "unexpected diagnostics in {name}:\n{diags}"
    );
    file
}

/// The report of a source refused while preparing or checking.
fn refused(db: &mut DriverDataBase, name: &str, source: &str) -> String {
    let file = load(db, name, source);
    match prepare_file(db, file) {
        Err(err) => err.located(db),
        Ok(_) => {
            let diags = diagnostics(db, file);
            assert!(!diags.is_empty(), "`{name}` must be refused");
            diags
        }
    }
}

fn eval(db: &DriverDataBase, file: File, name: &str) -> String {
    let func: Func<'_> = db
        .top_mod(file)
        .all_funcs(db)
        .iter()
        .copied()
        .find(|func| {
            func.name(db)
                .to_opt()
                .is_some_and(|ident| ident.data(db) == name)
        })
        .unwrap_or_else(|| panic!("missing function `{name}`"));
    let owner = BodyOwner::Func(func, None);
    match eval_body_owner_const_with_args(
        db,
        owner,
        GenericSubst::for_body_owner(db, owner, Vec::new()),
        Vec::new(),
    )
    .outcome
    {
        EvalOutcome::Ready(value) => value.pretty_print(db),
        outcome => panic!("failed to evaluate `{name}`: {outcome:?}"),
    }
}

const PRELUDE: &str = r#"use core::derive::Derive
use core::meta::{Arm, Code, Init, Item, Ty, TyList, Type, append, empty, field, field_count, field_type, push_init}

trait Shape {
    type S
    const fn make() -> Self::S
}

const fn one(_ t: Type) -> Code<TyList> {
    quote type { ${t} }
}

const fn tys(_ ty: Type) -> Code<TyList> {
    var list: Code<TyList> = empty<TyList>()
    var i: usize = 0
    while i < field_count(ty) {
        list = append(list, one(field_type(field(ty, i))))
        i += 1
    }
    list
}

const fn vals(_ ty: Type) -> Code<Init> {
    var list: Code<Init> = empty<Init>()
    var i: usize = 0
    while i < field_count(ty) {
        list = push_init(list, quote { 7 })
        i += 1
    }
    list
}
"#;

#[test]
fn spread_in_tuple_type_and_tuple_expression_matches_the_twin_for_any_arity() {
    let source = format!(
        r#"{PRELUDE}
struct R0 {{}}
struct R1 {{ a: u8 }}
struct R3 {{ a: u8, b: u8, c: u8 }}
struct W {{}}
impl Derive<trait Shape> for W {{
    const fn interface(_ ty: Type) -> Code<Item> {{
        let ts = tys(ty)
        quote {{ type S = (${{..ts}}) }}
    }}
    const fn derive(_ ty: Type) -> Code<Item> {{
        let vs = vals(ty)
        quote {{ const fn make() -> Self::S {{ (${{..vs}}) }} }}
    }}
}}
impl Shape for R0 with (W)
impl Shape for R1 with (W)
impl Shape for R3 with (W)

const fn twin0(_ x: <R0 as Shape>::S) -> () {{ x }}
const fn twin1(_ x: <R1 as Shape>::S) -> (u8,) {{ x }}
const fn twin3(_ x: <R3 as Shape>::S) -> (u8, u8, u8) {{ x }}
const fn made() -> bool {{
    let one = <R1 as Shape>::make()
    let three = <R3 as Shape>::make()
    one.0 == 7 && three.0 == 7 && three.2 == 7
}}
"#
    );
    let mut db = new_db();
    let file = accepted(&mut db, "spread_arity", &source);
    assert_eq!(eval(&db, file, "made"), "true");
}

#[test]
fn append_associates_and_has_empty_as_unit_and_a_fragment_equals_its_handle() {
    let source = format!(
        r#"{PRELUDE}
trait Other {{
    type S
    const fn make() -> Self::S
}}
struct R {{ a: u8, b: bool, c: u16 }}
struct Left {{}}
struct Right {{}}
struct Direct {{}}
const fn left(_ ty: Type) -> Code<TyList> {{
    let a = one(field_type(field(ty, 0)))
    let b = one(field_type(field(ty, 1)))
    let c = one(field_type(field(ty, 2)))
    append(append(append(empty<TyList>(), a), b), append(c, empty<TyList>()))
}}
const fn right(_ ty: Type) -> Code<TyList> {{
    let a = one(field_type(field(ty, 0)))
    let b = one(field_type(field(ty, 1)))
    let c = one(field_type(field(ty, 2)))
    append(a, append(b, append(c, empty<TyList>())))
}}
impl Derive<trait Shape> for Left {{
    const fn interface(_ ty: Type) -> Code<Item> {{
        let ts = left(ty)
        quote {{ type S = (${{..ts}}) }}
    }}
    const fn derive(_ ty: Type) -> Code<Item> {{
        quote {{ const fn make() -> Self::S {{ (1, true, 3) }} }}
    }}
}}
impl Derive<trait Other> for Right {{
    const fn interface(_ ty: Type) -> Code<Item> {{
        let ts = right(ty)
        quote {{ type S = (${{..ts}}) }}
    }}
    const fn derive(_ ty: Type) -> Code<Item> {{
        quote {{ const fn make() -> Self::S {{ (1, true, 3) }} }}
    }}
}}
impl Shape for R with (Left)
impl Other for R with (Right)

const fn same(_ x: <R as Shape>::S) -> <R as Other>::S {{ x }}
const fn twin(_ x: <R as Shape>::S) -> (u8, bool, u16) {{ x }}

struct HandleS {{}}
struct FragmentS {{}}
struct HandleT {{ a: u8 }}
impl Derive<trait Shape> for HandleS {{
    const fn interface(_ ty: Type) -> Code<Item> {{
        let h = field_type(field(ty, 0))
        quote {{ type S = ${{h}} }}
    }}
    const fn derive(_ ty: Type) -> Code<Item> {{
        quote {{ const fn make() -> Self::S {{ 5 }} }}
    }}
}}
impl Derive<trait Other> for FragmentS {{
    const fn interface(_ ty: Type) -> Code<Item> {{
        let h = field_type(field(ty, 0))
        let t = quote type {{ ${{h}} }}
        quote {{ type S = ${{t}} }}
    }}
    const fn derive(_ ty: Type) -> Code<Item> {{
        quote {{ const fn make() -> Self::S {{ 5 }} }}
    }}
}}
impl Shape for HandleT with (HandleS)
impl Other for HandleT with (FragmentS)
const fn interchangeable(_ x: <HandleT as Shape>::S) -> <HandleT as Other>::S {{ x }}
const fn is_u8(_ x: <HandleT as Other>::S) -> u8 {{ x }}
"#
    );
    let mut db = new_db();
    accepted(&mut db, "append_laws", &source);
}

#[test]
fn spread_in_generic_arguments_and_call_arguments() {
    let source = format!(
        r#"{PRELUDE}
struct Pair2<A, B> {{ first: A, second: B }}
struct R {{ a: u8, b: bool }}
struct W {{}}
const fn sum3(_ a: u8, _ b: u8, _ c: u8) -> u8 {{ a + b + c }}
const fn three() -> Code<Init> {{
    push_init(push_init(push_init(empty<Init>(), quote {{ 1 }}), quote {{ 2 }}), quote {{ 3 }})
}}
impl Derive<trait Shape> for W {{
    const fn interface(_ ty: Type) -> Code<Item> {{
        let ts = tys(ty)
        quote {{ type S = Pair2<${{..ts}}> }}
    }}
    const fn derive(_ ty: Type) -> Code<Item> {{
        let xs = three()
        quote {{ const fn make() -> Self::S {{ Pair2 {{ first: sum3(${{..xs}}), second: true }} }} }}
    }}
}}
impl Shape for R with (W)
const fn twin(_ x: own <R as Shape>::S) -> Pair2<u8, bool> {{ x }}
const fn made() -> bool {{
    let pair = <R as Shape>::make()
    pair.first == 6 && pair.second
}}
"#
    );
    let mut db = new_db();
    let file = accepted(&mut db, "spread_arguments", &source);
    assert_eq!(eval(&db, file, "made"), "true");
}

#[test]
fn arm_item_and_where_lists_keep_unmarked_splices_and_accept_the_marked_one() {
    let source = r#"use core::derive::Derive
use core::meta::{Arm, Code, Item, Type, append, empty}

trait Pick {
    const fn pick(_ n: u256) -> u256
    const fn more() -> u256
}
struct Unmarked {}
struct Marked {}
struct Joined {}
struct Subject {}

const fn arms() -> Code<Arm> {
    let one = quote { 1 => 10 }
    let two = quote { 2 => 20 }
    append(one, two)
}
const fn items() -> Code<Item> {
    quote {
        const fn more() -> u256 { 5 }
    }
}
impl Derive<trait Pick> for Unmarked {
    const fn derive(_ ty: Type) -> Code<Item> {
        let a = arms()
        let rest = items()
        quote {
            const fn pick(_ n: u256) -> u256 { match n { ${a}, _ => 0 } }
            ${rest}
        }
    }
}
impl Derive<trait Pick> for Marked {
    const fn derive(_ ty: Type) -> Code<Item> {
        let a = arms()
        let rest = items()
        quote {
            const fn pick(_ n: u256) -> u256 { match n { ${..a}, _ => 0 } }
            ${..rest}
        }
    }
}
impl Derive<trait Pick> for Joined {
    const fn derive(_ ty: Type) -> Code<Item> {
        let a = append(arms(), empty<Arm>())
        let rest = append(empty<Item>(), items())
        quote {
            const fn pick(_ n: u256) -> u256 { match n { ${..a}, _ => 0 } }
            ${..rest}
        }
    }
}
struct S1 {}
struct S2 {}
struct S3 {}
impl Pick for S1 with (Unmarked)
impl Pick for S2 with (Marked)
impl Pick for S3 with (Joined)

const fn all_agree() -> bool {
    <S1 as Pick>::pick(2) == 20 && <S2 as Pick>::pick(2) == 20 && <S3 as Pick>::pick(2) == 20
        && <S1 as Pick>::pick(7) == 0 && <S2 as Pick>::pick(7) == 0 && <S3 as Pick>::pick(7) == 0
        && <S1 as Pick>::more() == 5 && <S2 as Pick>::more() == 5 && <S3 as Pick>::more() == 5
}
"#;
    let mut db = new_db();
    let file = accepted(&mut db, "arm_item_lists", source);
    assert_eq!(eval(&db, file, "all_agree"), "true");
}

#[test]
fn names_resolve_where_the_fragment_was_written_and_self_is_the_destination() {
    let source = r#"use core::derive::Derive
use core::meta::{Code, Item, Ty, Type}

mod wrap {
    use core::meta::{Code, Ty}
    type Word = u8
    struct Hidden { v: u8 }
    pub const fn word() -> Code<Ty> {
        quote type { Word }
    }
    pub const fn hidden() -> Code<Ty> {
        quote type { Hidden }
    }
    pub const fn elem() -> Code<Ty> {
        quote type { Self::Elem }
    }
}
type Word = u16

trait Shape {
    type Elem
    type S
    type H
}
struct W {}
impl Derive<trait Shape> for W {
    const fn interface(_ ty: Type) -> Code<Item> {
        let w = wrap::word()
        let h = wrap::hidden()
        let e = wrap::elem()
        quote {
            type Elem = u32
            type S = (${w}, ${e})
            type H = ${h}
        }
    }
}
struct R {}
impl Shape for R with (W)
const fn word_is_the_writers(_ x: <R as Shape>::S) -> (u8, u32) { x }
"#;
    let mut db = new_db();
    accepted(&mut db, "hygiene_and_self", source);

    let wrong = source.replace("-> (u8, u32) { x }", "-> (u16, u32) { x }");
    let mut db = new_db();
    let report = refused(&mut db, "hygiene_wrong_word", &wrong);
    assert!(report.contains("error[8-0000]"), "{report}");
}

#[test]
fn a_helper_that_splices_the_wrong_category_is_refused_at_the_provider_with_the_new_text() {
    let source = r#"use core::derive::Derive
use core::meta::{Code, Expr, Item, Type}

trait Shape { type S }
struct W {}
const fn wrap<K>(_ c: Code<K>) -> Code<Item> {
    quote { type S = ${c} }
}
impl Derive<trait Shape> for W {
    const fn interface(_ ty: Type) -> Code<Item> {
        wrap(quote { 1 })
    }
}
struct R {}
impl Shape for R with (W)
"#;
    let mut db = new_db();
    let report = refused(&mut db, "generic_wrong_category", source);
    assert_eq!(report.matches("error[19-0000]").count(), 1, "{report}");
    assert!(
        report.contains(
            "type quotation hole requires a `core::meta::Type` splice or a `Code<Ty>` splice"
        ),
        "{report}"
    );
}

/// The 1-based line and column of `mark` inside the first occurrence of `context`.
fn position_in(source: &str, context: &str, mark: &str) -> (usize, usize) {
    let start = source.find(context).expect("context is in the source");
    let offset = start + context.find(mark).expect("mark is in the context");
    let before = &source[..offset];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .map_or(0, |last| last.chars().count())
        + 1;
    (line, column)
}

#[test]
fn a_bound_error_in_a_spliced_fragment_is_located_at_the_text_that_wrote_it() {
    // The helper's fragment names `<${h} as Name>::S`; for the `bool` field the bound
    // `bool: Name` fails where the fragment is lowered into the destination. The error is
    // reported once, at the text the helper wrote (through a second nested fragment too),
    // with the splice and the request named in notes, as an error in an item quotation is
    // located at its text.
    let source = r#"use core::derive::Derive
use core::meta::{Code, Item, Ty, Type, field, field_type}

trait Name { type S }
impl Name for u8 { type S = u16 }
trait Shape { type S }
struct W {}
const fn inner(_ h: Type) -> Code<Ty> {
    quote type { <${h} as Name>::S }
}
const fn outer(_ h: Type) -> Code<Ty> {
    let i = inner(h)
    quote type { ${i} }
}
impl Derive<trait Shape> for W {
    const fn interface(_ ty: Type) -> Code<Item> {
        let t = outer(field_type(field(ty, 1)))
        quote { type S = ${t} }
    }
}
struct R { a: u8, b: bool }
impl Shape for R with (W)
"#;
    let mut db = new_db();
    let report = refused(&mut db, "fragment_origin", source);
    assert_eq!(report.matches("error[").count(), 1, "{report}");
    assert_eq!(report.matches("error[6-0003]").count(), 1, "{report}");
    assert!(
        report.contains("`bool` doesn't implement `Name`"),
        "{report}"
    );
    let (line, column) = position_in(source, "quote type { <${h} as Name>::S }", "<${h}");
    assert!(
        report.contains(&format!("fragment_origin.fe:{line}:{column}")),
        "the error is at the authored `<${{h}} as Name>::S` ({line}:{column}): {report}"
    );
    let (splice_line, splice_column) = position_in(source, "type S = ${t} }", "${t}");
    assert!(
        report.contains(&format!("fragment_origin.fe:{splice_line}:{splice_column}")),
        "the splice is named in a note: {report}"
    );
    assert!(
        report.contains("for the derive requested at"),
        "the request is named: {report}"
    );
}

/// The error codes of `report`, in order.
fn error_codes(report: &str) -> Vec<&str> {
    report
        .split("error[")
        .skip(1)
        .filter_map(|part| part.split(']').next())
        .collect()
}

const PAIR_PRELUDE: &str = r#"use core::derive::Derive
use core::meta::{Code, Item, Ty, TyList, Type, append, empty, field, field_count, field_type}

struct Pair2<A, B> { first: A, second: B }
trait Shape { type S }

const fn one(_ t: Type) -> Code<TyList> {
    quote type { ${t} }
}

const fn tys(_ ty: Type) -> Code<TyList> {
    var list: Code<TyList> = empty<TyList>()
    var i: usize = 0
    while i < field_count(ty) {
        list = append(list, one(field_type(field(ty, i))))
        i += 1
    }
    list
}

const fn all(_ ts: Code<TyList>) -> Code<Ty> {
    quote type { Pair2<${..ts}> }
}
const fn leading(_ ts: Code<TyList>) -> Code<Ty> {
    quote type { Pair2<u8, ${..ts}> }
}
const fn trailing(_ ts: Code<TyList>) -> Code<Ty> {
    quote type { Pair2<${..ts}, bool> }
}
const fn nested(_ ts: Code<TyList>) -> Code<Ty> {
    quote type { Option<Pair2<${..ts}>> }
}
struct All {}
struct Leading {}
struct Trailing {}
struct Nested {}
impl Derive<trait Shape> for All {
    const fn interface(_ ty: Type) -> Code<Item> {
        let t = all(tys(ty))
        quote { type S = ${t} }
    }
}
impl Derive<trait Shape> for Leading {
    const fn interface(_ ty: Type) -> Code<Item> {
        let t = leading(tys(ty))
        quote { type S = ${t} }
    }
}
impl Derive<trait Shape> for Trailing {
    const fn interface(_ ty: Type) -> Code<Item> {
        let t = trailing(tys(ty))
        quote { type S = ${t} }
    }
}
impl Derive<trait Shape> for Nested {
    const fn interface(_ ty: Type) -> Code<Item> {
        let t = nested(tys(ty))
        quote { type S = ${t} }
    }
}
"#;

#[test]
fn a_list_splice_in_a_written_type_expands_to_the_handwritten_twin() {
    let source = format!(
        r#"{PAIR_PRELUDE}
struct Both {{ a: u8, b: bool }}
struct Last {{ a: bool }}
struct First {{ a: u8 }}
struct Inner {{ a: u8, b: u16 }}
impl Shape for Both with (All)
impl Shape for Last with (Leading)
impl Shape for First with (Trailing)
impl Shape for Inner with (Nested)

const fn t_all(_ x: own <Both as Shape>::S) -> Pair2<u8, bool> {{ x }}
const fn t_leading(_ x: own <Last as Shape>::S) -> Pair2<u8, bool> {{ x }}
const fn t_trailing(_ x: own <First as Shape>::S) -> Pair2<u8, bool> {{ x }}
const fn t_nested(_ x: own <Inner as Shape>::S) -> Option<Pair2<u8, u16>> {{ x }}
"#
    );
    let mut db = new_db();
    accepted(&mut db, "list_splice_in_written_type", &source);

    // The same fragment is accepted, and equals the item quote's, for each way the
    // list is given: the item quotation's twin takes the same lists.
    let item_twin = format!(
        r#"{PAIR_PRELUDE}
struct Direct {{}}
impl Derive<trait Shape> for Direct {{
    const fn interface(_ ty: Type) -> Code<Item> {{
        let ts = tys(ty)
        quote {{ type S = Pair2<${{..ts}}> }}
    }}
}}
struct Both {{ a: u8, b: bool }}
impl Shape for Both with (Direct)
const fn t_direct(_ x: own <Both as Shape>::S) -> Pair2<u8, bool> {{ x }}
"#
    );
    let mut db = new_db();
    accepted(&mut db, "list_splice_item_quote_twin", &item_twin);
}

#[test]
fn a_wrong_list_in_a_written_type_is_refused_as_the_handwritten_twin_is() {
    // The arity is judged on the expansion, with the code of the type written by
    // hand: an empty list leaves a constructor, one element a partial application,
    // three elements too many arguments.
    for (fields, twin) in [
        ("", "Pair2"),
        ("a: u8", "Pair2<u8>"),
        ("a: u8, b: u8, c: u8", "Pair2<u8, u8, u8>"),
    ] {
        let source = format!(
            r#"{PAIR_PRELUDE}
struct R {{ {fields} }}
impl Shape for R with (All)
"#
        );
        let mut db = new_db();
        let report = refused(&mut db, "wrong_list", &source);
        let handwritten = format!(
            r#"struct Pair2<A, B> {{ first: A, second: B }}
trait Shape {{ type S }}
struct R {{ {fields} }}
impl Shape for R {{ type S = {twin} }}
"#
        );
        let mut db = new_db();
        let expected = refused(&mut db, "wrong_list_twin", &handwritten);
        assert_eq!(
            error_codes(&report),
            error_codes(&expected),
            "`{twin}`: the fragment is refused as its twin is\n{report}\n--- twin\n{expected}"
        );
        assert_eq!(error_codes(&report).len(), 1, "`{twin}`: {report}");
    }
}

const NAME_PRELUDE: &str = r#"use core::derive::Derive
use core::meta::{Code, Item, Ty, TyList, Type, append, empty, field, field_count, field_type}

trait Name { type S }
impl Name for u8 { type S = u16 }
struct Pair2<A, B> { first: A, second: B }
trait Shape { type S }
struct W {}
const fn u8_list() -> Code<TyList> {
    quote type { u8 }
}
const fn bool_list() -> Code<TyList> {
    quote type { bool }
}
"#;

/// Asserts that `report` holds one error, `6-0003`, whose primary label is at
/// `mark` inside the first `context` of `source`, and at none of `elsewhere`.
fn assert_one_bound_error_at(
    report: &str,
    name: &str,
    source: &str,
    (context, mark): (&str, &str),
    elsewhere: &[(&str, &str)],
) {
    assert_eq!(error_codes(report), ["6-0003"], "{name}: {report}");
    let (line, column) = position_in(source, context, mark);
    let at = format!("{name}.fe:{line}:{column}");
    assert!(
        report.contains(&format!("┌─ {at}")),
        "{name}: the primary label is at {at}: {report}"
    );
    assert!(
        report.contains("for the derive requested at"),
        "{name}: the request is named: {report}"
    );
    for (context, mark) in elsewhere {
        let (line, column) = position_in(source, context, mark);
        let other = format!("{name}.fe:{line}:{column}");
        assert!(
            !report.contains(&format!("┌─ {other}")),
            "{name}: the label is not at {other}: {report}"
        );
    }
}

#[test]
fn an_error_after_a_list_splice_is_located_at_its_own_element() {
    // Whatever the splice before it expands to, nothing, one element or two, the
    // element after it is reported at its own text, in a tuple and in generic
    // arguments, and its neighbours stay where they were written.
    for (name, quote, spread) in [
        (
            "after_empty_tuple",
            "(${..ts}, <u8 as Name>::S, <bool as Name>::S)",
            "empty<TyList>()",
        ),
        (
            "after_empty_arguments",
            "Pair2<${..ts}, <u8 as Name>::S, <bool as Name>::S>",
            "empty<TyList>()",
        ),
        (
            "after_one_tuple",
            "(${..ts}, <u8 as Name>::S, <bool as Name>::S)",
            "append(empty<TyList>(), u8_list())",
        ),
        (
            "after_one_argument",
            "Pair2<${..ts}, <bool as Name>::S>",
            "u8_list()",
        ),
    ] {
        let source = format!(
            r#"{NAME_PRELUDE}impl Derive<trait Shape> for W {{
    const fn interface(_ ty: Type) -> Code<Item> {{
        let ts: Code<TyList> = {spread}
        quote {{ type S = {quote} }}
    }}
}}
struct R {{}}
impl Shape for R with (W)
"#
        );
        let mut db = new_db();
        let report = refused(&mut db, name, &source);
        let neighbours: Vec<(&str, &str)> = if quote.contains("<u8 as Name>::S") {
            vec![(quote, "<u8 as Name>::S")]
        } else {
            Vec::new()
        };
        assert_one_bound_error_at(
            &report,
            name,
            &source,
            (quote, "<bool as Name>::S"),
            &neighbours,
        );
    }
}

#[test]
fn an_error_in_an_element_of_a_spliced_list_is_located_at_the_text_that_wrote_it() {
    // Each element of the list is written by one of two helpers whose text
    // differs; the failing one is the second, so the error is at its text and not
    // at the first helper's. The list is built by nested `append`, spliced into a
    // tuple and into generic arguments, and also from a fragment that holds a list
    // splice of its own.
    let helpers = r#"
const fn first(_ h: Type) -> Code<TyList> {
    quote type { <${h} as Name>::S }
}
const fn second(_ h: Type) -> Code<TyList> {
    quote type { <${h} as Name>::S, <${h} as Name>::S }
}
const fn lead(_ rest: Code<TyList>) -> Code<TyList> {
    quote type { <u8 as Name>::S, ${..rest} }
}
"#;
    let u = "field_type(field(ty, 0))";
    let b = "field_type(field(ty, 1))";
    for (name, build, destination) in [
        (
            "spread_tuple",
            format!("append(first({u}), first({b}))"),
            "(${..ts})",
        ),
        (
            "spread_arguments",
            format!("append(first({u}), first({b}))"),
            "Pair2<${..ts}>",
        ),
        (
            "spread_nested_append",
            format!("append(append(first({u}), first({u})), append(first({b}), first({u})))"),
            "(${..ts}, u8)",
        ),
        (
            "spread_second_helper",
            format!("append(first({u}), second({b}))"),
            "(${..ts})",
        ),
        (
            "spread_inside_fragment",
            format!("lead(append(first({u}), first({b})))"),
            "(${..ts})",
        ),
    ] {
        let source = format!(
            r#"{NAME_PRELUDE}{helpers}impl Derive<trait Shape> for W {{
    const fn interface(ty: Type) -> Code<Item> {{
        let ts: Code<TyList> = {build}
        quote {{ type S = {destination} }}
    }}
}}
struct R {{ a: u8, b: bool }}
impl Shape for R with (W)
"#
        );
        let mut db = new_db();
        let report = refused(&mut db, name, &source);
        // `second` writes the text twice and a bool element fails at the first use
        // of each helper's own text; the one reported is the first failing element.
        let helper = if name == "spread_second_helper" {
            "second"
        } else {
            "first"
        };
        let context = format!(
            "const fn {helper}(_ h: Type) -> Code<TyList> {{\n    quote type {{ <${{h}} as Name>::S"
        );
        let other = if helper == "first" { "second" } else { "first" };
        let other_context = format!(
            "const fn {other}(_ h: Type) -> Code<TyList> {{\n    quote type {{ <${{h}} as Name>::S"
        );
        assert_eq!(error_codes(&report)[0], "6-0003", "{name}: {report}");
        let (line, column) = position_in(&source, &context, "<${h}");
        assert!(
            report.contains(&format!("┌─ {name}.fe:{line}:{column}")),
            "{name}: the primary label is at the authored text ({line}:{column}): {report}"
        );
        let (line, column) = position_in(&source, &other_context, "<${h}");
        assert!(
            !report.contains(&format!("┌─ {name}.fe:{line}:{column}")),
            "{name}: not at the other helper's text ({line}:{column}): {report}"
        );
    }
}

#[test]
fn ordinary_lists_keep_their_spans() {
    // Without a list splice an error is where the handwritten twin has it, in a
    // tuple and in generic arguments.
    let twin = r#"trait Name { type S }
impl Name for u8 { type S = u16 }
struct Pair2<A, B> { first: A, second: B }
trait Shape { type S }
struct R { a: u8, b: bool }
impl Shape for R {
    type S = (<u8 as Name>::S, <bool as Name>::S)
}
struct Q { a: u8, b: bool }
impl Shape for Q {
    type S = Pair2<<u8 as Name>::S, <bool as Name>::S>
}
"#;
    let mut db = new_db();
    let report = refused(&mut db, "ordinary_twin", twin);
    assert_eq!(error_codes(&report), ["6-0003", "6-0003"], "{report}");
    for context in [
        "(<u8 as Name>::S, <bool as Name>::S)",
        "Pair2<<u8 as Name>::S, <bool as Name>::S>",
    ] {
        let (line, column) = position_in(twin, context, "<bool as Name>::S");
        assert!(
            report.contains(&format!("┌─ ordinary_twin.fe:{line}:{column}")),
            "{report}"
        );
    }
}

#[test]
fn a_list_grown_with_inline_type_quotations_equals_the_handwritten_twin() {
    let source = r#"use core::derive::Derive
use core::meta::{Code, Item, TyList, Type, append, empty, field, field_count, field_type}

trait Shape { type S }
struct W {}
const fn tys(_ ty: Type) -> Code<TyList> {
    var list: Code<TyList> = empty<TyList>()
    var i: usize = 0
    while i < field_count(ty) {
        let h = field_type(field(ty, i))
        list = append(list, quote type { ${h} })
        i += 1
    }
    list
}
impl Derive<trait Shape> for W {
    const fn interface(_ ty: Type) -> Code<Item> {
        let ts = append(tys(ty), quote type { u16 })
        quote { type S = (${..ts}) }
    }
}
struct R { a: u8, b: bool }
impl Shape for R with (W)
const fn twin(_ x: <R as Shape>::S) -> (u8, bool, u16) { x }
"#;
    let mut db = new_db();
    accepted(&mut db, "inline_type_quotations", source);
}

const KIND_PRELUDE: &str = r#"use core::derive::Derive
use core::meta::{Code, Item, Ty, TyList, Type, append, empty, field, field_count, field_type, type_of}

struct Hk<F, U> where F: * -> * { val: F<U> }
struct Pair2<A, B> { first: A, second: B }
struct Q<A, F> where F: * -> * { a: A, f: F<u8> }
trait Shape { type S }

const fn one(_ t: Type) -> Code<TyList> {
    quote type { ${t} }
}

const fn tys(_ ty: Type) -> Code<TyList> {
    var list: Code<TyList> = empty<TyList>()
    var i: usize = 0
    while i < field_count(ty) {
        list = append(list, one(field_type(field(ty, i))))
        i += 1
    }
    list
}

const fn first(_ ty: Type) -> Type {
    field_type(field(ty, 0))
}

const fn at_star(_ t: Type) -> Code<Ty> {
    quote type { Pair2<${t}, u8> }
}
const fn at_constructor(_ t: Type) -> Code<Ty> {
    quote type { Hk<${t}, u8> }
}
const fn behind_list(_ ts: Code<TyList>, _ t: Type) -> Code<Ty> {
    quote type { Q<${..ts}, ${t}> }
}
const fn constructor_list(_ ts: Code<TyList>) -> Code<Ty> {
    quote type { Hk<${..ts}> }
}

struct AtStar {}
struct AtConstructor {}
struct Behind {}
struct Listed {}
impl Derive<trait Shape> for AtStar {
    const fn interface(_ ty: Type) -> Code<Item> {
        let t = at_star(first(ty))
        quote { type S = ${t} }
    }
}
impl Derive<trait Shape> for AtConstructor {
    const fn interface(_ ty: Type) -> Code<Item> {
        let t = at_constructor(first(ty))
        quote { type S = ${t} }
    }
}
impl Derive<trait Shape> for Behind {
    const fn interface(_ ty: Type) -> Code<Item> {
        let t = behind_list(tys(ty), type_of<u8>())
        quote { type S = ${t} }
    }
}
impl Derive<trait Shape> for Listed {
    const fn interface(_ ty: Type) -> Code<Item> {
        let t = constructor_list(tys(ty))
        quote { type S = ${t} }
    }
}
"#;

#[test]
fn a_splice_is_held_to_the_kind_its_position_needs_and_not_to_one_fixed_kind() {
    // The helper `at_constructor` is accepted where it is written, used or not, and
    // `at_star` with the same kind of value is accepted and equals its twin.
    let source = format!(
        r#"{KIND_PRELUDE}
struct R {{ a: u8 }}
impl Shape for R with (AtStar)
const fn twin(_ x: own <R as Shape>::S) -> Pair2<u8, u8> {{ x }}
"#
    );
    let mut db = new_db();
    accepted(&mut db, "position_star", &source);

    // Used at a constructor position with a value of kind `*`, it is refused once,
    // at the splice, with the kinds the handwritten twin `Hk<u8, u8>` names.
    let source = format!(
        r#"{KIND_PRELUDE}
struct R {{ a: u8 }}
impl Shape for R with (AtConstructor)
"#
    );
    let mut db = new_db();
    let report = refused(&mut db, "position_constructor", &source);
    assert_eq!(report.matches("error[19-0000]").count(), 1, "{report}");
    assert!(
        report.contains("expected `(* -> *)` kind, but `${t}` has `*` kind"),
        "{report}"
    );
    let handwritten = r#"struct Hk<F, U> where F: * -> * { val: F<U> }
trait Shape { type S }
struct R { a: u8 }
impl Shape for R { type S = Hk<u8, u8> }
"#;
    let mut db = new_db();
    let twin = refused(&mut db, "position_constructor_twin", handwritten);
    assert_eq!(error_codes(&twin), ["3-0001"], "{twin}");
    assert!(
        twin.contains("expected `(* -> *)` kind, but `u8` has `*` kind"),
        "{twin}"
    );
}

#[test]
fn the_position_after_a_list_splice_is_resolved_when_the_list_is_known() {
    // `Q<${..ts}, ${t}>`: `${t}` stands at place 0 of `Q`, which takes a `*`, when
    // the list is empty, and at place 1, which takes a constructor, when it has one
    // type. The same splice is accepted for one list and refused for the other.
    let one = format!(
        r#"{KIND_PRELUDE}
struct R {{ a: u8 }}
impl Shape for R with (Behind)
"#
    );
    let mut db = new_db();
    let report = refused(&mut db, "after_list_one", &one);
    assert_eq!(report.matches("error[19-0000]").count(), 1, "{report}");
    assert!(
        report.contains("expected `(* -> *)` kind, but `${t}` has `*` kind"),
        "{report}"
    );

    let none = format!(
        r#"{KIND_PRELUDE}
struct R {{}}
impl Shape for R with (Behind)
"#
    );
    let mut db = new_db();
    let report = refused(&mut db, "after_list_none", &none);
    assert!(
        !report.contains("19-0000"),
        "the splice fits place 0, and the arity is judged where it is spliced: {report}"
    );
}

#[test]
fn a_list_splice_is_held_to_the_kind_of_each_place_it_covers() {
    // `Hk<${..ts}>` with two types: the first stands where a constructor is taken.
    let source = format!(
        r#"{KIND_PRELUDE}
struct R {{ a: u8, b: bool }}
impl Shape for R with (Listed)
"#
    );
    let mut db = new_db();
    let report = refused(&mut db, "list_places", &source);
    assert_eq!(report.matches("error[19-0000]").count(), 1, "{report}");
    assert!(
        report.contains("expected `(* -> *)` kind, but element 1 of `${..ts}` has `*` kind"),
        "{report}"
    );
}

const PREFIX_PRELUDE: &str = r#"
const fn bad_prefix(_ ts: Code<TyList>) -> Code<Ty> {
    quote type { Pair2<Option, ${..ts}> }
}
struct BadPrefix {}
impl Derive<trait Shape> for BadPrefix {
    const fn interface(_ ty: Type) -> Code<Item> {
        let t = bad_prefix(tys(ty))
        quote { type S = ${t} }
    }
}
"#;

#[test]
fn a_wrong_argument_before_a_list_splice_is_refused_once_at_the_quotation_as_the_twin_is() {
    // Unused: the helper has no caller. The twin is the handwritten application.
    let source = format!("{PAIR_PRELUDE}{PREFIX_PRELUDE}");
    let mut db = new_db();
    let report = refused(&mut db, "wrong_prefix_unused", &source);
    let handwritten = r#"struct Pair2<A, B> { first: A, second: B }
struct T { a: Pair2<Option, u8> }
"#;
    let mut db = new_db();
    let twin = refused(&mut db, "wrong_prefix_unused_twin", handwritten);
    assert_eq!(
        error_codes(&report),
        error_codes(&twin),
        "{report}\n--- twin\n{twin}"
    );
    assert_eq!(error_codes(&report), ["3-0001"], "{report}");
    assert!(
        report.contains("`Option` has `(* -> *)` kind")
            && twin.contains("`Option` has `(* -> *)` kind"),
        "{report}\n--- twin\n{twin}"
    );
    assert!(
        !report.contains("requested at"),
        "a writer error names no request: {report}"
    );
}

#[test]
fn a_wrong_argument_before_a_list_splice_is_refused_once_however_many_requests_use_it() {
    let source = format!(
        r#"{PAIR_PRELUDE}{PREFIX_PRELUDE}
struct First {{ a: u8 }}
struct Second {{ a: u16, b: bool }}
impl Shape for First with (BadPrefix)
impl Shape for Second with (BadPrefix)
"#
    );
    let mut db = new_db();
    let report = refused(&mut db, "wrong_prefix_repeated", &source);
    assert_eq!(report.matches("error[3-0001]").count(), 1, "{report}");
    assert!(!report.contains("19-0000"), "{report}");
}

#[test]
fn the_final_arity_and_the_result_kind_are_judged_at_the_destination_as_the_twin_is() {
    // `Pair2<u8, ${..ts}>` is judged for what the list makes of it where it is spliced:
    // no type leaves the partial application `Pair2<u8>` (result kind), two types give
    // `Pair2<u8, u8, u8>` (arity). Each is the twin's code, once, with the request named.
    for (fields, twin) in [("", "Pair2<u8>"), ("a: u8, b: u8", "Pair2<u8, u8, u8>")] {
        let source = format!(
            r#"{PAIR_PRELUDE}
struct R {{ {fields} }}
impl Shape for R with (Leading)
"#
        );
        let mut db = new_db();
        let report = refused(&mut db, "expanded_at_destination", &source);
        let handwritten = format!(
            r#"struct Pair2<A, B> {{ first: A, second: B }}
trait Shape {{ type S }}
struct R {{ {fields} }}
impl Shape for R {{ type S = {twin} }}
"#
        );
        let mut db = new_db();
        let expected = refused(&mut db, "expanded_at_destination_twin", &handwritten);
        assert_eq!(
            error_codes(&report),
            error_codes(&expected),
            "`{twin}`\n{report}\n--- twin\n{expected}"
        );
        assert_eq!(error_codes(&report).len(), 1, "`{twin}`: {report}");
        assert!(!report.contains("19-0000"), "`{twin}`: {report}");
        assert!(
            report.contains("for the derive requested at"),
            "the request is named, `{twin}`: {report}"
        );
    }
}

#[test]
fn the_writer_error_before_a_list_splice_is_one_error_at_the_quotation_unused_or_requested() {
    // The same quotation with no request, one request and two requests. The error
    // belongs to the quotation and not to a request: one `3-0001` on the line that
    // wrote `Option`, and no request named, whatever the number of requests.
    let requests = [
        ("no_request", ""),
        (
            "one_request",
            "struct First { a: u8 }\nimpl Shape for First with (BadPrefix)\n",
        ),
        (
            "two_requests",
            "struct First { a: u8 }\nstruct Second { a: u16, b: bool }\nimpl Shape for First with (BadPrefix)\nimpl Shape for Second with (BadPrefix)\n",
        ),
    ];
    for (name, tail) in requests {
        let source = format!("{PAIR_PRELUDE}{PREFIX_PRELUDE}{tail}");
        let mut db = new_db();
        let report = refused(&mut db, name, &source);
        assert_eq!(error_codes(&report), ["3-0001"], "{name}: {report}");
        let (line, _) = position_in(&source, "quote type { Pair2<Option, ${..ts}> }", "Pair2");
        assert!(
            report.contains(&format!("{name}.fe:{line}:")),
            "{name}: the error is on line {line}, where the quotation is written: {report}"
        );
        assert!(
            report.contains("`Option` has `(* -> *)` kind"),
            "{name}: {report}"
        );
        assert!(
            !report.contains("requested at"),
            "{name}: a writer error names no request: {report}"
        );
    }
}

#[test]
fn an_element_expanded_after_a_written_prefix_is_located_at_its_own_text_as_the_twin_is() {
    // The quotation writes `Pair2<u8, ${..ts}>`, a prefix that is fine and a list
    // splice. The list holds one element, written by another helper, that fails at
    // the destination. The error is at that element's own text, once, with the
    // request named, and not at the quotation that holds the splice. The twin is
    // the same application written by hand.
    let source = format!(
        r#"{NAME_PRELUDE}const fn bad_element(_ h: Type) -> Code<TyList> {{
    quote type {{ <${{h}} as Name>::S }}
}}
const fn prefixed(_ ts: Code<TyList>) -> Code<Ty> {{
    quote type {{ Pair2<u8, ${{..ts}}> }}
}}
impl Derive<trait Shape> for W {{
    const fn interface(_ ty: Type) -> Code<Item> {{
        let t = prefixed(bad_element(field_type(field(ty, 1))))
        quote {{ type S = ${{t}} }}
    }}
}}
struct R {{ a: u8, b: bool }}
impl Shape for R with (W)
"#
    );
    let name = "expanded_after_prefix";
    let mut db = new_db();
    let report = refused(&mut db, name, &source);
    assert_one_bound_error_at(
        &report,
        name,
        &source,
        (
            "const fn bad_element(_ h: Type) -> Code<TyList> {\n    quote type { <${h} as Name>::S",
            "<${h}",
        ),
        &[("quote type { Pair2<u8, ${..ts}> }", "Pair2<u8, ${..ts}>")],
    );
    let twin = r#"trait Name { type S }
impl Name for u8 { type S = u16 }
struct Pair2<A, B> { first: A, second: B }
trait Shape { type S }
struct R { a: u8, b: bool }
impl Shape for R { type S = Pair2<u8, <bool as Name>::S> }
"#;
    let mut db = new_db();
    let expected = refused(&mut db, "expanded_after_prefix_twin", twin);
    assert_eq!(
        error_codes(&report),
        error_codes(&expected),
        "{report}\n--- twin\n{expected}"
    );
}

#[test]
fn an_expanded_arity_error_is_one_error_for_each_request_that_expands_it() {
    // What the list makes of `Pair2<u8, ${..ts}>` is judged at each destination, so
    // each request that gives too many elements is one error with its own request
    // named, and a request that gives one element is no error. The writer judged
    // the prefix once; the destination judges the expansion once per request.
    let twin = r#"struct Pair2<A, B> { first: A, second: B }
trait Shape { type S }
struct T { a: u8, b: u8 }
impl Shape for T { type S = Pair2<u8, u8, u8> }
"#;
    let mut db = new_db();
    let twin_report = refused(&mut db, "expanded_arity_twin", twin);
    let twin_codes = error_codes(&twin_report);
    assert_eq!(twin_codes.len(), 1, "{twin_report}");

    let record = |name: &str, count: usize| {
        let fields = (0..count)
            .map(|index| format!("f{index}: u8"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("struct {name} {{ {fields} }}\nimpl Shape for {name} with (Leading)\n")
    };
    // Each record has `count` fields, so the list holds `count` elements and the
    // application has `count + 1` arguments: one is fine, two or more are too many.
    for (name, records, errors) in [
        ("one_good_one_bad", [("Good", 1), ("Bad", 2)].as_slice(), 1),
        ("two_bad", [("BadA", 2), ("BadB", 3)].as_slice(), 2),
    ] {
        let mut source = format!("{PAIR_PRELUDE}\n");
        for (record_name, count) in records {
            source.push_str(&record(record_name, *count));
        }
        let mut db = new_db();
        let report = refused(&mut db, name, &source);
        assert_eq!(error_codes(&report).len(), errors, "{name}: {report}");
        assert!(
            error_codes(&report)
                .iter()
                .all(|code| twin_codes == [*code]),
            "{name}: every error is the twin's: {report}\n--- twin\n{twin_report}"
        );
        assert_eq!(
            report.matches("for the derive requested at").count(),
            errors,
            "{name}: one request note for each error: {report}"
        );
        assert!(!report.contains("19-0000"), "{name}: {report}");
    }

    // The control: the one request that is fine is accepted.
    let source = format!("{PAIR_PRELUDE}\n{}", record("Good", 1));
    let mut db = new_db();
    accepted(&mut db, "one_good", &source);
}

/// The source text from the primary label of the first error of `report` in the
/// file `name` to the end of its line.
fn label_text(report: &str, name: &str, source: &str) -> String {
    let marker = format!("┌─ {name}.fe:");
    let at = report
        .find(&marker)
        .unwrap_or_else(|| panic!("`{name}` has a label: {report}"))
        + marker.len();
    let mut parts = report[at..].split(|c: char| !c.is_ascii_digit());
    let line: usize = parts.next().and_then(|n| n.parse().ok()).expect("a line");
    let column: usize = parts.next().and_then(|n| n.parse().ok()).expect("a column");
    source
        .lines()
        .nth(line - 1)
        .expect("the line is in the source")
        .chars()
        .skip(column - 1)
        .collect()
}

#[test]
fn a_parameter_of_the_wrong_kind_before_a_list_splice_is_refused_once_at_the_quotation_as_the_twin_is()
 {
    // The declared kind of a helper's parameter is judged at its position in the
    // written prefix, beside a list splice as without one, used or not. The twin is
    // the handwritten application over a parameter of the same declared kind.
    for (name, written, twin_written) in [
        ("kind_beside_spread", "Pair2<F, ${..ts}>", "Pair2<F, u8>"),
        ("kind_without_spread", "Pair2<F, u8>", "Pair2<F, u8>"),
    ] {
        let helper = format!(
            "const fn bad<F: * -> *>(_ ts: Code<TyList>) -> Code<Ty> {{\n    quote type {{ {written} }}\n}}\n"
        );
        let used = r#"struct BadF {}
impl Derive<trait Shape> for BadF {
    const fn interface(_ ty: Type) -> Code<Item> {
        let t = bad<Option>(tys(ty))
        quote { type S = ${t} }
    }
}
struct First { a: u8 }
struct Second { a: u16, b: bool }
impl Shape for First with (BadF)
impl Shape for Second with (BadF)
"#;
        let twin = format!(
            "struct Pair2<A, B> {{ first: A, second: B }}\nstruct T<F> where F: * -> * {{ a: {twin_written} }}\n"
        );
        let mut db = new_db();
        let expected = refused(&mut db, "kind_twin", &twin);
        assert_eq!(error_codes(&expected), ["3-0001"], "{name}: {expected}");
        for (case, tail) in [("unused", ""), ("used_twice", used)] {
            let source = format!("{KIND_PRELUDE}{helper}{tail}");
            let label = format!("{name}_{case}");
            let mut db = new_db();
            let report = refused(&mut db, &label, &source);
            assert_eq!(
                error_codes(&report),
                error_codes(&expected),
                "{label}: {report}\n--- twin\n{expected}"
            );
            assert!(
                report.contains("`F` has `(* -> *)` kind"),
                "{label}: {report}"
            );
            let (line, _) = position_in(&source, &format!("quote type {{ {written} }}"), "quote");
            assert!(
                report.contains(&format!("{label}.fe:{line}:")),
                "{label}: the error is on line {line}, where the quotation is written: {report}"
            );
            assert!(
                !report.contains("requested at"),
                "{label}: a writer error names no request: {report}"
            );
        }
    }
}

#[test]
fn a_constructor_parameter_is_a_valid_argument_of_a_constructor_position_as_the_twin_has_it() {
    // `F: * -> *` is a valid first argument of `Hk`, beside a list splice and
    // without one. It is not a standalone fragment: the whole type is `*`. The twin
    // is `Hk<Option, u8>`, and a twin that is wrong must be refused, so the
    // instantiation's argument is what the fragment holds.
    for (name, written) in [
        ("constructor_plain", "Hk<F, u8>"),
        ("constructor_beside_spread", "Hk<F, ${..ts}>"),
    ] {
        let source = format!(
            r#"{KIND_PRELUDE}
const fn with_f<F: * -> *>(_ ts: Code<TyList>) -> Code<Ty> {{
    quote type {{ {written} }}
}}
struct WithOption {{}}
impl Derive<trait Shape> for WithOption {{
    const fn interface(_ ty: Type) -> Code<Item> {{
        let t = with_f<Option>(tys(ty))
        quote {{ type S = ${{t}} }}
    }}
}}
struct R {{ a: u8 }}
impl Shape for R with (WithOption)
const fn twin(_ x: own <R as Shape>::S) -> Hk<Option, u8> {{ x }}
"#
        );
        let mut db = new_db();
        accepted(&mut db, name, &source);
        let wrong = source.replace("-> Hk<Option, u8>", "-> Hk<Option, u16>");
        let mut db = new_db();
        let report = refused(&mut db, &format!("{name}_wrong"), &wrong);
        assert_eq!(error_codes(&report), ["8-0000"], "{name}: {report}");

        // Unused: the helper alone is accepted where it is written.
        let unused = format!(
            r#"{KIND_PRELUDE}
const fn with_f<F: * -> *>(_ ts: Code<TyList>) -> Code<Ty> {{
    quote type {{ {written} }}
}}
struct R {{ a: u8 }}
impl Shape for R with (AtStar)
"#
        );
        let mut db = new_db();
        accepted(&mut db, &format!("{name}_unused"), &unused);
    }

    // The same helper over a parameter that has no constructor kind agrees with its
    // twin, whatever the twin says: both are accepted or both refused alike.
    for (name, written) in [
        ("plain_param_plain", "Hk<F, u8>"),
        ("plain_param_beside_spread", "Hk<F, ${..ts}>"),
    ] {
        let source = format!(
            "{KIND_PRELUDE}const fn with_f<F>(_ ts: Code<TyList>) -> Code<Ty> {{\n    quote type {{ {written} }}\n}}\n"
        );
        let mut db = new_db();
        let report = refused_or_empty(&mut db, name, &source);
        let twin = "struct Hk<F, U> where F: * -> * { val: F<U> }\nstruct T<F> { a: Hk<F, u8> }\n";
        let mut db = new_db();
        let expected = refused_or_empty(&mut db, "plain_param_twin", twin);
        assert_eq!(
            error_codes(&report),
            error_codes(&expected),
            "{name}: {report}\n--- twin\n{expected}"
        );
    }
}

/// The report of a source with no request, empty when it is accepted.
fn refused_or_empty(db: &mut DriverDataBase, name: &str, source: &str) -> String {
    let file = load(db, name, source);
    match prepare_file(db, file) {
        Err(err) => err.located(db),
        Ok(_) => diagnostics(db, file),
    }
}

#[test]
fn a_whole_type_error_of_an_expansion_is_where_the_twin_has_it_and_an_element_error_is_at_the_element()
 {
    // The arity and the result kind of `Pair2<u8, ${..ts}>` belong to the whole
    // written type: the label of the twin is at the start of `Pair2<u8>` or
    // `Pair2<u8, u8, u8>`, and the generated program has its label at the start of
    // the type the quotation wrote. An error of one element is at the text that
    // wrote that element, and not at the whole type (see
    // `an_element_expanded_after_a_written_prefix_is_located_at_its_own_text_as_the_twin_is`).
    for (fields, twin_type) in [("", "Pair2<u8>"), ("a: u8, b: u8", "Pair2<u8, u8, u8>")] {
        let source = format!(
            r#"{PAIR_PRELUDE}
struct R {{ {fields} }}
impl Shape for R with (Leading)
"#
        );
        let mut db = new_db();
        let report = refused(&mut db, "whole_type", &source);
        let twin = format!(
            r#"struct Pair2<A, B> {{ first: A, second: B }}
trait Shape {{ type S }}
struct R {{ {fields} }}
impl Shape for R {{ type S = {twin_type} }}
"#
        );
        let mut db = new_db();
        let expected = refused(&mut db, "whole_type_twin", &twin);
        assert!(
            label_text(&expected, "whole_type_twin", &twin).starts_with(twin_type),
            "the twin's label is at the whole type `{twin_type}`: {expected}"
        );
        assert!(
            label_text(&report, "whole_type", &source).starts_with("Pair2<u8, ${..ts}>"),
            "the label is at the whole written type: {report}"
        );
    }
}

#[test]
fn spread_in_array_literals_preserves_order_and_empty_lists() {
    let source = r#"
use core::meta::{Code, Generate, Init, Item, empty, push_init}
struct Writer {}
impl Generate for Writer {
    const fn generate() -> Code<Item> {
        let none = empty<Init>()
        let one = push_init(none, quote { 1 })
        let both = push_init(one, quote { 2 })
        quote {
            pub const fn zero() -> [u32;0] { [${..none}] }
            pub const fn values() -> [u32;5] { [${..one}, 3, ${..none}, ${..both}, 4,] }
        }
    }
}
pub mod generated with (Writer)
const fn made() -> bool {
    let values = generated::values()
    values[0] == 1 && values[1] == 3 && values[2] == 1 && values[3] == 2 && values[4] == 4
}
"#;
    let mut db = new_db();
    let file = accepted(&mut db, "array_spread", source);
    assert_eq!(eval(&db, file, "made"), "true");
    let wrong = source
        .replace(
            "let none = empty<Init>()",
            "let none = empty<Init>()\nlet bad = quote { 1 }",
        )
        .replace("[${..none}]", "[${..bad}]");
    let report = refused(&mut db, "array_wrong_kind", &wrong);
    assert!(report.contains("Code<Init>"), "{report}");
}

#[test]
fn spread_cannot_supply_an_array_repeat_operand() {
    for expr in ["[${..xs}; 2]", "[0; ${..xs}]"] {
        let source = format!("const fn bad() {{ let a = quote {{ {expr} }} }}");
        let (_, errors) = parser::parse_source_file(&source, parser::RecoveryMode::Recover);
        assert!(!errors.is_empty(), "{source}");
    }
}
