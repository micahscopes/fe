//! Probe: can a compute stage be written as an ordinary entry whose `uses` clause names buffer
//! abilities (`std::gpu::{Invocation, ReadBuffer, WriteBuffer}`)? Each test prints a tagged block
//! with the front end's diagnostics and asserts what was observed, so this file documents the
//! behaviour of the front end at the revision it was written against.

mod common;

use ::common::InputDb;
use ::common::compilation::Target;
use ::common::stdlib::HasBuiltinStd;
use common::diagnostics_for;
use common::find_func;
use driver::DriverDataBase;
use fe_gpu::lower::lower_function;
use salsa::Setter;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use url::Url;

fn check(tag: &str, target: Target, src: &str) -> String {
    let diags = diagnostics_for("surface_probe.fe", src, target);
    println!(
        "{tag} target={target:?}\n{}\n--- diagnostics ---\n{diags}\n--- end {tag} ---",
        src.trim()
    );
    diags
}

/// Check `src` under `target`, then run `f` on the module's functions' dumps and lowering.
fn with_source<R>(
    target: Target,
    src: &str,
    f: impl for<'db> FnOnce(&'db DriverDataBase, hir::hir_def::TopLevelMod<'db>) -> R,
) -> R {
    let mut db = DriverDataBase::default();
    db.compilation_settings().set_target(&mut db).to(target);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/surface_probe.fe");
    let url = Url::from_file_path(&path).expect("absolute path");
    db.workspace()
        .touch(&mut db, url.clone(), Some(src.to_string()));
    let file = db
        .workspace()
        .get(&db, &url)
        .expect("file should be loaded");
    let top_mod = db.top_mod(file);
    let diags = db.run_on_top_mod(top_mod);
    assert!(
        !diags.has_errors(&db),
        "source has errors:\n{}",
        diags.format_diags(&db)
    );
    f(&db, top_mod)
}

fn dump_and_lower(tag: &str, src: &str, funcs: &[&str]) {
    with_source(Target::Gpu, src, |db, top_mod| {
        for name in funcs {
            let f = find_func(db, top_mod, name).unwrap_or_else(|| panic!("no function {name}"));
            let dump = catch_unwind(AssertUnwindSafe(|| fe_gpu::dump::dump_normalized(db, f)));
            match dump {
                Ok(d) => println!("{tag}_DUMP function={name}\n{d}\n--- end {tag}_DUMP ---"),
                Err(e) => println!("{tag}_DUMP function={name} PANIC {:?}", panic_text(&e)),
            }
            let lowered = catch_unwind(AssertUnwindSafe(|| lower_function(db, f)));
            match lowered {
                Ok(Ok(_)) => println!("{tag}_LOWER function={name} OK"),
                Ok(Err(e)) => {
                    println!("{tag}_LOWER function={name} ERROR\n{e}\n--- end {tag}_LOWER ---")
                }
                Err(e) => println!("{tag}_LOWER function={name} PANIC {:?}", panic_text(&e)),
            }
        }
    });
}

fn panic_text(e: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = e.downcast_ref::<String>() {
        s.clone()
    } else if let Some(s) = e.downcast_ref::<&str>() {
        s.to_string()
    } else {
        "<non-string panic>".to_string()
    }
}

const USE: &str = "use std::gpu::{Invocation, ReadBuffer, WriteBuffer}\n";

fn p1() -> String {
    format!(
        "{USE}
pub fn main() uses (at: Invocation, src: ReadBuffer<0, u32>, dst: mut WriteBuffer<1, u32>) {{
    dst.store(at.global_x() as usize, src.load(at.global_x() as usize) + 1)
}}
"
    )
}

fn p2() -> String {
    format!(
        "{USE}
fn inner() uses (at: Invocation, src: ReadBuffer<0, u32>, dst: mut WriteBuffer<1, u32>) {{
    dst.store(at.global_x() as usize, src.load(at.global_x() as usize) + 1)
}}

fn middle() uses (at: Invocation, src: ReadBuffer<0, u32>, dst: mut WriteBuffer<1, u32>) {{
    inner()
}}

pub fn main() uses (at: Invocation, src: ReadBuffer<0, u32>, dst: mut WriteBuffer<1, u32>) {{
    middle()
}}
"
    )
}

fn p3() -> String {
    format!(
        "{USE}
pub fn main() uses (at: Invocation, a: ReadBuffer<0, u32>, b: ReadBuffer<1, u32>, dst: mut WriteBuffer<2, u32>) {{
    let i = at.global_x() as usize
    dst.store(i, a.load(i) + b.load(i) * 2)
}}
"
    )
}

