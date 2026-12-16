//! A text printer for GIR modules, producing WGSL.
//!
//! One statement per line, two-space indent, no comments. A `Block` is
//! printed as `switch 0u { default { ... } }`. WGSL has no labelled exits, so
//! a `break` that would leave only the innermost `switch` or `loop` is the
//! only direct form. Any other exit (a `Leave` over several blocks, a `Leave`
//! or `Break` from inside a block that sits inside the target loop, a `Leave`
//! through a loop) sets a flag, breaks the innermost construct and tests the
//! flag after it. `PrintStats::flag_exits` counts those sites.
//!
//! Faults. WGSL has no exception, so a fault is a flag and early returns. A function that can
//! fault (`Module::may_fault`) is called from a statement that is followed by a test of the
//! module-private variable `fault`, which returns a zero value of the function's result type;
//! `Stmt::Fault(code)` stores the code in that variable and returns the same way. A condition
//! that calls such a function is first stored in a `let`, so the test comes before the branch.
//! Nothing of this is printed for a module from which no fault is reachable. The entry point
//! of a compute stage or kernel that can fault stores the code in a status buffer, at
//! `@group(1) @binding(0)`: a struct of one `atomic<u32>`. `return` is valid in any nesting of
//! loops and blocks, so no flag exit is needed for it.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::exchange::{CheckedExchange, ExchangeEntry, TableHeader};
use crate::gir::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrintError {
    Malformed(String),
}

impl std::fmt::Display for PrintError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PrintError::Malformed(m) => write!(f, "malformed GIR: {m}"),
        }
    }
}

impl std::error::Error for PrintError {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrintStats {
    pub flag_exits: usize,
}

const RESERVED: &[&str] = &[
    "alias",
    "array",
    "atomic",
    "bool",
    "break",
    "case",
    "const",
    "const_assert",
    "continue",
    "continuing",
    "default",
    "diagnostic",
    "discard",
    "else",
    "enable",
    "false",
    "fn",
    "for",
    "f16",
    "f32",
    "i32",
    "if",
    "let",
    "loop",
    "override",
    "private",
    "ptr",
    "requires",
    "return",
    "sampler",
    "storage",
    "struct",
    "switch",
    "texture_2d",
    "true",
    "u32",
    "uniform",
    "var",
    "vec2",
    "vec3",
    "vec4",
    "while",
    "workgroup",
    "function",
    "mat2x2",
    "mat3x3",
    "mat4x4",
    "main",
    "input",
    "output",
    "id",
    "select",
    "bitcast",
    "arrayLength",
    // Words that WGSL reserves for future use (`self` is a parameter name in Fe).
    "NULL",
    "Self",
    "abstract",
    "active",
    "alignas",
    "alignof",
    "as",
    "asm",
    "asm_fragment",
    "async",
    "attribute",
    "auto",
    "await",
    "become",
    "binding_array",
    "cast",
    "catch",
    "class",
    "co_await",
    "co_return",
    "co_yield",
    "coherent",
    "column_major",
    "common",
    "compile",
    "compile_fragment",
    "concept",
    "const_cast",
    "consteval",
    "constexpr",
    "constinit",
    "crate",
    "debugger",
    "decltype",
    "delete",
    "demote",
    "demote_to_helper",
    "do",
    "dynamic_cast",
    "enum",
    "explicit",
    "export",
    "extends",
    "extern",
    "external",
    "fallthrough",
    "filter",
    "final",
    "finally",
    "friend",
    "from",
    "fxgroup",
    "get",
    "goto",
    "groupshared",
    "highp",
    "impl",
    "implements",
    "import",
    "inline",
    "instanceof",
    "interface",
    "layout",
    "lowp",
    "macro",
    "macro_rules",
    "match",
    "mediump",
    "meta",
    "mod",
    "module",
    "move",
    "mut",
    "mutable",
    "namespace",
    "new",
    "nil",
    "noexcept",
    "noinline",
    "nointerpolation",
    "noperspective",
    "null",
    "nullptr",
    "of",
    "operator",
    "package",
    "packoffset",
    "partition",
    "pass",
    "patch",
    "pixelfragment",
    "precise",
    "precision",
    "premerge",
    "priv",
    "protected",
    "pub",
    "public",
    "readonly",
    "ref",
    "regardless",
    "register",
    "reinterpret_cast",
    "require",
    "resource",
    "restrict",
    "self",
    "set",
    "shared",
    "sizeof",
    "smooth",
    "snorm",
    "static",
    "static_assert",
    "static_cast",
    "std",
    "subroutine",
    "super",
    "target",
    "template",
    "this",
    "thread_local",
    "throw",
    "trait",
    "try",
    "type",
    "typedef",
    "typeid",
    "typename",
    "typeof",
    "union",
    "unless",
    "unorm",
    "unsafe",
    "unsized",
    "use",
    "using",
    "varying",
    "virtual",
    "volatile",
    "wgsl",
    "where",
    "with",
    "writeonly",
    "yield",
];

fn sanitize(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) {
        s.insert(0, 'v');
    }
    while s.starts_with("__") {
        s.remove(0);
    }
    if s == "_" {
        s = "v_".to_string();
    }
    s
}

fn unique(names: &mut std::collections::HashSet<String>, base: &str) -> String {
    let mut s = sanitize(base);
    while RESERVED.contains(&s.as_str()) || names.contains(&s) {
        s.push('_');
    }
    names.insert(s.clone());
    s
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExitKind {
    Leave,
    Break,
}

#[derive(Clone, Debug)]
struct PPending {
    flag: usize,
    target: usize,
    kind: ExitKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PKind {
    Switch,
    Loop,
}

#[derive(Debug)]
struct PFrame {
    id: usize,
    kind: PKind,
    pending: Vec<PPending>,
}

struct Printer<'m> {
    m: &'m Module,
    struct_names: Vec<String>,
    func_names: Vec<String>,
    /// The module-scope name of each stage buffer, by slot.
    buf_names: HashMap<u32, String>,
    /// The module-scope variable that holds the x position of the invocation.
    invocation: String,
    /// For each function, whether a fault is reachable from it.
    may_fault: Vec<bool>,
    /// The module-scope variable that holds the code of a fault; present when any function can
    /// fault.
    fault: Option<String>,
    /// The struct type and the variable of the status binding; present when the entry can fault.
    status: Option<(String, String)>,
    /// Reserve module variables, types and callees against local shadowing.
    module_names: std::collections::HashSet<String>,
    stats: PrintStats,
}

struct FnCtx<'f> {
    f: &'f Function,
    local_names: Vec<String>,
    param_names: Vec<String>,
    frames: Vec<PFrame>,
    next_frame: usize,
    flags: Vec<String>,
    flag_of: HashMap<(usize, u8), usize>,
    names: std::collections::HashSet<String>,
}

