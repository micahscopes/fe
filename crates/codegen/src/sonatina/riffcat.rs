//! Ordered sonatina-ir/1 projection of an optimized module. Display names are
//! outside the graph, so renaming an artifact does not change its address.
use super::LowerError;
use serde_json::{Value as Json, json};
use sonatina_ir::{
    BlockId, Function, GlobalVariableRef, Immediate, Module, Type, Value, ValueId,
    global_variable::GvInitializer,
    ir_writer::{FuncWriteCtx, IrWrite},
    module::{FuncRef, ModuleCtx},
    object::Directive,
    types::EnumVariantRef,
    visitor::Visitor,
};
use std::collections::HashMap;

fn field(dimension: &str, name: &str, kind: &str, value: Json) -> Json {
    json!({"dimension":dimension,"name":name,"value":{"kind":kind,"value":value}})
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
struct Node {
    children: Vec<Node>,
    fields: Vec<Json>,
}

impl Node {
    fn new(op: &str, ty: &str) -> Self {
        Self {
            fields: vec![
                field("structure", "op", "text", json!(op)),
                field("types", "type", "text", json!(ty)),
            ],
            children: vec![],
        }
    }

    fn statement(op: &str) -> Self {
        Self::new(op, "statement")
    }

    fn key(mut self, key: &str) -> Self {
        self.fields
            .push(field("structure", "key", "text", json!(key)));
        self
    }

    fn index(mut self, index: usize) -> Self {
        self.fields
            .push(field("structure", "index", "u64", json!(index)));
        self
    }

    fn payload(mut self, imm: Immediate) -> Self {
        let word = match imm {
            Immediate::EnumTag { value, .. } => value,
            _ => imm.zext(Type::I256).as_i256(),
        };
        self.fields.push(field(
            "constants",
            "value",
            "bytes",
            json!(word.to_u256().to_big_endian()),
        ));
        self
    }
}

#[derive(Default)]
struct Graph {
    nodes: Vec<Json>,
    children: Vec<Json>,
}

fn entity(path: &str) -> Json {
    json!({"entity":{"kind":"lingo.node","owner":"sonatina","local":path}})
}

impl Graph {
    fn add(&mut self, path: &str, kind: &str, fields: Vec<Json>) {
        let key = entity(path);
        self.nodes
            .push(json!([key,{"key":key,"kind":kind,"fields":fields}]));
    }

    fn child(&mut self, parent: &str, label: &str) -> String {
        let path = format!("{parent}/{label}");
        self.children
            .push(json!({"parent":entity(parent),"label":label,"ordinal":0,"child":entity(&path)}));
        path
    }

    // Walk the list spine iteratively, even for very long basic blocks.
    fn append(&mut self, path: &str, node: Node) {
        self.add(path, "sonatina.node", node.fields);
        let mut tail = self.child(path, "children");
        for item in node.children {
            self.add(&tail, "sonatina.cons", vec![]);
            let path = self.child(&tail, "item");
            self.append(&path, item);
            tail = self.child(&tail, "next");
        }
        self.add(&tail, "sonatina.nil", vec![]);
    }

    fn finish(mut self, program: Node) -> Json {
        self.add("root", "sonatina.ir", vec![]);
        let body = self.child("root", "body");
        self.append(&body, program);
        let mut graph = json!({"graph_key":{"owner":{"kind":"lingo.entry","owner":"sonatina","local":"entry"},"local":"entry"},"edges":[]});
        graph["nodes"] = Json::Array(self.nodes);
        graph["children"] = Json::Array(self.children);
        graph
    }
}

fn ty_name(ctx: &ModuleCtx, ty: Type) -> String {
    let text = ty.dump_string(ctx);
    if ty.is_integral() {
        text.trim_start_matches('i').to_owned()
    } else {
        text
    }
}

fn results(ctx: &ModuleCtx, tys: impl Iterator<Item = Type>) -> String {
    let names = tys.map(|ty| ty_name(ctx, ty)).collect::<Vec<_>>();
    if names.is_empty() {
        "0".into()
    } else {
        names.join(",")
    }
}

struct Symbols {
    functions: HashMap<FuncRef, usize>,
    globals: HashMap<GlobalVariableRef, usize>,
}

struct Operands<'a> {
    symbols: &'a Symbols,
    func: &'a Function,
    blocks: HashMap<BlockId, usize>,
    values: HashMap<ValueId, usize>,
    args: Vec<Node>,
}