/// The same trait, slot and element type twice: the keys are equal.
fn p3_same() -> String {
    format!(
        "{USE}
pub fn main() uses (at: Invocation, a: ReadBuffer<0, u32>, b: ReadBuffer<0, u32>, dst: mut WriteBuffer<2, u32>) {{
    let i = at.global_x() as usize
    dst.store(i, a.load(i) + b.load(i))
}}
"
    )
}

/// Stage body factored out, three providers written in Fe, and a non-entry caller that runs the
/// stage with them. No `main`, so the program is also meaningful on targets that cannot supply
/// the gpu traits.
fn p5_split() -> String {
    format!(
        "{USE}
struct MockAt {{ x: u32 }}
struct MockSrc {{ data: [u32; 4] }}
struct MockDst {{ data: [u32; 4] }}

impl Invocation for MockAt {{
    fn global_x(self) -> u32 {{ self.x }}
}}
impl ReadBuffer<0, u32> for MockSrc {{
    fn load(self, _ index: usize) -> u32 {{ self.data[index] }}
    fn len(self) -> usize {{ 4 }}
}}
impl WriteBuffer<1, u32> for MockDst {{
    fn store(mut self, _ index: usize, _ value: u32) {{ self.data[index] = value }}
}}

fn stage() uses (at: Invocation, src: ReadBuffer<0, u32>, dst: mut WriteBuffer<1, u32>) {{
    dst.store(at.global_x() as usize, src.load(at.global_x() as usize) + 1)
}}

pub fn reference() -> u32 {{
    var at = MockAt {{ x: 2 }}
    var src = MockSrc {{ data: [10, 20, 30, 40] }}
    var dst = MockDst {{ data: [0, 0, 0, 0] }}
    with (Invocation = at, ReadBuffer<0, u32> = src, WriteBuffer<1, u32> = dst) {{
        stage()
    }}
    dst.data[2]
}}
"
    )
}

/// As `p5_split`, with a `main` that runs the same stage on the root.
fn p5_split_main() -> String {
    format!(
        "{}
pub fn main() uses (at: Invocation, src: ReadBuffer<0, u32>, dst: mut WriteBuffer<1, u32>) {{
    stage()
}}
",
        p5_split()
    )
}

/// One provider value that supplies all three keys.
fn p5_single() -> String {
    format!(
        "{USE}
struct Mock {{ src: [u32; 4], dst: [u32; 4], x: u32 }}

impl Invocation for Mock {{
    fn global_x(self) -> u32 {{ self.x }}
}}
impl ReadBuffer<0, u32> for Mock {{
    fn load(self, _ index: usize) -> u32 {{ self.src[index] }}
    fn len(self) -> usize {{ 4 }}
}}
impl WriteBuffer<1, u32> for Mock {{
    fn store(mut self, _ index: usize, _ value: u32) {{ self.dst[index] = value }}
}}

fn stage() uses (at: Invocation, src: ReadBuffer<0, u32>, dst: mut WriteBuffer<1, u32>) {{
    dst.store(at.global_x() as usize, src.load(at.global_x() as usize) + 1)
}}

pub fn reference() -> u32 {{
    var m = Mock {{ src: [10, 20, 30, 40], dst: [0, 0, 0, 0], x: 2 }}
    with (Invocation = m, ReadBuffer<0, u32> = m, WriteBuffer<1, u32> = m) {{
        stage()
    }}
    m.dst[2]
}}
"
    )
}

/// One slot-generic provider: a single implementation for every slot.
fn p5_generic_slot() -> String {
    format!(
        "{USE}
struct Buf {{ data: [u32; 4] }}

impl<const SLOT: usize> ReadBuffer<SLOT, u32> for Buf {{
    fn load(self, _ index: usize) -> u32 {{ self.data[index] }}
    fn len(self) -> usize {{ 4 }}
}}

fn read_two() -> u32 uses (a: ReadBuffer<0, u32>, b: ReadBuffer<1, u32>) {{
    a.load(0) + b.load(1) * 100
}}

pub fn reference() -> u32 {{
    var x = Buf {{ data: [1, 2, 3, 4] }}
    var y = Buf {{ data: [5, 6, 7, 8] }}
    with (ReadBuffer<0, u32> = x, ReadBuffer<1, u32> = y) {{
        read_two()
    }}
}}
"
    )
}