pub fn print_module(m: &Module) -> Result<String, PrintError> {
    print_module_with_stats(m).map(|(s, _)| s)
}

pub fn print_module_with_stats(m: &Module) -> Result<(String, PrintStats), PrintError> {
    print_with_entry(m, None, RoundForm::Loop)
}

/// Emit a closed workgroup map followed by a gather at every phase.
/// The pure Fe function receives (round, lane, left, right) and returns
/// two producer values and two source ports. Only this wrapper owns
/// storage and barriers. The caller supplies disjoint input/output bindings
/// and a zeroed status word, and checks status before consuming any tile.
pub fn print_exchange(m: &Module, root: FuncId, rounds: u32) -> Result<String, PrintError> {
    checked_exchange(m, root, rounds, None, None, 1)
}

/// Gather a seven-bit digit from the high end and insert it at the
/// position in binding 2. Pass the insertion position and group index
/// to the pure lane function before the usual four arguments.
pub fn print_digit_exchange(m: &Module, root: FuncId, depth: u32) -> Result<String, PrintError> {
    checked_exchange(m, root, 7, Some(depth), None, 1)
}

fn checked_exchange(
    m: &Module,
    root: FuncId,
    rounds: u32,
    depth: Option<u32>,
    table: Option<TableHeader>,
    tiles: u32,
) -> Result<String, PrintError> {
    let checked = crate::exchange::check(m, root, rounds, depth, table, tiles)
        .map_err(PrintError::Malformed)?;
    emit_exchange(checked)
}

pub fn emit_exchange(checked: CheckedExchange<'_>) -> Result<String, PrintError> {
    emit_exchange_rounds(checked, RoundForm::Loop)
}

/// Specializing the phase index also exposes the last scratch use.
/// All forms preserve the fault check before publication.
#[derive(Clone, Copy)]
pub enum RoundForm {
    Loop,
    Unrolled,
    /// Unroll with alternating scratch and fault pages. Requires twice the
    /// workgroup storage and only one cross-lane boundary per round.
    Alternating,
}

pub fn emit_exchange_rounds(
    checked: CheckedExchange<'_>,
    form: RoundForm,
) -> Result<String, PrintError> {
    let optimized = crate::bounds::optimize(checked.module(), checked.entry().root);
    let module = optimized.as_ref().unwrap_or(checked.module());
    print_with_entry(module, Some(Cooperative::Gather(checked.entry())), form).map(|(text, _)| text)
}

#[derive(Clone, Copy)]
enum Cooperative {
    Gather(ExchangeEntry),
    Grid(FuncId, crate::exchange::RegisterGrid),
}

pub(crate) fn register_grid(
    m: &Module,
    root: FuncId,
    grid: crate::exchange::RegisterGrid,
    max_threads: u32,
) -> Result<String, PrintError> {
    grid.check(m, root, max_threads)
        .map_err(PrintError::Malformed)?;
    let optimized = crate::bounds::optimize(m, root);
    print_with_entry(
        optimized.as_ref().unwrap_or(m),
        Some(Cooperative::Grid(root, grid)),
        RoundForm::Alternating,
    )
    .map(|(text, _)| text)
}

fn print_with_entry(
    m: &Module,
    exchange: Option<Cooperative>,
    form: RoundForm,
) -> Result<(String, PrintStats), PrintError> {
    let mut names = std::collections::HashSet::new();
    if let Some(Cooperative::Grid(_, grid)) = exchange {
        for r in 0..grid.rounds {
            names.insert(format!("digit{r}"));
        }
        names.insert("column".to_owned());
        names.insert("tile_snapshot".to_owned());
        names.insert("first".to_owned());
    }
    if exchange.is_some() {
        names.extend(
            [
                "physical_lane",
                "tile_index",
                "logical_group",
                "tile_in",
                "digit_pos",
                "low_mask",
                "tile_params",
                "tile_header",
                "tile_dest",
                "tile_out",
                "scratch",
                "failed",
                "group_count",
                "group_id",
                "lane",
                "base",
                "phase",
                "a",
                "b",
                "ports",
                "live",
                "workgroupBarrier",
                "atomicLoad",
                "atomicStore",
                "arrayLength",
            ]
            .map(str::to_owned),
        );
    }
    // Names of the stage's module-scope variables come first, so no item takes them.
    let mut buf_names = HashMap::new();
    if let Some(Cooperative::Grid(..) | Cooperative::Gather(ExchangeEntry { depth: Some(_), .. })) =
        exchange
    {
        buf_names.insert(2, "tile_params".to_owned());
    }
    let invocation = unique(&mut names, "invocation_x");
    if let Some(stage) = &m.stage {
        for b in &stage.manifest.buffers {
            buf_names.insert(b.slot, unique(&mut names, &format!("buf{}", b.slot)));
        }
    }
    let may_fault = m.may_fault();
    let can_fault = |id: usize| may_fault.get(id).copied().unwrap_or(false);
    let fault = may_fault
        .iter()
        .any(|&b| b)
        .then(|| unique(&mut names, "fault"));
    let entry_faults = m.stage.as_ref().is_some_and(|s| can_fault(s.root))
        || m.entry.as_ref().is_some_and(|e| can_fault(e.kernel));
    let status = (entry_faults || exchange.is_some())
        .then(|| (unique(&mut names, "Status"), unique(&mut names, "status")));
    let struct_names = m
        .structs
        .iter()
        .map(|s| unique(&mut names, &s.name))
        .collect();
    let func_names = m
        .functions
        .iter()
        .map(|f| unique(&mut names, &f.name))
        .collect();
    let mut p = Printer {
        m,
        struct_names,
        func_names,
        buf_names,
        invocation,
        may_fault,
        fault,
        status,
        module_names: names.clone(),
        stats: PrintStats::default(),
    };
    let mut out = String::new();
    if let Some(stage) = &m.stage {
        p.stage_declarations(stage, &mut out)?;
    }
    if let Some(fault) = &p.fault {
        writeln!(out, "var<private> {fault}: u32;").unwrap();
    }
    if let Some((ty, var)) = &p.status {
        writeln!(out, "struct {ty} {{\n  code: atomic<u32>,\n}}").unwrap();
        writeln!(
            out,
            "@group(1) @binding(0) var<storage, read_write> {var}: {ty};"
        )
        .unwrap();
    }
    for (i, s) in m.structs.iter().enumerate() {
        let mut fnames = std::collections::HashSet::new();
        writeln!(out, "struct {} {{", p.struct_names[i]).unwrap();
        for (fname, ty) in &s.fields {
            let n = unique(&mut fnames, fname);
            writeln!(out, "  {}: {},", n, p.ty(ty)).unwrap();
        }
        out.push_str("}\n");
    }
    for i in 0..m.functions.len() {
        p.function(i, &mut out)?;
    }
    if let Some(entry) = &m.entry {
        p.entry(entry.kernel, &mut names, &mut out)?;
    }
    if let Some(stage) = &m.stage {
        p.stage_entry(stage, &mut out)?;
    }
    if let Some(entry) = exchange {
        match entry {
            Cooperative::Gather(entry) => p.exchange_entry(entry, form, &mut out),
            Cooperative::Grid(root, grid) => p.register_entry(root, grid, &mut out),
        }
    }
    Ok((out, p.stats))
}

