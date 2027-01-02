use std::fmt::Write;
use std::time::Instant;

use camino::Utf8PathBuf;
use fe_hir::analysis::initialize_analysis_pass;
use fe_hir::analysis::semantic::{
    SemanticAccessAnalysisPass, collect_blocked_semantic_bodies, identity_semantic_instance_key,
};
use fe_hir::analysis::ty::ty_check::{
    BodyOwner, CheckerMetrics, SmirLoweringIssue, check_func_body, set_checker_metrics_enabled,
    take_checker_metrics,
};
use fe_hir::hir_def::ExprId;
use fe_hir::span::LazySpan;
use fe_hir::test_db::{HirAnalysisTestDb, find_func, format_diagnostics};

struct MetricsGuard;

impl MetricsGuard {
    fn start() -> Self {
        take_checker_metrics();
        set_checker_metrics_enabled(true);
        Self
    }
}

impl Drop for MetricsGuard {
    fn drop(&mut self) {
        set_checker_metrics_enabled(false);
        let _ = take_checker_metrics();
    }
}

fn measure_func_body(source: &str, name: &str, func_name: &str) -> (CheckerMetrics, usize) {
    let mut owned = HirAnalysisTestDb::default();
    let file = owned.new_stand_alone(Utf8PathBuf::from(format!("{name}.fe")), source);
    let (module, _) = owned.top_mod(file);
    let func = find_func(&owned, module, func_name);
    let body = func.body(&owned).expect("func body");
    let expr_count = body.exprs(&owned).len();
    let _guard = MetricsGuard::start();
    let _ = check_func_body(&owned, func);
    let metrics = take_checker_metrics();
    (metrics, expr_count)
}

fn run_full_diags(case: &str, source: &str) -> String {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(Utf8PathBuf::from(format!("{case}.fe")), source);
    let (module, _) = db.top_mod(file);
    let mut passes = initialize_analysis_pass();
    passes.add_module_pass("SemanticAccess", Box::new(SemanticAccessAnalysisPass));
    let diags = passes.run_on_module(&db, module);
    format_diagnostics(&db, &diags)
}

fn check_clean(case: &str, source: &str) {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(Utf8PathBuf::from(format!("{case}.fe")), source);
    let (module, _) = db.top_mod(file);
    let mut passes = initialize_analysis_pass();
    passes.add_module_pass("SemanticAccess", Box::new(SemanticAccessAnalysisPass));
    let diags = passes.run_on_module(&db, module);
    let text = format_diagnostics(&db, &diags);
    let blocked = collect_blocked_semantic_bodies(&db, module);
    assert!(
        !text.contains("error[") && blocked.is_empty(),
        "{case}: unexpected diagnostics or blocked bodies (blocked={}):\n{text}",
        blocked.len()
    );
}

fn check_clean_type_only(case: &str, source: &str) {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(Utf8PathBuf::from(format!("{case}.fe")), source);
    let (module, _) = db.top_mod(file);
    let mut passes = initialize_analysis_pass();
    let diags = passes.run_on_module(&db, module);
    let text = format_diagnostics(&db, &diags);
    assert!(
        !text.contains("error["),
        "{case}: unexpected type-check diagnostics:\n{text}"
    );
}

fn find_expr_by_source(
    db: &HirAnalysisTestDb,
    body: fe_hir::hir_def::Body<'_>,
    source: &str,
    snippet: &str,
) -> ExprId {
    let start = source.find(snippet).expect("snippet not found");
    let range = start..start + snippet.len();
    body.exprs(db)
        .keys()
        .find(|e| {
            e.span(body)
                .resolve(db)
                .is_some_and(|span| std::ops::Range::<usize>::from(span.range) == range)
        })
        .expect("matching expr")
}

fn check_admission_case(
    case: &str,
    source: &str,
    call_site: &str,
    expect_admitted: bool,
    expected_diag: Option<&str>,
    reject_16_0004: bool,
) {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(Utf8PathBuf::from(format!("{case}.fe")), source);
    let (module, _) = db.top_mod(file);
    let mut passes = initialize_analysis_pass();
    passes.add_module_pass("SemanticAccess", Box::new(SemanticAccessAnalysisPass));
    let diags = passes.run_on_module(&db, module);
    let text = format_diagnostics(&db, &diags);
    if let Some(needle) = expected_diag {
        assert!(
            text.contains(needle),
            "{case}: expected diagnostic containing {needle:?}, got:\n{text}"
        );
    }
    if reject_16_0004 {
        assert!(
            !text.contains("error[16-0004]"),
            "{case}: unexpected 16-0004:\n{text}"
        );
    }
    let func = find_func(&db, module, "exercise");
    let key = identity_semantic_instance_key(&db, BodyOwner::Func(func, None));
    let typed = key.typed_body(&db);
    let body = typed.body().expect("body");
    let expr = find_expr_by_source(&db, body, source, call_site);
    let blocked = collect_blocked_semantic_bodies(&db, module);
    if expect_admitted {
        assert!(
            !text.contains("error[") && blocked.is_empty(),
            "{case}: expected clean admission (blocked={}):\n{text}",
            blocked.len()
        );
        assert!(
            typed.semantic_expr_lowering(expr).is_some(),
            "{case}: admitted call must have a lowering plan"
        );
    } else {
        assert!(
            typed.semantic_expr_lowering(expr).is_none(),
            "{case}: rejected call must have no lowering plan"
        );
        assert!(
            blocked.iter().any(|b| {
                b.instance.key(&db) == key
                    && b.causes
                        .iter()
                        .any(|c| matches!(*c, SmirLoweringIssue::InvalidExpr(id) if id == expr))
            }),
            "{case}: expected InvalidExpr for rejected call {call_site:?}"
        );
    }
}