#[test]
fn p0_std_is_clean_under_every_target() {
    for target in Target::ALL {
        let empty = diagnostics_for("surface_probe_empty.fe", "", target);
        println!("PROBE_P0 target={target:?} empty program diagnostics:\n{empty}\n--- end ---");
        assert!(empty.is_empty(), "{target:?}: {empty}");

        let mut db = DriverDataBase::default();
        db.compilation_settings().set_target(&mut db).to(target);
        let std_ingot = db.builtin_std();
        let hir = db.run_on_ingot(std_ingot);
        let hir_text = hir.format_diags(&db);
        println!("PROBE_P0 target={target:?} std ingot HIR diagnostics:\n{hir_text}\n--- end ---");
        assert!(hir.is_empty(), "{target:?}: {hir_text}");
        let mir = db.mir_diagnostics_for_ingot(std_ingot);
        let mir_text = db.format_complete_diagnostics(&mir);
        println!("PROBE_P0 target={target:?} std ingot MIR diagnostics:\n{mir_text}\n--- end ---");
        assert!(mir.is_empty(), "{target:?}: {mir_text}");
    }
}

#[test]
fn p1_entry_with_buffer_abilities() {
    let d = check("PROBE_P1", Target::Gpu, &p1());
    assert!(d.is_empty(), "{d}");
}

#[test]
fn p2_helpers_two_calls_below_the_entry() {
    let d = check("PROBE_P2", Target::Gpu, &p2());
    assert!(d.is_empty(), "{d}");
}

#[test]
fn p3_two_read_buffers_of_one_trait() {
    let d = check("PROBE_P3", Target::Gpu, &p3());
    assert!(d.is_empty(), "{d}");
    let same = check("PROBE_P3_SAME_SLOT", Target::Gpu, &p3_same());
    println!("PROBE_P3_SAME_SLOT diagnostics empty: {}", same.is_empty());
    dump_and_lower("PROBE_P3", &p3(), &["main"]);
}

#[test]
fn p4_other_targets_refuse() {
    for target in [Target::Evm, Target::Wasm, Target::Native] {
        let d = check("PROBE_P4", target, &p1());
        assert!(!d.is_empty(), "{target:?} must not supply the gpu traits");
        assert!(d.contains("does not provide"), "{target:?}: {d}");
    }
}

#[test]
fn p5_provider_written_in_fe() {
    for target in Target::ALL {
        let split = check("PROBE_P5_SPLIT", target, &p5_split());
        println!(
            "PROBE_P5_SPLIT target={target:?} accepted={}",
            split.is_empty()
        );
        assert!(split.is_empty(), "{split}");
    }
    let main = check("PROBE_P5_SPLIT_MAIN", Target::Gpu, &p5_split_main());
    println!("PROBE_P5_SPLIT_MAIN accepted={}", main.is_empty());
    assert!(main.is_empty(), "{main}");
    let single = check("PROBE_P5_SINGLE", Target::Gpu, &p5_single());
    println!("PROBE_P5_SINGLE accepted={}", single.is_empty());
    assert!(single.is_empty(), "{single}");
    let generic = check("PROBE_P5_GENERIC_SLOT", Target::Gpu, &p5_generic_slot());
    println!("PROBE_P5_GENERIC_SLOT accepted={}", generic.is_empty());
    assert!(
        generic.contains("missing effect") && generic.contains("is provided twice in one `with`"),
        "{generic}"
    );
}

const P6_LIBRARY_TRAITS: &str = "
const fn stage_ro() -> u32 uses (at: Invocation, src: ReadBuffer<0, u32>) {
    src.load(at.global_x() as usize) + 1
}
";

const P6_CONST_TRAITS: &str = "
trait AtC: Copy {
    const fn global_x(self) -> u32
}
trait ReadC<const SLOT: usize, T>: Copy {
    const fn load(self, _ index: usize) -> T
}
struct CAt { x: u32 }
struct CSrc { data: [u32; 4] }
impl Copy for CAt {}
impl Copy for CSrc {}
impl AtC for CAt {
    const fn global_x(self) -> u32 { self.x }
}
impl ReadC<0, u32> for CSrc {
    const fn load(self, _ index: usize) -> u32 { self.data[index] }
}

const fn stage_ro() -> u32 uses (at: AtC, src: ReadC<0, u32>) {
    src.load(at.global_x() as usize) + 1
}

const fn answer() -> usize {
    with (AtC = CAt { x: 2 }, ReadC<0, u32> = CSrc { data: [10, 20, 30, 40] }) {
        stage_ro() as usize
    }
}

const R: usize = answer()

fn check_array() -> [u8; 31] {
    [0; R]
}
";