impl<'m> Printer<'m> {
    // Scatter inserts the register digit above the already processed low
    // bits. Every word has one writer, so alternating pages need only one
    // barrier per transition. A failing tile must still reach every barrier.
    fn register_entry(&self, root: FuncId, grid: crate::exchange::RegisterGrid, out: &mut String) {
        use crate::exchange::RegisterPass;
        let crate::exchange::RegisterGrid {
            pass,
            digit_bits,
            rounds,
            tiles,
        } = grid;
        let depth = digit_bits * rounds;
        let columns = 1u32 << pass.column_bits(depth);
        let size = 1 << depth;
        let radix = 1 << digit_bits;
        let lanes = size / radix;
        let words = size * tiles;
        let status = &self.status.as_ref().unwrap().1;
        let kernel = &self.func_names[root];
        let code = FaultKind::IndexOutOfBounds.code();
        let mut snapshot_check = String::new();
        let results = if let RegisterPass::FirstWithSnapshot { .. } = pass {
            writeln!(
                out,
                "@group(0) @binding(3) var<storage, read_write> tile_snapshot: array<u32>;"
            )
            .unwrap();
            snapshot_check = format!("arrayLength(&tile_snapshot) < {}u || ", size * columns);
            2 * radix
        } else {
            radix
        };
        writeln!(
            out,
            r#"
@group(0) @binding(0) var<storage, read> tile_in: array<u32>;
@group(0) @binding(1) var<storage, read_write> tile_out: array<u32>;
@group(0) @binding(2) var<storage, read> tile_params: array<u32>;
var<workgroup> scratch: array<u32, {scratch}>;
var<workgroup> failed: array<atomic<u32>, {tiles}>;
@compute @workgroup_size({threads})
fn main(@builtin(local_invocation_index) physical_lane: u32,
        @builtin(workgroup_id) group_id: vec3<u32>,
        @builtin(num_workgroups) group_count: vec3<u32>) {{
  if group_count.x != {groups}u || group_count.y != 1u || group_count.z != 1u ||
     arrayLength(&tile_in) < {length}u || arrayLength(&tile_out) < {length}u ||
     {snapshot_check}arrayLength(&tile_params) < 1u {{
    atomicStore(&{status}.code, {code}u);
    return;
  }}
  let digit_pos = tile_params[0];
  let tile_index = physical_lane % {tiles}u;
  let lane = physical_lane / {tiles}u;
  let column = group_id.x * {tiles}u + tile_index;
  let base = tile_index * {size}u;"#,
            scratch = 2 * words,
            threads = lanes * tiles,
            groups = columns / tiles,
            length = size * columns
        )
        .unwrap();
        // No early return on a table-dependent branch. The table is
        // immutable but uniformity analysis need not infer that fact.
        let valid = match pass {
            RegisterPass::Square => format!("digit_pos == 0u || digit_pos == {depth}u"),
            RegisterPass::First { .. } | RegisterPass::FirstWithSnapshot { .. } => {
                "digit_pos == 0u".into()
            }
            RegisterPass::Second { first_bits } => format!("digit_pos == {first_bits}u"),
        };
        writeln!(out, "  var live = {valid};").unwrap();
        writeln!(
            out,
            "  if !live {{ atomicStore(&{status}.code, {code}u); }}"
        )
        .unwrap();
        for r in 0..rounds {
            let args = (0..radix)
                .map(|i| {
                    let offset = i * lanes;
                    if r == 0 {
                        format!("tile_in[column + (lane + {offset}u) * {columns}u]")
                    } else {
                        let address = ((r - 1) % 2) * words + offset;
                        format!("scratch[base + lane + {address}u]")
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(out, "  var digit{r}: array<u32, {results}>;").unwrap();
            writeln!(out, "  if live {{").unwrap();
            writeln!(
                out,
                "    digit{r} = {kernel}(digit_pos, column, {r}u, lane, {args});"
            )
            .unwrap();
            if let Some(fault) = &self.fault {
                writeln!(
                    out,
                    "    if {fault} != 0u {{ atomicStore(&failed[tile_index], {fault}); }}"
                )
                .unwrap();
            }
            writeln!(out, "  }}").unwrap();
            if r + 1 < rounds {
                let stride = 1 << (digit_bits * r);
                for i in 0..radix {
                    let offset = (r % 2) * words + i * stride;
                    writeln!(out, "  scratch[base + (lane / {stride}u) * {}u + lane % {stride}u + {offset}u] = digit{r}[{i}];", stride*radix).unwrap();
                }
            }
            if r + 1 < rounds || self.fault.is_some() {
                writeln!(out, "  workgroupBarrier();").unwrap();
            }
            if self.fault.is_some() {
                writeln!(
                    out,
                    "  live = live && atomicLoad(&failed[tile_index]) == 0u;"
                )
                .unwrap();
            }
        }
        writeln!(out, "  if live {{").unwrap();
        // The producer returns prefix ports in residual-row-major order.
        // Publish only after the same tile-wide fault check as the main
        // result. Each (row, column, prefix frequency) has a unique owner.
        if let RegisterPass::FirstWithSnapshot { prefix_bits, .. } = pass {
            let prefix = 1u32 << prefix_bits;
            for i in 0..radix {
                let offset = i / prefix * lanes;
                let frequency = i % prefix;
                let port = radix + i;
                writeln!(out, "    tile_snapshot[((lane + {offset}u) * {columns}u + column) * {prefix}u + {frequency}u] = digit0[{port}];").unwrap();
            }
        }
        for i in 0..radix {
            let k = format!("(lane + {}u)", i * lanes);
            writeln!(out, "    tile_out[select({k} * {columns}u + column, column * {size}u + {k}, digit_pos == 0u)] = digit{}[{i}];", rounds-1).unwrap();
        }
        writeln!(out, "  }} else if lane == 0u {{").unwrap();
        writeln!(out, "    let first = atomicLoad(&failed[tile_index]);").unwrap();
        writeln!(
            out,
            "    if first != 0u {{ atomicStore(&{status}.code, first); }}"
        )
        .unwrap();
        writeln!(out, "  }}\n}}").unwrap();
    }

    fn exchange_entry(&self, entry: ExchangeEntry, form: RoundForm, out: &mut String) {
        let ExchangeEntry {
            root,
            rounds,
            depth,
            tiles,
            table,
        } = entry;
        let split = matches!(table, Some(TableHeader::Separate | TableHeader::At(_)));
        let header = if split {
            "@group(0) @binding(3) var<storage, read> tile_header: array<u32>;"
        } else {
            ""
        };
        let (position, guard) = match table {
            Some(TableHeader::At(start)) => (
                format!("{start}u"),
                format!("tile_header[0] != {start}u || "),
            ),
            Some(TableHeader::Separate) => ("tile_header[0]".into(), String::new()),
            _ => ("tile_params[0]".into(), String::new()),
        };
        let status = &self.status.as_ref().unwrap().1;
        let kernel = &self.func_names[root];
        let code = FaultKind::IndexOutOfBounds.code();
        // Consecutive physical invocations span adjacent logical tiles.
        // Each tile retains its own fault word and 128-word scratch slice.
        let alternating = matches!(form, RoundForm::Alternating);
        let fixed = match (depth, table) {
            (Some(d), Some(TableHeader::At(start))) => {
                let plan = crate::dispatch::DigitDispatch::new(d, tiles, start)
                    .expect("checked digit geometry");
                let plan = if alternating {
                    plan.alternating()
                } else {
                    plan
                };
                out.insert_str(0, &plan.header());
                Some(plan)
            }
            _ => None,
        };
        let words = fixed.map_or(128 * tiles, |p| p.words());
        let threads = fixed.map_or(64 * tiles, |p| p.threads());
        let (failure_ty, failed, index, remap, group, offset) = if tiles == 1 {
            (
                "atomic<u32>".to_string(),
                "failed",
                "lane",
                String::new(),
                "group_id.x",
                "",
            )
        } else {
            (
                format!("array<atomic<u32>, {tiles}>"),
                "failed[tile_index]",
                "physical_lane",
                format!(
                    "  let tile_index = physical_lane % {tiles}u;\n  let lane = physical_lane / {tiles}u;\n  let logical_group = group_id.x * {tiles}u + tile_index;\n"
                ),
                "logical_group",
                "128u * tile_index + ",
            )
        };
        let scratch_words = if alternating { 2 * words } else { words };
        let failure_ty = if alternating {
            format!("array<atomic<u32>, {}>", 2 * tiles)
        } else {
            failure_ty
        };
        let flag = |page: u32| {
            if !alternating {
                failed.to_string()
            } else if tiles == 1 {
                format!("failed[{page}u]")
            } else {
                format!("failed[{}u + tile_index]", page * tiles)
            }
        };
        // Insert the seven lane/port bits between two disjoint fields
        // of the group index. Every destination has exactly one writer.
        let (binding, layout, args) = if let Some(depth) = depth {
            let stride = 1u32 << (depth - 7);
            let limit = depth - 7;
            let groups = fixed.map_or(stride / tiles, |p| p.groups());
            (
                "@group(0) @binding(2) var<storage, read> tile_params: array<u32>;",
                format!(
                    r#"
  let digit_pos = {position};
  if {guard}group_count.x != {groups}u || digit_pos > {limit}u {{
    atomicStore(&{status}.code, {code}u);
    return;
  }}
  let low_mask = (1u << digit_pos) - 1u;
  let tile_dest = (({group} & ~low_mask) << 7u) | ({group} & low_mask) | (lane << digit_pos);
  let base = {group} + lane * {stride}u;
  var a = tile_in[base];
  var b = tile_in[base + 64u * {stride}u];"#
                ),
                format!("digit_pos, {group}, "),
            )
        } else {
            (
                "",
                String::from(
                    r#"
  let digit_pos = 0u;
  let tile_dest = group_id.x * 128u + lane;
  var a = tile_in[tile_dest];
  var b = tile_in[tile_dest + 64u];"#,
                ),
                String::new(),
            )
        };
        // A lane fault ends the pure call only. All lanes reach each
        // emitted barrier, including after a failure.
        // A page contains both data and a fault flag. Either synchronize
        // before reuse, or write the other page until the next barrier.
        writeln!(
            out,
            r#"
@group(0) @binding(0) var<storage, read> tile_in: array<u32>;
@group(0) @binding(1) var<storage, read_write> tile_out: array<u32>;
{binding}
{header}
var<workgroup> scratch: array<u32, {scratch_words}>;
var<workgroup> failed: {failure_ty};
@compute @workgroup_size({threads})
fn main(@builtin(workgroup_id) group_id: vec3<u32>,
        @builtin(num_workgroups) group_count: vec3<u32>,
        @builtin(local_invocation_index) {index}: u32) {{
{remap}  if group_count.y != 1u || group_count.z != 1u ||
     group_count.x > arrayLength(&tile_in) / {words}u ||
     group_count.x > arrayLength(&tile_out) / {words}u {{
    atomicStore(&{status}.code, {code}u);
    return;
  }}
{layout}
  var live = true;"#
        )
        .unwrap();
        let copies = match form {
            RoundForm::Loop => 1,
            RoundForm::Unrolled | RoundForm::Alternating => rounds,
        };
        for phase in 0..copies {
            match form {
                RoundForm::Loop => {
                    writeln!(out, "  for (var phase = 0u; phase < {rounds}u; phase++) {{")
                }
                RoundForm::Unrolled | RoundForm::Alternating => {
                    writeln!(out, "  {{\n    let phase={phase}u;")
                }
            }
            .unwrap();
            // No subsequent phase overwrites either scratch or failed
            // after the final gather. Each lane publishes only its own
            // registers. The store-to-gather barrier is still mandatory.
            let page = phase % 2;
            let failed = flag(page);
            let check = self.fault.as_ref().map_or_else(String::new, |fault| {
                format!("if {fault} != 0u {{ atomicStore(&{failed}, {fault}); }}")
            });
            let offset = if alternating && page == 1 {
                format!("{words}u + {offset}")
            } else {
                offset.to_string()
            };
            // After the first failing phase neither page is ever written
            // again. An untouched second flag must never revive the tile.
            let prior = if alternating { "live && " } else { "" };
            let reuse =
                if alternating || (matches!(form, RoundForm::Unrolled) && phase + 1 == rounds) {
                    ""
                } else {
                    "    workgroupBarrier();\n"
                };
            writeln!(
                out,
                r#"    var ports: array<u32, 4>;
    if live {{
      ports = {kernel}({args}phase, lane, a, b);
      {check}
      if ports[2] >= 128u || ports[3] >= 128u {{
        atomicStore(&{failed}, {code}u);
      }}
      scratch[{offset}2u * lane] = ports[0];
      scratch[{offset}2u * lane + 1u] = ports[1];
    }}
    workgroupBarrier();
    live = {prior}atomicLoad(&{failed}) == 0u;
    if live {{
      a = scratch[{offset}ports[2]];
      b = scratch[{offset}ports[3]];
    }}
{reuse}  }}"#
            )
            .unwrap();
        }
        // Only the page of the first failed round can be nonzero.
        let failure = if alternating {
            format!("atomicLoad(&{}) | atomicLoad(&{})", flag(0), flag(1))
        } else {
            format!("atomicLoad(&{failed})")
        };
        writeln!(
            out,
            r#"  if live {{
    tile_out[tile_dest] = a;
    tile_out[tile_dest + (64u << digit_pos)] = b;
  }} else if lane == 0u {{
    atomicStore(&{status}.code, {failure});
  }}
}}"#
        )
        .unwrap();
    }

    fn ty(&self, t: &Ty) -> String {
        match t {
            Ty::Bool => "bool".into(),
            Ty::U32 => "u32".into(),
            Ty::I32 => "i32".into(),
            Ty::Array { elem, len } => format!("array<{}, {}>", self.ty(elem), len),
            Ty::Struct(id) => self.struct_names[*id].clone(),
        }
    }

    /// The storage bindings of a stage and the variable that carries the invocation position
    /// into the stage's functions (a built-in input reaches only the entry point).
    fn stage_declarations(&self, stage: &Stage, out: &mut String) -> Result<(), PrintError> {
        for b in &stage.manifest.buffers {
            let access = match b.access {
                Access::Read => "read",
                Access::ReadWrite => "read_write",
            };
            if !matches!(b.elem, Ty::U32 | Ty::I32) {
                return Err(PrintError::Malformed(format!(
                    "buffer element type {} at slot {}",
                    b.elem, b.slot
                )));
            }
            writeln!(
                out,
                "@group(0) @binding({}) var<storage, {access}> {}: array<{}>;",
                b.slot,
                self.buf_names[&b.slot],
                self.ty(&b.elem)
            )
            .unwrap();
        }
        writeln!(out, "var<private> {}: u32;", self.invocation).unwrap();
        Ok(())
    }

    /// The compute entry point of a stage: it records the invocation position and runs the
    /// stage's root function. Bounds are the stage's own business.
    fn stage_entry(&self, stage: &Stage, out: &mut String) -> Result<(), PrintError> {
        let root = self
            .m
            .functions
            .get(stage.root)
            .ok_or_else(|| PrintError::Malformed("stage root out of range".into()))?;
        if !root.params.is_empty() || root.ret.is_some() {
            return Err(PrintError::Malformed(
                "a stage root takes no arguments and returns nothing".into(),
            ));
        }
        writeln!(out, "@compute @workgroup_size(64)").unwrap();
        writeln!(
            out,
            "fn main(@builtin(global_invocation_id) id: vec3<u32>) {{"
        )
        .unwrap();
        writeln!(out, "  {} = id.x;", self.invocation).unwrap();
        writeln!(out, "  {}();", self.func_names[stage.root]).unwrap();
        self.store_status(stage.root, out);
        writeln!(out, "}}").unwrap();
        Ok(())
    }

    /// At the end of an entry point: report the code of a fault, if `root` can fault.
    fn store_status(&self, root: FuncId, out: &mut String) {
        if let (Some(fault), Some((_, status))) = (&self.fault, &self.status)
            && self.may_fault[root]
        {
            writeln!(out, "  if {fault} != 0u {{").unwrap();
            writeln!(out, "    atomicStore(&{status}.code, {fault});").unwrap();
            writeln!(out, "  }}").unwrap();
        }
    }

    fn entry(
        &mut self,
        kernel: FuncId,

        names: &mut std::collections::HashSet<String>,
        out: &mut String,
    ) -> Result<(), PrintError> {
        let k = &self.m.functions[kernel];
        let ret = k
            .ret
            .as_ref()
            .ok_or_else(|| PrintError::Malformed("kernel without result".into()))?;
        let (in_ty, args): (String, Vec<String>) = if k.params.len() == 1 && !k.params[0].by_ref {
            (self.ty(&k.params[0].ty), vec!["input[id.x]".to_string()])
        } else {
            let sname = unique(names, "KernelInput");
            let mut fnames = std::collections::HashSet::new();
            let mut fields = String::new();
            let mut args = Vec::new();
            for p in &k.params {
                if p.by_ref {
                    return Err(PrintError::Malformed(
                        "kernel with by-reference parameter".into(),
                    ));
                }
                let n = unique(&mut fnames, &p.name);
                writeln!(fields, "  {}: {},", n, self.ty(&p.ty)).unwrap();
                args.push(format!("input[id.x].{n}"));
            }
            writeln!(out, "struct {sname} {{\n{fields}}}").unwrap();
            (sname, args)
        };
        writeln!(
            out,
            "@group(0) @binding(0) var<storage, read> input: array<{in_ty}>;"
        )
        .unwrap();
        writeln!(
            out,
            "@group(0) @binding(1) var<storage, read_write> output: array<{}>;",
            self.ty(ret)
        )
        .unwrap();
        writeln!(out, "@compute @workgroup_size(64)").unwrap();
        writeln!(
            out,
            "fn main(@builtin(global_invocation_id) id: vec3<u32>) {{"
        )
        .unwrap();
        writeln!(out, "  if id.x >= arrayLength(&input) {{").unwrap();
        writeln!(out, "    return;").unwrap();
        writeln!(out, "  }}").unwrap();
        let call = format!("{}({})", self.func_names[kernel], args.join(", "));
        if let (Some(fault), Some((_, status))) = (&self.fault, &self.status)
            && self.may_fault[kernel]
        {
            // A forwarded return expression can operate on a callee's zero fallback.
            let result = unique(names, "result");
            writeln!(out, "  let {result} = {call};").unwrap();
            writeln!(out, "  if {fault} != 0u {{").unwrap();
            writeln!(out, "    atomicStore(&{status}.code, {fault});").unwrap();
            writeln!(out, "    return;").unwrap();
            writeln!(out, "  }}").unwrap();
            writeln!(out, "  output[id.x] = {result};").unwrap();
        } else {
            writeln!(out, "  output[id.x] = {call};").unwrap();
        }
        writeln!(out, "}}").unwrap();
        Ok(())
    }

    fn function(&mut self, idx: usize, out: &mut String) -> Result<(), PrintError> {
        let f = &self.m.functions[idx];
        let mut names = self.module_names.clone();
        let param_names: Vec<String> = f
            .params
            .iter()
            .map(|p| unique(&mut names, &p.name))
            .collect();
        let local_names: Vec<String> = f
            .locals
            .iter()
            .map(|l| unique(&mut names, &l.name))
            .collect();
        let mut cx = FnCtx {
            f,
            local_names,
            param_names,
            frames: Vec::new(),
            next_frame: 0,
            flags: Vec::new(),
            flag_of: HashMap::new(),
            names,
        };
        let mut body = String::new();
        self.stmts(&mut cx, &f.body, 1, &mut body)?;
        let params: Vec<String> = f
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| {
                if p.by_ref {
                    format!("{}: ptr<function, {}>", cx.param_names[i], self.ty(&p.ty))
                } else {
                    format!("{}: {}", cx.param_names[i], self.ty(&p.ty))
                }
            })
            .collect();
        write!(out, "fn {}({})", self.func_names[idx], params.join(", ")).unwrap();
        if let Some(r) = &f.ret {
            write!(out, " -> {}", self.ty(r)).unwrap();
        }
        out.push_str(" {\n");
        for (i, l) in f.locals.iter().enumerate() {
            writeln!(out, "  var {}: {};", cx.local_names[i], self.ty(&l.ty)).unwrap();
        }
        for fl in &cx.flags {
            writeln!(out, "  var {fl}: bool;").unwrap();
        }
        out.push_str(&body);
        out.push_str("}\n");
        Ok(())
    }