impl Visitor for Operands<'_> {
    fn visit_ty(&mut self, ty: &Type) {
        self.args
            .push(Node::new("type", &ty_name(&self.func.dfg.ctx, *ty)));
    }
    fn visit_block_id(&mut self, id: BlockId) {
        self.args
            .push(Node::statement("target").index(self.blocks[&id]));
    }
    fn visit_func_ref(&mut self, id: FuncRef) {
        self.args
            .push(Node::statement("function").index(self.symbols.functions[&id]));
    }
    fn visit_gv_ref(&mut self, id: GlobalVariableRef) {
        self.args
            .push(Node::statement("global").index(self.symbols.globals[&id]));
    }
    fn visit_enum_variant_ref(&mut self, id: EnumVariantRef) {
        self.args
            .push(Node::statement("variant").key(&id.dump_string(&self.func.dfg.ctx)));
    }
    fn visit_value_id(&mut self, id: ValueId) {
        let dfg = &self.func.dfg;
        let arg = match *dfg.value(id) {
            Value::Immediate { imm, ty } => {
                Node::new("literal", &ty_name(&dfg.ctx, ty)).payload(imm)
            }
            Value::Zero { ty } => {
                Node::new("literal", &ty_name(&dfg.ctx, ty)).payload(Immediate::I1(false))
            }
            Value::Global { gv, .. } => Node::statement("global").index(self.symbols.globals[&gv]),
            Value::Arg { .. } | Value::Inst { .. } => {
                Node::new("ref", "value").index(self.values[&id])
            }
        };
        self.args.push(arg);
    }
}

fn function(symbols: &Symbols, id: FuncRef, func: &Function) -> Result<Node, LowerError> {
    let ctx = &func.dfg.ctx;
    let mut node = ctx.func_sig(id, |sig| {
        Node::new(
            &sig.linkage().dump_string(ctx),
            &results(ctx, sig.ret_tys().iter().copied()),
        )
        .key(&format!("%{}", sig.name()))
    });
    let mut params = Node::statement("params");
    for &arg in &func.arg_values {
        params.children.push(Node::new(
            "parameter",
            &ty_name(ctx, func.dfg.value_ty(arg)),
        ));
    }
    node.children.push(params);

    // Number blocks by discovery, then bind every result before resolving
    // operands. A phi may use a value defined later in this order.
    let layout = &func.layout;
    let Some(entry) = layout.entry_block() else {
        return Err(LowerError::Unsupported(
            "Riffcat external declaration".into(),
        ));
    };
    let mut order = vec![entry];
    let mut blocks = HashMap::from([(entry, 0)]);
    let mut cursor = 0;
    while cursor < order.len() {
        let last = layout
            .last_inst_of(order[cursor])
            .ok_or_else(|| LowerError::Internal("empty Sonatina block".into()))?;
        cursor += 1;
        if let Some(branch) = func.dfg.branch_info(last) {
            for dest in branch.dests() {
                blocks.entry(dest).or_insert_with(|| {
                    order.push(dest);
                    order.len() - 1
                });
            }
        }
    }
    if order.len() != layout.iter_block().count() {
        return Err(LowerError::Unsupported("Riffcat unreachable block".into()));
    }
    let defs = order
        .iter()
        .flat_map(|&b| layout.iter_inst(b))
        .flat_map(|i| func.dfg.inst_results(i));
    let values = func
        .arg_values
        .iter()
        .chain(defs)
        .enumerate()
        .map(|(i, &v)| (v, i))
        .collect();
    let mut operands = Operands {
        symbols,
        func,
        blocks,
        values,
        args: vec![],
    };
    let writer = FuncWriteCtx::new(func, id);
    for b in order {
        let mut block = Node::statement("block");
        for i in layout.iter_inst(b) {
            let inst = func.dfg.inst(i);
            let dst = func.dfg.inst_results(i);
            let mut op = Node::new(
                inst.as_text(),
                &results(ctx, dst.iter().map(|&v| func.dfg.value_ty(v))),
            );
            // Multiple results occupy consecutive slots in the listed type order.
            if let Some(first) = dst.first() {
                op = op.index(operands.values[first]);
            }
            inst.accept(&mut operands);
            op.children = std::mem::take(&mut operands.args);
            // Embed and current-section symbols are not visited by Sonatina.
            if op.children.is_empty()
                && let Some((_, symbol)) = i.dump_string(&writer).split_once(' ')
            {
                op.children.push(Node::statement("symbol").key(symbol));
            }
            block.children.push(op);
        }
        node.children.push(block);
    }
    Ok(node)
}