const P6_CONST_WRONG_VALUE: &str = "
fn check_array_wrong() -> [u8; 32] {
    [0; R]
}
";

const P6_MUTABLE: &str = "
const fn stage_mut() uses (at: Invocation, dst: mut WriteBuffer<1, u32>) {
    dst.store(at.global_x() as usize, 1)
}
";

const P6_MUTABLE_IN_CONST_ITEM: &str = "
struct MockAt { x: u32 }
struct MockDst { data: [u32; 4] }
impl Invocation for MockAt {
    fn global_x(self) -> u32 { self.x }
}
impl WriteBuffer<1, u32> for MockDst {
    fn store(mut self, _ index: usize, _ value: u32) { self.data[index] = value }
}
fn stage_mut() uses (at: Invocation, dst: mut WriteBuffer<1, u32>) {
    dst.store(at.global_x() as usize, 1)
}
const fn run_mut() -> usize {
    var at = MockAt { x: 2 }
    var dst = MockDst { data: [0, 0, 0, 0] }
    with (Invocation = at, WriteBuffer<1, u32> = dst) {
        stage_mut()
    }
    dst.data[2] as usize
}
";

#[test]
fn p6_compile_time_evaluation() {
    let a = check(
        "PROBE_P6_LIBRARY_TRAITS",
        Target::Gpu,
        &format!("{USE}{P6_LIBRARY_TRAITS}"),
    );
    println!("PROBE_P6_LIBRARY_TRAITS accepted={}", a.is_empty());
    assert!(a.contains("is not a `const fn`"), "{a}");
    let b = check(
        "PROBE_P6_CONST_TRAITS",
        Target::Gpu,
        &format!("{USE}{P6_CONST_TRAITS}"),
    );
    println!("PROBE_P6_CONST_TRAITS accepted={}", b.is_empty());
    assert!(b.is_empty(), "{b}");
    let c = check(
        "PROBE_P6_CONST_TRAITS_WRONG_VALUE",
        Target::Gpu,
        &format!("{USE}{P6_CONST_TRAITS}{P6_CONST_WRONG_VALUE}"),
    );
    println!(
        "PROBE_P6_CONST_TRAITS_WRONG_VALUE accepted={}",
        c.is_empty()
    );
    assert!(
        c.contains("expected `[u8; 32]`, but `[u8; 31]` is given"),
        "{c}"
    );
    let d = check(
        "PROBE_P6_MUTABLE",
        Target::Gpu,
        &format!("{USE}{P6_MUTABLE}"),
    );
    println!("PROBE_P6_MUTABLE accepted={}", d.is_empty());
    assert!(
        d.contains("a `const fn` may only use immutable trait providers"),
        "{d}"
    );
    let e = check(
        "PROBE_P6_MUTABLE_RUN_IN_CONST_FN",
        Target::Gpu,
        &format!("{USE}{P6_MUTABLE_IN_CONST_ITEM}"),
    );
    println!("PROBE_P6_MUTABLE_RUN_IN_CONST_FN accepted={}", e.is_empty());
    assert!(e.contains("`stage_mut` is not a `const fn`"), "{e}");
}

#[test]
fn p7_element_types() {
    let src = format!(
        "{USE}
pub fn main() uses (src: ReadBuffer<0, u256>, dst: mut WriteBuffer<1, u256>) {{
    dst.store(0, src.load(0))
}}
"
    );
    let big = check("PROBE_P7_U256", Target::Gpu, &src);
    println!("PROBE_P7_U256 accepted={}", big.is_empty());
    assert!(
        big.contains("the root effect `Host` does not provide `ReadBuffer<0, u256>`"),
        "{big}"
    );
    for ty in ["u32", "i32", "bool"] {
        let src = format!(
            "{USE}
pub fn main() uses (src: ReadBuffer<0, {ty}>, dst: mut WriteBuffer<1, {ty}>) {{
    dst.store(0, src.load(0))
}}
"
        );
        let d = check(
            &format!("PROBE_P7_{}", ty.to_uppercase()),
            Target::Gpu,
            &src,
        );
        println!("PROBE_P7_{} accepted={}", ty.to_uppercase(), d.is_empty());
        assert!(d.is_empty(), "{d}");
    }
}

#[test]
fn p8_one_slot_two_element_types() {
    let src = format!(
        "{USE}
pub fn main() uses (a: ReadBuffer<0, u32>, b: ReadBuffer<0, i32>, dst: mut WriteBuffer<1, u32>) {{
    let _y: i32 = b.load(0)
    dst.store(0, a.load(0))
}}
"
    );
    let d = check("PROBE_P8", Target::Gpu, &src);
    println!("PROBE_P8 accepted={}", d.is_empty());
    assert!(d.is_empty(), "{d}");
}