    fn place(&self, cx: &FnCtx, p: &Place) -> Result<String, PrintError> {
        let (mut s, mut ty, by_ref) = match p.var {
            Var::Local(i) => (cx.local_names[i].clone(), cx.f.locals[i].ty.clone(), false),
            Var::Param(i) => (
                cx.param_names[i].clone(),
                cx.f.params[i].ty.clone(),
                cx.f.params[i].by_ref,
            ),
        };
        if by_ref {
            s = if p.path.is_empty() {
                format!("*{s}")
            } else {
                format!("(*{s})")
            };
        }
        for step in &p.path {
            match (step, ty) {
                (Step::Field(i), Ty::Struct(id)) => {
                    let (fname, fty) = &self.m.structs[id].fields[*i];
                    // field names are sanitized per struct in order of declaration
                    let mut names = std::collections::HashSet::new();
                    let mut printed = String::new();
                    for (j, (n, _)) in self.m.structs[id].fields.iter().enumerate() {
                        let u = unique(&mut names, n);
                        if j == *i {
                            printed = u;
                        }
                    }
                    let _ = fname;
                    write!(s, ".{printed}").unwrap();
                    ty = fty.clone();
                }
                (Step::Index(e), Ty::Array { elem, .. }) => {
                    write!(s, "[{}]", self.expr(cx, e)?).unwrap();
                    ty = *elem;
                }
                (step, ty) => {
                    return Err(PrintError::Malformed(format!(
                        "place step {step:?} on type {ty}"
                    )));
                }
            }
        }
        Ok(s)
    }