/// Ordered IR before expansion into path-keyed entities. Long list spines
/// repeat their prefixes in the external graph, so cache the tree instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassGraph(Node, std::ops::Range<usize>);

impl PassGraph {
    /// Program metadata and ordered relative trees, before path expansion.
    /// The flag marks functions by construction, independent of linkage names.
    pub fn parts(
        &self,
    ) -> (
        &[Json],
        impl Iterator<Item = (bool, impl serde::Serialize + '_)>,
    ) {
        (
            &self.0.fields,
            self.0
                .children
                .iter()
                .enumerate()
                .map(|(i, child)| (self.1.contains(&i), child)),
        )
    }

    pub fn to_json(&self) -> Json {
        Graph::default().finish(self.0.clone())
    }
}

pub(super) fn graph(module: &Module) -> Result<PassGraph, LowerError> {
    let ctx = &module.ctx;
    let mut program = Node::statement("program")
        .key(&format!("\"{}\"", ctx.triple))
        .index(ctx.evm_fixed_memory_limit().unwrap_or(160) as usize);
    let funcs = module.func_store.funcs();
    let functions = funcs.iter().enumerate().map(|(i, &f)| (f, i)).collect();
    let globals = ctx.with_gv_store(|store| {
        store
            .all_gv_refs()
            .enumerate()
            .map(|(i, id)| {
                let gv = store.gv_data(id);
                let node = match &gv.initializer {
                    Some(GvInitializer::Immediate(imm))
                        if gv.is_const && gv.linkage.is_private() =>
                    {
                        Node::new("constant", &ty_name(ctx, gv.ty))
                            .key(&format!("${}", gv.symbol))
                            .payload(*imm)
                    }
                    _ => Node::statement("global_definition").key(&gv.dump_string(ctx)),
                };
                program.children.push(node);
                (id, i)
            })
            .collect()
    });
    let symbols = Symbols { functions, globals };
    let mut objects: Vec<_> = module.objects.values().collect();
    objects.sort_by_key(|obj| &obj.name.0);
    let mut entries = vec![];
    let mut extra = vec![];
    // The scalar recipe projects entry-only objects to function indices.
    // When there are embeds or data, retain the entire object table as well
    // so each entry remains associated with its owning object and section.
    let mut has_object_data = false;
    for obj in &objects {
        for section in &obj.sections {
            for directive in &section.directives {
                match directive {
                    Directive::Entry(f) => entries.push(*f),
                    _ => has_object_data = true,
                }
            }
        }
    }
    if has_object_data {
        for obj in objects {
            extra.push(Node::statement("object").key(&obj.dump_string(ctx)));
        }
    }
    if entries.is_empty() {
        entries.extend(
            funcs
                .iter()
                .copied()
                .filter(|&f| ctx.func_sig(f, |sig| sig.linkage().is_public())),
        );
    }
    for entry in entries {
        program
            .children
            .push(Node::statement("entry").index(symbols.functions[&entry]));
    }
    let first_function = program.children.len();
    for id in funcs {
        program
            .children
            .push(module.func_store.view(id, |f| function(&symbols, id, f))?);
    }
    // Preserve layout and object data outside the scalar recipe subset.
    ctx.with_ty_store(|store| {
        for ty in store.all_struct_data() {
            extra.push(Node::statement("type_definition").key(&ty.dump_string(ctx)));
        }
        for ty in store.all_enum_data() {
            extra.push(Node::statement("type_definition").key(&ty.dump_string(ctx)));
        }
    });
    let functions = first_function..program.children.len();
    program.children.extend(extra);
    Ok(PassGraph(program, functions))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_negative_literal_is_zero_extended_after_truncation() {
        let literal = Node::new("literal", "8").payload(Immediate::I8(-1));
        let mut expected = [0u8; 32];
        expected[31] = 255;
        assert_eq!(
            literal.fields[2],
            field("constants", "value", "bytes", json!(expected))
        );
    }
}