#[test]
fn p9_lowering_and_normalized_body() {
    dump_and_lower(
        "PROBE_P9",
        &p5_split_main(),
        &["main", "stage", "reference"],
    );
}

#[test]
fn p9_lowering_of_the_p1_entry() {
    dump_and_lower("PROBE_P9_P1", &p1(), &["main"]);
}

/// Two providers with explicit, non-generic impls for slots 0 and 1, supplied in one `with`.
fn p5_two_slots() -> String {
    format!(
        "{USE}
struct BufA {{ data: [u32; 4] }}
struct BufB {{ data: [u32; 4] }}

impl ReadBuffer<0, u32> for BufA {{
    fn load(self, _ index: usize) -> u32 {{ self.data[index] }}
    fn len(self) -> usize {{ 4 }}
}}
impl ReadBuffer<1, u32> for BufB {{
    fn load(self, _ index: usize) -> u32 {{ self.data[index] }}
    fn len(self) -> usize {{ 4 }}
}}

fn read_two() -> u32 uses (a: ReadBuffer<0, u32>, b: ReadBuffer<1, u32>) {{
    a.load(0) + b.load(1) * 100
}}

pub fn reference() -> u32 {{
    var x = BufA {{ data: [1, 2, 3, 4] }}
    var y = BufB {{ data: [5, 6, 7, 8] }}
    with (ReadBuffer<0, u32> = x, ReadBuffer<1, u32> = y) {{
        read_two()
    }}
}}
"
    )
}

/// A slot-generic provider supplying one key only.
fn p5_generic_one_key() -> String {
    format!(
        "{USE}
struct Buf {{ data: [u32; 4] }}

impl<const SLOT: usize> ReadBuffer<SLOT, u32> for Buf {{
    fn load(self, _ index: usize) -> u32 {{ self.data[index] }}
    fn len(self) -> usize {{ 4 }}
}}

fn read_one() -> u32 uses (a: ReadBuffer<1, u32>) {{
    a.load(0)
}}

pub fn reference() -> u32 {{
    var x = Buf {{ data: [1, 2, 3, 4] }}
    with (ReadBuffer<1, u32> = x) {{
        read_one()
    }}
}}
"
    )
}

#[test]
fn p5_two_slots_and_generic_slot() {
    let a = check("PROBE_P5_TWO_SLOTS", Target::Gpu, &p5_two_slots());
    println!("PROBE_P5_TWO_SLOTS accepted={}", a.is_empty());
    assert!(a.is_empty(), "{a}");
    let b = check(
        "PROBE_P5_GENERIC_ONE_KEY",
        Target::Gpu,
        &p5_generic_one_key(),
    );
    println!("PROBE_P5_GENERIC_ONE_KEY accepted={}", b.is_empty());
    assert!(b.contains("missing effect `ReadBuffer<1, u32>`"), "{b}");
    dump_and_lower("PROBE_P5_TWO_SLOTS", &p5_two_slots(), &["reference"]);
}

/// The slot is part of the provider's type: `Buf<0>` and `Buf<1>` share one generic impl.
fn p5_slot_typed() -> String {
    format!(
        "{USE}
struct Buf<const SLOT: usize> {{ data: [u32; 4] }}

impl<const SLOT: usize> ReadBuffer<SLOT, u32> for Buf<SLOT> {{
    fn load(self, _ index: usize) -> u32 {{ self.data[index] }}
    fn len(self) -> usize {{ 4 }}
}}

fn read_two() -> u32 uses (a: ReadBuffer<0, u32>, b: ReadBuffer<1, u32>) {{
    a.load(0) + b.load(1) * 100
}}

pub fn reference() -> u32 {{
    var x = Buf<0> {{ data: [1, 2, 3, 4] }}
    var y = Buf<1> {{ data: [5, 6, 7, 8] }}
    with (ReadBuffer<0, u32> = x, ReadBuffer<1, u32> = y) {{
        read_two()
    }}
}}
"
    )
}

#[test]
fn p5_slot_in_the_providers_type() {
    let d = check("PROBE_P5_SLOT_TYPED", Target::Gpu, &p5_slot_typed());
    println!("PROBE_P5_SLOT_TYPED accepted={}", d.is_empty());
    assert!(d.contains("is provided twice in one `with`"), "{d}");
}