    /// A pointer to a place, for a `by_ref` argument.
    fn place_ptr(&self, cx: &FnCtx, p: &Place) -> Result<String, PrintError> {
        if let Var::Param(i) = p.var
            && cx.f.params[i].by_ref
            && p.path.is_empty()
        {
            return Ok(cx.param_names[i].clone());
        }
        Ok(format!("&{}", self.place(cx, p)?))
    }

    fn atom(&self, cx: &FnCtx, e: &Expr) -> Result<String, PrintError> {
        let s = self.expr(cx, e)?;
        Ok(match e {
            Expr::ConstBool(_)
            | Expr::ConstU32(_)
            | Expr::Read(_)
            | Expr::Call { .. }
            | Expr::Cast { .. }
            | Expr::MakeStruct { .. }
            | Expr::MakeArray { .. }
            | Expr::ArrayRepeat { .. }
            | Expr::Select { .. }
            | Expr::GlobalX
            | Expr::BufLen { .. }
            | Expr::BufLoad { .. } => s,
            Expr::ConstI32(v) if *v >= 0 => s,
            _ => format!("({s})"),
        })
    }

    fn expr(&self, cx: &FnCtx, e: &Expr) -> Result<String, PrintError> {
        Ok(match e {
            Expr::ConstBool(b) => b.to_string(),
            Expr::ConstU32(w) => format!("{w}u"),
            Expr::ConstI32(w) => {
                if *w == i32::MIN {
                    "bitcast<i32>(2147483648u)".to_string()
                } else {
                    format!("{w}i")
                }
            }
            Expr::Read(p) => self.place(cx, p)?,
            Expr::Unary(op, a) => {
                let a = self.atom(cx, a)?;
                match op {
                    UnOp::Neg => format!("-{a}"),
                    UnOp::Not => format!("!{a}"),
                    UnOp::BitNot => format!("~{a}"),
                }
            }
            Expr::Binary(op, a, b) => {
                let sym = match op {
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Mul => "*",
                    BinOp::DivNonZero => "/",
                    BinOp::RemNonZero => "%",
                    BinOp::And | BinOp::LAnd => "&",
                    BinOp::Or | BinOp::LOr => "|",
                    BinOp::Xor => "^",
                    BinOp::Shl => "<<",
                    BinOp::Shr => ">>",
                    BinOp::Eq => "==",
                    BinOp::Ne => "!=",
                    BinOp::Lt => "<",
                    BinOp::Le => "<=",
                    BinOp::Gt => ">",
                    BinOp::Ge => ">=",
                };
                let lhs = self.atom(cx, a)?;
                let rhs = if matches!(op, BinOp::Shl | BinOp::Shr)
                    && self.m.expr_ty(cx.f, b) == Ty::I32
                {
                    format!("bitcast<u32>({})", self.expr(cx, b)?)
                } else {
                    self.atom(cx, b)?
                };
                format!("{lhs} {sym} {rhs}")
            }
            Expr::Cast { to, value } => {
                let from = self.m.expr_ty(cx.f, value);
                let v = self.expr(cx, value)?;
                match (&from, to) {
                    (Ty::U32, Ty::I32) => format!("bitcast<i32>({v})"),
                    (Ty::I32, Ty::U32) => format!("bitcast<u32>({v})"),
                    (a, b) if a == b => v,
                    (Ty::Bool, Ty::U32) => format!("u32({v})"),
                    (Ty::Bool, Ty::I32) => format!("i32({v})"),
                    (a, b) => {
                        return Err(PrintError::Malformed(format!("cast from {a} to {b}")));
                    }
                }
            }
            Expr::MakeStruct { id, fields } => {
                let parts: Result<Vec<_>, _> = fields.iter().map(|f| self.expr(cx, f)).collect();
                format!("{}({})", self.struct_names[*id], parts?.join(", "))
            }
            Expr::MakeArray { elem, items } => {
                let parts: Result<Vec<_>, _> = items.iter().map(|f| self.expr(cx, f)).collect();
                format!(
                    "array<{}, {}>({})",
                    self.ty(elem),
                    items.len(),
                    parts?.join(", ")
                )
            }
            Expr::ArrayRepeat { elem, len, value } => {
                let zero = matches!(
                    **value,
                    Expr::ConstBool(false) | Expr::ConstU32(0) | Expr::ConstI32(0)
                );
                if zero {
                    format!("array<{}, {}>()", self.ty(elem), len)
                } else {
                    let v = self.expr(cx, value)?;
                    format!(
                        "array<{}, {}>({})",
                        self.ty(elem),
                        len,
                        vec![v; *len as usize].join(", ")
                    )
                }
            }
            Expr::Call { func, args } => self.call(cx, *func, args)?,
            Expr::GlobalX => self.invocation.clone(),
            Expr::BufLen { slot } => format!("arrayLength(&{})", self.buf_name(*slot)?),
            Expr::BufLoad { slot, index, .. } => {
                format!("{}[{}]", self.buf_name(*slot)?, self.expr(cx, index)?)
            }
            Expr::Select { cond, a, b } => format!(
                "select({}, {}, {})",
                self.expr(cx, b)?,
                self.expr(cx, a)?,
                self.expr(cx, cond)?
            ),
        })
    }