fn replay_compare9_source(kind: &str, n: usize) -> String {
    let mut source = String::from(
        r#"
struct W<T> { v: T }
trait Inspect {
    type Out
    fn get(self) -> Self::Out
}
impl Inspect for W<u8> {
    type Out = [u8; 1]
    fn get(self) -> [u8; 1] { [1] }
}
impl Inspect for W<u256> {
    type Out = u16
    fn get(self) -> u16 { 2 }
}
fn same<T>(_ x: T, _ y: T) {}
fn exercise() -> u8 {
"#,
    );
    for i in 0..n {
        let annotation = if kind == "early" { ": u8" } else { "" };
        writeln!(
            source,
            "    let n{i}{annotation} = 5\n    let a{i} = W {{ v: n{i} }}.get()\n    let r{i} = a{i}[0]"
        )
        .unwrap();
    }
    for i in (1..n).rev() {
        if kind == "chain" {
            writeln!(source, "    same(n{i}, r{})", i - 1).unwrap();
        } else {
            writeln!(source, "    let chosen{i}: u8 = n{i}").unwrap();
        }
    }
    writeln!(source, "    let chosen0: u8 = n0\n    r{}\n}}", n - 1).unwrap();
    source
}

#[test]
fn early_and_late_inspect_word_once() {
    let early_src = r#"
struct W<T> { v: T }
trait Inspect {
    fn inspect(self, _ x: u256) -> u256
    fn bytes(self, _ b: [u8; 2]) -> u256
}
impl Inspect for W<u256> {
    fn inspect(self, _ x: u256) -> u256 { x }
    fn bytes(self, _ b: [u8; 2]) -> u256 { b[0] as u256 }
}
impl Inspect for W<u8> {
    fn inspect(self, _ x: u256) -> u256 { x + 1 }
    fn bytes(self, _ b: [u8; 2]) -> u256 { b[1] as u256 }
}
fn word() -> u256 { 7 }
fn exercise() -> u256 {
    let x = 5
    let local: u256 = 1
    let a = W { v: x }.inspect(word())
    let b = W { v: x }.inspect({ word() })
    let c = {
        let local: u256 = 2
        W { v: x }.inspect(local)
    }
    let d = W { v: x }.bytes([1; 2])
    let e: u256 = W { v: x }.inspect(local)
    let _: u256 = x
    a + b + c + d + e
}
"#;
    check_clean("ec_early_inspect", early_src);
    let (m, exprs) = measure_func_body(early_src, "ec_early_inspect_m", "exercise");
    // 1 pass for `exercise` + 1 pass for `[1; 2]`'s anon-const length body.
    assert_eq!(m.body_passes, 2, "expected 1 fn + 1 anon-const pass: {m:?}");
    assert!(
        m.expr_visits <= exprs + 1,
        "expected expr_visits ({}) <= exprs+1 ({}): {m:?}",
        m.expr_visits,
        exprs + 1
    );

    let late_init_src = r#"
struct Inspector {}
impl Inspector {
    fn inspect(self, _ x: u256) -> u256 { x }
    fn bytes(self, _ b: [u8; 2]) -> u256 { b[0] as u256 }
}
struct Boxed<T> { v: T }
trait Get {
    type Out
    fn get(self) -> Self::Out
}
impl Get for Boxed<u8> {
    type Out = Inspector
    fn get(self) -> Inspector { Inspector {} }
}
impl Get for Boxed<u256> {
    type Out = u16
    fn get(self) -> u16 { 0 }
}
fn word() -> u256 { 7 }
fn exercise() -> u256 {
    let k = 5
    let r = Boxed { v: k }.get()
    let local: u256 = 1
    let a = r.inspect(word())
    let b = r.inspect({ word() })
    let c = {
        let local: u256 = 2
        r.inspect(local)
    }
    let d = r.bytes([1; 2])
    let e = r.inspect(local)
    let _: u8 = k
    a + b + c + d + e
}
"#;
    check_clean("ec_late_init_inspect", late_init_src);
    let (m2, exprs2) = measure_func_body(late_init_src, "ec_late_init_inspect_m", "exercise");
    // 1 pass for `exercise` + 1 pass for `[1; 2]`'s anon-const length body.
    assert_eq!(
        m2.body_passes, 2,
        "expected 1 fn + 1 anon-const pass: {m2:?}"
    );
    assert!(
        m2.expr_visits <= exprs2 + 1,
        "expected expr_visits ({}) <= exprs2+1 ({}): {m2:?}",
        m2.expr_visits,
        exprs2 + 1
    );

    let late_var_src = r#"
struct Inspector {}
impl Inspector {
    fn inspect(self, _ x: u256) -> u256 { x }
}
fn word() -> u256 { 7 }
fn exercise() -> u256 {
    var r
    let n = r.inspect(word())
    r = Inspector {}
    n
}
"#;
    check_clean_type_only("ec_late_var_inspect", late_var_src);
    let (m3, exprs3) = measure_func_body(late_var_src, "ec_late_var_inspect_m", "exercise");
    assert_eq!(m3.body_passes, 1);
    assert!(m3.expr_visits <= exprs3, "metrics={m3:?} exprs={exprs3}");
}

#[test]
fn early_and_late_callback_and_nested_capture() {
    check_clean(
        "ec_callbacks",
        r#"
struct Item { id: u256 }
trait Apply {
    fn apply<F: Fn(Item) -> u256>(self, _ f: F) -> u256 uses F::E
    fn fold<F: Fn(u256, Item) -> u256>(self, _ init: u256, _ f: F) -> u256 uses F::E
}
struct W<T> { v: T }
impl Apply for W<u256> {
    fn apply<F: Fn(Item) -> u256>(self, _ f: F) -> u256 uses F::E { f(Item { id: 1 }) }
    fn fold<F: Fn(u256, Item) -> u256>(self, _ init: u256, _ f: F) -> u256 uses F::E {
        f(init, Item { id: 2 })
    }
}
impl Apply for W<u8> {
    fn apply<F: Fn(Item) -> u256>(self, _ f: F) -> u256 uses F::E { f(Item { id: 3 }) }
    fn fold<F: Fn(u256, Item) -> u256>(self, _ init: u256, _ f: F) -> u256 uses F::E {
        f(init, Item { id: 4 })
    }
}
struct Runner {}
impl Runner {
    fn apply<F: Fn(Item) -> u256>(self, _ f: F) -> u256 uses F::E { f(Item { id: 5 }) }
}
trait GetRunner {
    type Out
    fn get_runner(self) -> Self::Out
}
impl GetRunner for W<u8> {
    type Out = Runner
    fn get_runner(self) -> Runner { Runner {} }
}
impl GetRunner for W<u16> {
    type Out = u16
    fn get_runner(self) -> u16 { 0 }
}
fn exercise() -> u256 {
    let x = 5
    let offset: u256 = 10
    let a = W { v: x }.apply(|item| item.id)
    let b = W { v: x }.apply(|item: Item| item.id)
    let c = W { v: x }.fold(0, |acc, item| acc + item.id)
    let run = || W { v: x }.apply(|item| item.id + offset)
    let _: u256 = x
    let k = 1
    let r = W { v: k }.get_runner()
    let d = r.apply(|item| item.id)
    let _: u8 = k
    a + b + c + run() + d
}
"#,
    );
}

#[test]
fn shared_receiver_and_label_admission() {
    check_admission_case(
        "ec_direct_shared",
        r#"
struct Counter { n: u256 }
impl Counter {
    fn bump(mut self) { self.n += 1 }
}
fn exercise(_ r: Counter) {
    r.bump()
}
"#,
        "r.bump()",
        false,
        Some("`r` does not provide mutable access"),
        true,
    );
    check_admission_case(
        "ec_ref_block_shared",
        r#"
struct Counter { n: u256 }
impl Counter {
    fn bump(mut self) { self.n += 1 }
}
fn exercise(_ w: Counter) {
    { ref w }.bump()
}
"#,
        "{ ref w }.bump()",
        false,
        Some("`w` does not provide mutable access"),
        true,
    );
    check_admission_case(
        "ec_maybe_mut_shared",
        r#"
struct Cell { v: u256 }
impl Cell {
    fn at(mut? self) -> mut? u256 { mut? self.v }
}
fn exercise(_ c: Cell) {
    let x = mut c.at()
    x = 1
}
"#,
        "c.at()",
        false,
        Some("error[8-0066]"),
        true,
    );
    check_admission_case(
        "ec_maybe_mut_block_shared",
        r#"
struct Cell { v: u256, y: u256 }
impl Cell {
    fn both(mut? self) -> (mut? u256, mut? u256) { (mut? self.v, mut? self.y) }
}
fn exercise(_ c: Cell) {
    let (mut x, y) = { c.both() }
    x = y
}
"#,
        "c.both()",
        false,
        Some("error[8-0066]"),
        true,
    );
    check_admission_case(
        "ec_missing_label",
        r#"
fn consume(label: u256) {}
fn exercise() {
    consume(1)
}
"#,
        "consume(1)",
        false,
        Some("label"),
        true,
    );
    check_admission_case(
        "ec_late_ref_local",
        r#"
struct Counter { n: u256 }
impl Counter {
    fn bump(mut self) { self.n += 1 }
}
fn exercise() {
    var x
    let r = ref x
    r.bump()
    x = Counter { n: 0 }
}
"#,
        "r.bump()",
        false,
        Some("`r` does not provide mutable access"),
        true,
    );
    check_admission_case(
        "ec_late_ref_block",
        r#"
struct Counter { n: u256 }
impl Counter {
    fn bump(mut self) { self.n += 1 }
}
fn exercise() {
    var x
    { ref x }.bump()
    x = Counter { n: 0 }
}
"#,
        "{ ref x }.bump()",
        false,
        Some("`x` does not provide mutable access"),
        true,
    );
    check_admission_case(
        "ec_mut_receiver_ok",
        r#"
struct Counter { n: u256 }
impl Counter {
    fn bump(mut self) { self.n += 1 }
}
fn exercise(_ w: mut Counter) {
    w.bump()
}
"#,
        "w.bump()",
        true,
        None,
        true,
    );
    check_admission_case(
        "ec_mut_block_ok",
        r#"
struct Counter { n: u256 }
impl Counter {
    fn bump(mut self) { self.n += 1 }
}
fn exercise(_ w: mut Counter) {
    { mut w }.bump()
}
"#,
        "{ mut w }.bump()",
        true,
        None,
        true,
    );
    check_admission_case(
        "ec_owned_value_block_ok",
        r#"
struct Counter { n: u256 }
impl Counter {
    fn poke(mut self) -> u256 {
        self.n += 1
        self.n
    }
}
fn exercise() -> u256 {
    let c = Counter { n: 4 }
    { c }.poke()
}
"#,
        "{ c }.poke()",
        true,
        None,
        true,
    );
    check_admission_case(
        "ec_temp_receiver_ok",
        r#"
struct Counter { n: u256 }
impl Counter {
    fn bump(mut self) { self.n += 1 }
}
fn exercise() {
    Counter { n: 0 }.bump()
}
"#,
        "Counter { n: 0 }.bump()",
        true,
        None,
        true,
    );
    check_admission_case(
        "ec_labeled_call_ok",
        r#"
fn consume(label: u256) {}
fn exercise() {
    consume(label: 1)
}
"#,
        "consume(label: 1)",
        true,
        None,
        true,
    );
}

#[test]
fn undecided_associated_type_rival() {
    check_clean(
        "ec_undecided_pruned",
        r#"
struct Boxed<T> { v: T }
trait TyMap { type Out }
impl TyMap for u256 { type Out = bool }
impl TyMap for u8 { type Out = u256 }
trait Direct {
    fn pick(self, _ x: u256) -> u256
}
trait Mapped<T: TyMap> {
    fn pick(self, _ x: T::Out) -> u256
}
impl Direct for Boxed<u256> { fn pick(self, _ x: u256) -> u256 { 1 } }
impl Direct for Boxed<u16> { fn pick(self, _ x: u256) -> u256 { 3 } }
impl<T: TyMap> Mapped<T> for Boxed<T> { fn pick(self, _ x: T::Out) -> u256 { 2 } }
fn exercise() -> u256 {
    let t = 5
    let arg: u256 = 9
    let r = Boxed { v: t }.pick(arg)
    let y: u256 = t
    r + y
}
"#,
    );

    let ambig = run_full_diags(
        "ec_undecided_ambig",
        r#"
struct Boxed<T> { v: T }
trait TyMap { type Out }
impl TyMap for u256 { type Out = u256 }
impl TyMap for u8 { type Out = u256 }
trait Direct {
    fn pick(self, _ x: u256) -> u256
}
trait Mapped<T: TyMap> {
    fn pick(self, _ x: T::Out) -> u256
}
impl Direct for Boxed<u256> { fn pick(self, _ x: u256) -> u256 { 1 } }
impl Direct for Boxed<u16> { fn pick(self, _ x: u256) -> u256 { 3 } }
impl<T: TyMap> Mapped<T> for Boxed<T> { fn pick(self, _ x: T::Out) -> u256 { 2 } }
fn exercise() -> u256 {
    let t = 5
    let arg: u256 = 9
    let r = Boxed { v: t }.pick(arg)
    let y: u256 = t
    r + y
}
"#,
    );
    assert!(
        ambig.contains("error["),
        "expected ambiguity error when undecided rival matches, got:\n{ambig}"
    );

    check_clean(
        "ec_ret_disambig",
        r#"
struct Boxed<T> { v: T }
trait Pick {
    type Out
    fn pick(self) -> Self::Out
}
impl Pick for Boxed<u8> {
    type Out = u8
    fn pick(self) -> u8 { 1 }
}
impl Pick for Boxed<u16> {
    type Out = u16
    fn pick(self) -> u16 { 2 }
}
fn exercise() -> u16 {
    let t = 5
    let r: u16 = Boxed { v: t }.pick()
    r
}
"#,
    );
}

#[test]
fn closed_closure_row_and_delayed_capture() {
    check_clean(
        "ec_effect_inside_closure",
        r#"
struct Log { n: u256 }
fn read_log() -> u256 uses (log: Log) { log.n }
fn exercise() -> u256 {
    with (Log = Log { n: 5 }) {
        let g = || read_log()
        g()
    }
}
"#,
    );

    let late_effect = run_full_diags(
        "ec_late_effect_sealed",
        r#"
struct Log { n: u256 }
struct W<T> { v: T }
trait Note {
    fn note(self) -> u256 uses (log: Log)
}
impl Note for W<u8> {
    fn note(self) -> u256 uses (log: Log) { log.n }
}
impl Note for W<u256> {
    fn note(self) -> u256 uses (log: Log) { log.n + 1 }
}
fn exercise() -> u256 uses (log: Log) {
    let x = 5
    let g = || W { v: x }.note()
    let _: u256 = x
    g()
}
"#,
    );
    assert!(
        late_effect.contains("error[8-0151]"),
        "expected sealed-row error[8-0151], got:\n{late_effect}"
    );

    let upgrade_diags = run_full_diags(
        "ec_effect_upgrade_sealed",
        r#"
struct Log { n: u256 }
struct W<T> { v: T }
trait BumpLog {
    fn bump_log(self) -> u256 uses (log: mut Log)
}
impl BumpLog for W<u8> {
    fn bump_log(self) -> u256 uses (log: mut Log) {
        log.n += 1
        log.n
    }
}
impl BumpLog for W<u256> {
    fn bump_log(self) -> u256 uses (log: mut Log) {
        log.n += 2
        log.n
    }
}
fn read_log() -> u256 uses (log: Log) { log.n }
fn exercise() -> u256 uses (log: mut Log) {
    let x = 5
    let g = || {
        let a = read_log()
        let b = W { v: x }.bump_log()
        a + b
    }
    let _: u256 = x
    g()
}
"#,
    );
    assert!(
        upgrade_diags.contains("error[8-0151]"),
        "expected read-to-mut upgrade error[8-0151], got:\n{upgrade_diags}"
    );

    check_clean(
        "ec_delayed_capture_no_widen",
        r#"
struct W<T> { v: T }
struct Item { id: u256 }
trait Apply {
    fn apply<F: Fn(Item) -> u256>(self, _ f: F) -> u256 uses F::E
}
impl Apply for W<u256> {
    fn apply<F: Fn(Item) -> u256>(self, _ f: F) -> u256 uses F::E { f(Item { id: 1 }) }
}
impl Apply for W<u8> {
    fn apply<F: Fn(Item) -> u256>(self, _ f: F) -> u256 uses F::E { f(Item { id: 2 }) }
}
fn exercise() -> u256 {
    let x = 5
    let z = 9
    let outer = || {
        W { v: x }.apply(|item| {
            let item_id = item.id
            W { v: z }.apply(|nested| nested.id + item_id)
        })
    }
    let _: u256 = x
    let _: u256 = z
    outer()
}
"#,
    );
}

#[test]
fn shared_vs_distinct_overload_index() {
    let shared_src = r#"
struct W<T> { v: T }
trait Arr {
    fn arr(self) -> [u8; 2]
}
impl Arr for W<u8> {
    fn arr(self) -> [u8; 2] { [1, 2] }
}
impl Arr for W<u256> {
    fn arr(self) -> [u8; 2] { [3, 4] }
}
fn exercise() -> u8 {
    let n = 5
    let xs = W { v: n }.arr()
    xs[0]
}
"#;
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(Utf8PathBuf::from("ec_shared_arr.fe"), shared_src);
    let (module, _) = db.top_mod(file);
    let mut passes = initialize_analysis_pass();
    let diags = passes.run_on_module(&db, module);
    let text = format_diagnostics(&db, &diags);
    assert!(
        text.contains("error["),
        "expected producer ambiguity error while index keeps shared element type:\n{text}"
    );
    let func = find_func(&db, module, "exercise");
    let (_, typed) = check_func_body(&db, func);
    let body = typed.body().expect("body");
    let idx_expr = find_expr_by_source(&db, body, shared_src, "xs[0]");
    assert_eq!(
        typed.expr_ty(&db, idx_expr).pretty_print(&db),
        "u8",
        "shared rigid [u8; 2] result should type xs[0] as u8"
    );

    check_clean(
        "ec_distinct_arr_constrained",
        r#"
use core::abi::DynString
trait Arr {
    type Out
    fn arr(self) -> Self::Out
}
impl<const N: usize> Arr for String<N> {
    type Out = [u8; 2]
    fn arr(self) -> [u8; 2] { [1, 2] }
}
impl Arr for DynString {
    type Out = [u16; 2]
    fn arr(self) -> [u16; 2] { [3, 4] }
}
fn exercise() -> u16 {
    let s = "ab"
    let a = s.arr()
    let _: DynString = s
    a[0]
}
"#,
    );

    let refused = run_full_diags(
        "ec_distinct_arr_refused",
        r#"
use core::abi::DynString
trait Arr {
    type Out
    fn arr(self) -> Self::Out
}
impl<const N: usize> Arr for String<N> {
    type Out = [u8; 2]
    fn arr(self) -> [u8; 2] { [1, 2] }
}
impl Arr for DynString {
    type Out = [u16; 2]
    fn arr(self) -> [u16; 2] { [3, 4] }
}
fn exercise() -> u8 {
    let s = "ab"
    let a = s.arr()
    a[0]
}
"#,
    );
    assert!(
        refused.contains("error[8-0014]"),
        "expected pre-fallback error[8-0014], got:\n{refused}"
    );
}

#[test]
fn uninhabited_try_and_review9_held_out_regressions() {
    check_clean(
        "ec_uninhabited_try_ok",
        r#"
use core::result::Result
struct MyErr {}
fn infallible() -> Result<!, u256> { Result::Ok(7) }
fn exercise() -> Result<MyErr, u256> {
    let v = infallible()?
    Result::Ok(v)
}
"#,
    );
    let bad_result = run_full_diags(
        "ec_nested_never_result",
        r#"
use core::result::Result
struct MyErr {}
fn infallible() -> Result<!, u256> { Result::Ok(7) }
fn exercise() -> Result<MyErr, u256> { infallible() }
"#,
    );
    assert!(
        bad_result.contains("error["),
        "expected structural rejection of Result<!, u256> as Result<MyErr, u256>:\n{bad_result}"
    );
    let bad_opt = run_full_diags(
        "ec_nested_never_option",
        r#"
use core::Option
fn never_opt() -> Option<!> { Option::None }
fn exercise() -> Option<u256> { never_opt() }
"#,
    );
    assert!(
        bad_opt.contains("error["),
        "expected structural rejection of Option<!> as Option<u256>:\n{bad_opt}"
    );

    // Review-9 P1 #1, s.foo(Subject {}), and buf.span().same(MemBuffer::empty().span()).
    check_clean(
        "ec_review9_p1_1",
        r#"
struct Width {}
struct Subject {}
struct MemSpan {}
struct MemBuffer {}
impl MemBuffer {
    fn empty() -> MemBuffer { MemBuffer {} }
    fn span(self) -> MemSpan { MemSpan {} }
}
trait Measure<T> {
    fn measure(self, _ value: T) -> u256
}
impl Measure<u256> for Width {
    fn measure(self, _ value: u256) -> u256 { value }
}
impl Measure<bool> for Width {
    fn measure(self, _ value: bool) -> u256 { 0 }
}
trait Foo<T> {
    fn foo(self, _ s: T) -> u256
}
impl Foo<Subject> for Width {
    fn foo(self, _ s: Subject) -> u256 { 1 }
}
impl Foo<u256> for Width {
    fn foo(self, _ s: u256) -> u256 { 2 }
}
trait SpanEq<T> {
    fn same(self, _ other: T) -> bool
}
impl SpanEq<MemSpan> for MemSpan {
    fn same(self, _ other: MemSpan) -> bool { true }
}
impl SpanEq<u256> for MemSpan {
    fn same(self, _ other: u256) -> bool { false }
}
fn exercise(_ buf: MemBuffer, _ s: Width) -> bool {
    let x: u256 = 4
    let m = Width {}.measure({ x })
    let f = s.foo(Subject {})
    let eq = buf.span().same(MemBuffer::empty().span())
    eq && m + f == 5
}
"#,
    );

    // Review-9 P1 #2: delayed generic operand preserves view mode and sealed row.
    check_clean(
        "ec_review9_p1_2_view",
        r#"
struct W<T> { v: T }
struct NonCopy { a: u256 }
trait Inspect<P> {
    fn inspect(self, _ p: P) -> u256
}
impl<P> Inspect<P> for W<u256> {
    fn inspect(self, _ p: P) -> u256 { 1 }
}
impl<P> Inspect<P> for W<u8> {
    fn inspect(self, _ p: P) -> u256 { 2 }
}
fn exercise(_ nc: NonCopy) -> u256 {
    let x = 5
    let run = |p: NonCopy| {
        let a = W { v: x }.inspect(p)
        let b = W { v: x }.inspect(p)
        a + b
    }
    let y: u256 = x
    run(nc) + y
}
"#,
    );
    let sealed = run_full_diags(
        "ec_review9_p1_2_sealed",
        r#"
struct Log { n: u256 }
struct W<T> { v: T }
struct Item { id: u256 }
trait Apply {
    fn apply<F: Fn(Item) -> u256>(self, _ f: F) -> u256 uses F::E
}
impl Apply for W<u256> {
    fn apply<F: Fn(Item) -> u256>(self, _ f: F) -> u256 uses F::E { f(Item { id: 1 }) }
}
impl Apply for W<u8> {
    fn apply<F: Fn(Item) -> u256>(self, _ f: F) -> u256 uses F::E { 0 }
}
fn read_log() -> u256 uses (log: Log) { log.n }
fn exercise() -> u256 uses (log: Log) {
    let x = 5
    let g = || W { v: x }.apply(|item| read_log() + item.id)
    let y: u256 = x
    g() + y
}
"#,
    );
    assert!(
        sealed.contains("error[8-0151]"),
        "expected sealed-row error[8-0151], got:\n{sealed}"
    );

    // Review-9 P1 #3: concrete Result<!, u256> forwarded from deferred call.
    check_clean(
        "ec_review9_p1_3",
        r#"
struct W<T> { v: T }
trait Get {
    type Out
    fn get(self) -> Self::Out
}
impl Get for W<u8> {
    type Out = Result<!, u256>
    fn get(self) -> Result<!, u256> { Result::Ok(2) }
}
impl Get for W<u256> {
    type Out = u16
    fn get(self) -> u16 { 1 }
}
fn exercise() -> Result<u8, u256> {
    let n = 5
    let a = W { v: n }.get()
    let value = a?
    let selected: u8 = n
    let _ = selected
    Result::Ok(value)
}
"#,
    );

    // Deferred string-literal access arguments succeed when selected impl takes ref/mut.
    check_clean(
        "ec_string_literal_access_args",
        r#"
use core::abi::DynString
trait R1 { fn rr(self, _ x: ref u8) -> u8 }
trait R2 { fn rr(self, _ x: ref u8) -> u8 }
impl<const N: usize> R1 for String<N> { fn rr(self, _ x: ref u8) -> u8 { x + 1 } }
impl R2 for DynString { fn rr(self, _ x: ref u8) -> u8 { x + 100 } }
trait B1 { fn bm(self, _ c: mut u8) }
trait B2 { fn bm(self, _ c: mut u8) }
impl<const N: usize> B1 for String<N> { fn bm(self, _ c: mut u8) { c += 1 } }
impl B2 for DynString { fn bm(self, _ c: mut u8) { c += 100 } }
fn ref_argument() -> u8 {
    let v: u8 = 5
    "ab".rr(ref v)
}
fn mut_argument() -> u8 {
    var c: u8 = 0
    "ab".bm(mut c)
    c
}
"#,
    );
}

#[test]
fn projection_try_falsifier_control() {
    check_clean(
        "ec_projection_try_ok",
        r#"
use core::result::Result
struct MyErr {}
struct Word { val: u256 }
impl Word {
    fn bump(mut self) { self.val += 1 }
}
struct Store {
    w: Word,
    ok: bool,
}
impl Store {
    fn find(mut self) -> Result<MyErr, mut Word> {
        if !self.ok {
            return Result::Err(MyErr {})
        }
        Result::Ok(mut self.w)
    }
    fn find_ok(mut self) -> Result<!, mut Word> {
        Result::Ok(mut self.w)
    }
    fn find_ref(self) -> Result<MyErr, ref Word> {
        if !self.ok {
            return Result::Err(MyErr {})
        }
        Result::Ok(ref self.w)
    }
}
fn read_val(_ s: mut Store) -> Result<MyErr, u256> {
    let v = s.find()?.val
    Result::Ok(v)
}
fn forward_bump(_ s: mut Store) -> Result<MyErr, u256> {
    s.find()?.bump()
    Result::Ok(s.w.val)
}
fn reyield(_ s: mut Store) -> Result<MyErr, mut Word> {
    Result::Ok(mut s.find()?)
}
fn uninhabited_find(_ s: mut Store) -> Result<MyErr, u256> {
    let v = s.find_ok()?.val
    Result::Ok(v)
}
fn shared_read(_ s: Store) -> Result<MyErr, u256> {
    Result::Ok(s.find_ref()?.val)
}
fn delayed_closure_target(_ s: mut Store) -> u256 {
    let f = |st: mut Store| -> Result<MyErr, u256> {
        Result::Ok(st.find()?.val)
    }
    let _ = f
    0
}
"#,
    );

    let shared_mut = run_full_diags(
        "ec_projection_try_shared_mut_bad",
        r#"
use core::result::Result
struct MyErr {}
struct Word { val: u256 }
impl Word {
    fn bump(mut self) { self.val += 1 }
}
struct Store {
    w: Word,
    ok: bool,
}
impl Store {
    fn find_ref(self) -> Result<MyErr, ref Word> {
        if !self.ok {
            return Result::Err(MyErr {})
        }
        Result::Ok(ref self.w)
    }
}
fn exercise(_ s: Store) -> Result<MyErr, u256> {
    s.find_ref()?.bump()
    Result::Ok(0)
}
"#,
    );
    assert!(
        shared_mut.contains("error[8-0066]"),
        "expected error[8-0066] mutating shared projection payload:\n{shared_mut}"
    );
}

#[test]
fn replay_compare9_scaling_invariants() {
    let mut chain_probes_32 = 0usize;
    let mut chain_probes_64 = 0usize;
    for n in [8usize, 16, 32, 64] {
        for kind in ["early", "parallel", "chain"] {
            let source = replay_compare9_source(kind, n);
            let mut db = HirAnalysisTestDb::default();
            let file =
                db.new_stand_alone(Utf8PathBuf::from(format!("scale_{kind}_{n}.fe")), &source);
            let (module, _) = db.top_mod(file);
            let func = find_func(&db, module, "exercise");
            let body = func.body(&db).expect("exercise body");
            let expr_count = body.exprs(&db).len();

            let metrics = {
                let _guard = MetricsGuard::start();
                let _ = check_func_body(&db, func);
                take_checker_metrics()
            };
            assert_eq!(
                metrics.body_passes, 1,
                "{kind} n={n}: expected single body pass, got {metrics:?}"
            );
            assert!(
                metrics.expr_visits <= expr_count,
                "{kind} n={n}: expr_visits ({}) exceeded body exprs ({expr_count}): {metrics:?}",
                metrics.expr_visits
            );
            if kind == "chain" && n == 32 {
                chain_probes_32 = metrics.candidate_probes;
            }
            if kind == "chain" && n == 64 {
                chain_probes_64 = metrics.candidate_probes;
            }

            let mut passes = initialize_analysis_pass();
            passes.add_module_pass("SemanticAccess", Box::new(SemanticAccessAnalysisPass));
            let diags = passes.run_on_module(&db, module);
            let blocked = collect_blocked_semantic_bodies(&db, module);
            let text = format_diagnostics(&db, &diags);
            assert!(
                text.is_empty() && blocked.is_empty(),
                "{kind} n={n}: unexpected diags or blocked={}:\n{text}",
                blocked.len()
            );
        }
    }
    assert!(chain_probes_32 > 0, "expected nonzero chain probes at n=32");
    assert!(
        chain_probes_64 * 2 <= chain_probes_32 * 5,
        "expected linear scaling chain_probes(64)={chain_probes_64} <= 2.5 * chain_probes(32)={chain_probes_32}"
    );
}

#[test]
#[ignore]
fn benchmark_replay_compare9_table() {
    for n in [1usize, 4, 8, 16, 32, 64] {
        for kind in ["early", "parallel", "chain"] {
            let source = replay_compare9_source(kind, n);
            let mut db = HirAnalysisTestDb::default();
            let file =
                db.new_stand_alone(Utf8PathBuf::from(format!("bench_{kind}_{n}.fe")), &source);
            let (module, _) = db.top_mod(file);
            let func = find_func(&db, module, "exercise");
            let start = Instant::now();
            let m = {
                let _guard = MetricsGuard::start();
                let _ = check_func_body(&db, func);
                take_checker_metrics()
            };
            let us = start.elapsed().as_micros();
            let mut passes = initialize_analysis_pass();
            passes.add_module_pass("SemanticAccess", Box::new(SemanticAccessAnalysisPass));
            let diags = passes.run_on_module(&db, module);
            let blocked = collect_blocked_semantic_bodies(&db, module);
            println!(
                "BENCH kind={kind} n={n} passes={} expr_visits={} probes={} task_steps={} method_steps={} requeues={} forced_effects={} arg_commits={} pruned={} unify_events={} us={us} diags={} blocked={}",
                m.body_passes,
                m.expr_visits,
                m.candidate_probes,
                m.task_steps,
                m.method_steps,
                m.task_requeues,
                m.forced_effects,
                m.arg_slot_commits,
                m.pruned_candidates,
                m.unify_events,
                diags.len(),
                blocked.len(),
            );
        }
    }
}