    fn buf_name(&self, slot: u32) -> Result<&str, PrintError> {
        self.buf_names
            .get(&slot)
            .map(String::as_str)
            .ok_or_else(|| PrintError::Malformed(format!("no buffer is bound at slot {slot}")))
    }

    fn call(&self, cx: &FnCtx, func: FuncId, args: &[Arg]) -> Result<String, PrintError> {
        let parts: Result<Vec<_>, _> = args
            .iter()
            .map(|a| match a {
                Arg::Value(e) => self.expr(cx, e),
                Arg::Ref(p) => self.place_ptr(cx, p),
            })
            .collect();
        Ok(format!("{}({})", self.func_names[func], parts?.join(", ")))
    }

    fn stmts(
        &mut self,
        cx: &mut FnCtx,
        body: &[Stmt],
        depth: usize,
        out: &mut String,
    ) -> Result<(), PrintError> {
        for s in body {
            self.stmt(cx, s, depth, out)?;
            // A fault returns: what follows it in the same list never runs.
            if matches!(s, Stmt::Fault(_)) {
                break;
            }
        }
        Ok(())
    }

    /// Whether `s` itself, not a statement nested in it, evaluates a call of a function that
    /// can fault.
    fn calls_faulting(&self, s: &Stmt) -> bool {
        let mut found = matches!(s, Stmt::Call { func, .. } if self.may_fault[*func]);
        s.each_expr(&mut |e| {
            visit_expr(e, &mut |x| {
                if let Expr::Call { func, .. } = x
                    && self.may_fault[*func]
                {
                    found = true;
                }
            })
        });
        found
    }

    /// A zero value of `t`, for a function that returns after a fault.
    fn zero(&self, t: &Ty) -> String {
        match t {
            Ty::Bool => "false".into(),
            Ty::U32 => "0u".into(),
            Ty::I32 => "0i".into(),
            _ => format!("{}()", self.ty(t)),
        }
    }

    /// The return that leaves a function after a fault.
    fn fault_return(&self, cx: &FnCtx) -> String {
        match &cx.f.ret {
            None => "return;".into(),
            Some(t) => format!("return {};", self.zero(t)),
        }
    }

    /// The test after a statement that called a function that can fault.
    fn fault_test(&self, cx: &FnCtx, pad: &str, out: &mut String) -> Result<(), PrintError> {
        let fault = self.fault.as_ref().ok_or_else(|| {
            PrintError::Malformed("a call that can fault but no fault variable".into())
        })?;
        writeln!(out, "{pad}if {fault} != 0u {{").unwrap();
        writeln!(out, "{pad}  {}", self.fault_return(cx)).unwrap();
        writeln!(out, "{pad}}}").unwrap();
        Ok(())
    }

    fn stmt(
        &mut self,
        cx: &mut FnCtx,
        s: &Stmt,
        depth: usize,
        out: &mut String,
    ) -> Result<(), PrintError> {
        let pad = "  ".repeat(depth);
        match s {
            Stmt::Assign { place, value } => {
                writeln!(
                    out,
                    "{pad}{} = {};",
                    self.place(cx, place)?,
                    self.expr(cx, value)?
                )
                .unwrap();
                if self.calls_faulting(s) {
                    self.fault_test(cx, &pad, out)?;
                }
            }
            Stmt::If { cond, then, els } => {
                let cond_text = self.expr(cx, cond)?;
                if self.calls_faulting(s) {
                    // The branch must not run on the value of a call that faulted.
                    let name = unique(&mut cx.names, "cond");
                    writeln!(out, "{pad}let {name} = {cond_text};").unwrap();
                    self.fault_test(cx, &pad, out)?;
                    writeln!(out, "{pad}if {name} {{").unwrap();
                } else {
                    writeln!(out, "{pad}if {cond_text} {{").unwrap();
                }
                self.stmts(cx, then, depth + 1, out)?;
                if els.is_empty() {
                    writeln!(out, "{pad}}}").unwrap();
                } else {
                    writeln!(out, "{pad}}} else {{").unwrap();
                    self.stmts(cx, els, depth + 1, out)?;
                    writeln!(out, "{pad}}}").unwrap();
                }
            }
            Stmt::Loop { body } => {
                writeln!(out, "{pad}loop {{").unwrap();
                self.nested(cx, PKind::Loop, body, depth, out, |_| {})?;
                writeln!(out, "{pad}}}").unwrap();
                self.after_frame(cx, depth, out)?;
            }
            Stmt::Block { body } => {
                writeln!(out, "{pad}switch 0u {{").unwrap();
                writeln!(out, "{pad}  default {{").unwrap();
                self.nested(cx, PKind::Switch, body, depth + 1, out, |_| {})?;
                writeln!(out, "{pad}  }}").unwrap();
                writeln!(out, "{pad}}}").unwrap();
                self.after_frame(cx, depth, out)?;
            }
            Stmt::Leave(d) => {
                let idx = cx
                    .frames
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(_, f)| f.kind == PKind::Switch)
                    .nth(*d as usize)
                    .map(|(i, _)| i)
                    .ok_or_else(|| PrintError::Malformed(format!("leave({d}) without a block")))?;
                self.exit(cx, idx, ExitKind::Leave, None, depth, out);
            }
            Stmt::Break => {
                let idx = cx
                    .frames
                    .iter()
                    .rposition(|f| f.kind == PKind::Loop)
                    .ok_or_else(|| PrintError::Malformed("break outside a loop".into()))?;
                self.exit(cx, idx, ExitKind::Break, None, depth, out);
            }
            Stmt::Continue => {
                if !cx.frames.iter().any(|f| f.kind == PKind::Loop) {
                    return Err(PrintError::Malformed("continue outside a loop".into()));
                }
                writeln!(out, "{pad}continue;").unwrap();
            }
            Stmt::Return(None) => writeln!(out, "{pad}return;").unwrap(),
            Stmt::Return(Some(e)) => writeln!(out, "{pad}return {};", self.expr(cx, e)?).unwrap(),
            Stmt::Call { func, args } => {
                writeln!(out, "{pad}{};", self.call(cx, *func, args)?).unwrap();
                if self.calls_faulting(s) {
                    self.fault_test(cx, &pad, out)?;
                }
            }
            Stmt::BufStore {
                slot, index, value, ..
            } => {
                writeln!(
                    out,
                    "{pad}{}[{}] = {};",
                    self.buf_name(*slot)?,
                    self.expr(cx, index)?,
                    self.expr(cx, value)?
                )
                .unwrap();
                if self.calls_faulting(s) {
                    self.fault_test(cx, &pad, out)?;
                }
            }
            Stmt::Fault(code) => {
                let fault = self
                    .fault
                    .as_ref()
                    .ok_or_else(|| PrintError::Malformed("a fault but no fault variable".into()))?;
                writeln!(out, "{pad}{fault} = {code}u;").unwrap();
                writeln!(out, "{pad}{}", self.fault_return(cx)).unwrap();
            }
        }
        Ok(())
    }

    fn nested(
        &mut self,
        cx: &mut FnCtx,
        kind: PKind,
        body: &[Stmt],
        depth: usize,
        out: &mut String,
        _f: impl FnOnce(&mut FnCtx),
    ) -> Result<(), PrintError> {
        cx.next_frame += 1;
        let id = cx.next_frame;
        cx.frames.push(PFrame {
            id,
            kind,
            pending: Vec::new(),
        });
        self.stmts(cx, body, depth + 1, out)
    }

    /// Pops the innermost frame and prints the flag tests that it left behind.
    fn after_frame(
        &mut self,
        cx: &mut FnCtx,
        depth: usize,
        out: &mut String,
    ) -> Result<(), PrintError> {
        let frame = cx.frames.pop().expect("frame");
        let pad = "  ".repeat(depth);
        for p in frame.pending {
            let idx = cx
                .frames
                .iter()
                .position(|f| f.id == p.target)
                .ok_or_else(|| PrintError::Malformed("exit target vanished".into()))?;
            writeln!(out, "{pad}if {} {{", cx.flags[p.flag]).unwrap();
            self.exit(cx, idx, p.kind, Some(p.flag), depth + 1, out);
            writeln!(out, "{pad}}}").unwrap();
        }
        Ok(())
    }

    /// Print an exit to the frame at `target`. `carried` is the flag when this
    /// continues an exit that was already started.
    fn exit(
        &mut self,
        cx: &mut FnCtx,
        target: usize,
        kind: ExitKind,
        carried: Option<usize>,
        depth: usize,
        out: &mut String,
    ) {
        let pad = "  ".repeat(depth);
        let top = cx.frames.len() - 1;
        if target == top {
            if let Some(fl) = carried {
                writeln!(out, "{pad}{} = false;", cx.flags[fl]).unwrap();
            }
            writeln!(out, "{pad}break;").unwrap();
            return;
        }
        let target_id = cx.frames[target].id;
        let flag = match carried {
            Some(f) => f,
            None => {
                let key = (target_id, kind as u8);
                let f = match cx.flag_of.get(&key) {
                    Some(&f) => f,
                    None => {
                        let n = unique(&mut cx.names, "exit");
                        cx.flags.push(n);
                        cx.flag_of.insert(key, cx.flags.len() - 1);
                        cx.flags.len() - 1
                    }
                };
                self.stats.flag_exits += 1;
                writeln!(out, "{pad}{} = true;", cx.flags[f]).unwrap();
                f
            }
        };
        writeln!(out, "{pad}break;").unwrap();
        let top_frame = &mut cx.frames[top];
        if !top_frame
            .pending
            .iter()
            .any(|p| p.flag == flag && p.target == target_id && p.kind == kind)
        {
            top_frame.pending.push(PPending {
                flag,
                target: target_id,
                kind,
            });
        }
    }
}
