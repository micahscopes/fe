//! Block graph to statement tree.
//!
//! The method follows "Beyond Relooper" (Ramsey): a walk of the dominator
//! tree of a reducible graph. A block that is the target of a back edge
//! becomes a `Loop`; a two-way branch becomes an `If`; a block with more than
//! one forward predecessor is placed after the construct of its immediate
//! dominator and reached with `Leave` from a `Block`.
//!
//! Additions for a target without labelled loop exits:
//!
//! * The first block (in reverse postorder) that a loop exits to and that the
//!   loop header dominates is placed directly after the loop and reached with
//!   `Break`. When a loop has no such block and every exit edge goes to one
//!   block, that block is the loop's exit and the transfer to it is emitted
//!   directly after the loop.
//! * Any other transfer that crosses a loop (a `Leave` to a block outside the
//!   loop, a `Continue` of an outer loop, a `Break` of an outer loop) sets a
//!   flag local, breaks the inner loop, and tests the flag after it.
//!   `StructureStats::flag_exits` counts these sites.

use std::collections::HashMap;

use crate::gir::*;

/// A block graph in the local form used by this crate.
#[derive(Clone, Debug)]
pub struct Cfg {
    pub blocks: Vec<CfgBlock>,
    pub entry: usize,
}

#[derive(Clone, Debug)]
pub struct CfgBlock {
    pub stmts: Vec<Stmt>,
    pub term: Term,
}

#[derive(Clone, Debug)]
pub enum Term {
    Goto(usize),
    Branch {
        cond: Expr,
        then_bb: usize,
        else_bb: usize,
    },
    Return(Option<Expr>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StructureStats {
    /// Transfers that cross a loop and need a flag local.
    pub flag_exits: usize,
    /// Reachable blocks that were emitted (each exactly once).
    pub emitted_blocks: usize,
    /// Blocks not reachable from the entry, which are dropped.
    pub unreachable_blocks: usize,
    pub loops: usize,
    pub breakable_blocks: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StructureError {
    Irreducible { function: String },
    Internal { function: String, message: String },
}

impl std::fmt::Display for StructureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StructureError::Irreducible { function } => {
                write!(
                    f,
                    "internal error: the block graph of `{function}` is not reducible"
                )
            }
            StructureError::Internal { function, message } => {
                write!(f, "internal error structuring `{function}`: {message}")
            }
        }
    }
}

impl std::error::Error for StructureError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Leave,
    Break,
    Continue,
}

#[derive(Clone, Debug)]
struct Pending {
    flag: usize,
    target: usize,
    kind: Kind,
}

#[derive(Clone, Debug)]
enum FrameKind {
    Block {
        target: usize,
    },
    Loop {
        header: usize,
        exit: Option<usize>,
        pending: Vec<Pending>,
    },
}

#[derive(Clone, Debug)]
struct Frame {
    id: usize,
    kind: FrameKind,
}

struct Ctx<'a> {
    name: &'a str,
    cfg: &'a Cfg,
    rpo: Vec<usize>,
    reachable: Vec<bool>,
    idom: Vec<usize>,
    children: Vec<Vec<usize>>,
    is_header: Vec<bool>,
    loop_set: HashMap<usize, Vec<bool>>,
    merge: Vec<bool>,
    cand: HashMap<usize, Option<usize>>,
    owner: Vec<Option<usize>>,
    locals: &'a mut Vec<LocalDecl>,
    flags: HashMap<(usize, u8), usize>,
    next_frame: usize,
    stats: StructureStats,
    emitted: Vec<u32>,
}

type ChainBase<'ctx, 'closure> =
    dyn FnMut(&mut Ctx<'ctx>, &mut Vec<Frame>) -> Result<Vec<Stmt>, StructureError> + 'closure;

fn succs(t: &Term) -> Vec<usize> {
    match t {
        Term::Goto(a) => vec![*a],
        Term::Branch {
            then_bb, else_bb, ..
        } => vec![*then_bb, *else_bb],
        Term::Return(_) => vec![],
    }
}

/// Structure `cfg` into statements. New flag locals are appended to `locals`.
pub fn structure(
    name: &str,
    cfg: &Cfg,
    locals: &mut Vec<LocalDecl>,
) -> Result<(Vec<Stmt>, StructureStats), StructureError> {
    let n = cfg.blocks.len();
    let err = |m: &str| StructureError::Internal {
        function: name.to_string(),
        message: m.to_string(),
    };
    if cfg.entry >= n {
        return Err(err("entry block out of range"));
    }
    for b in &cfg.blocks {
        for s in succs(&b.term) {
            if s >= n {
                return Err(err("branch target out of range"));
            }
        }
    }

    // Reverse postorder by iterative depth-first search.
    let mut visited = vec![false; n];
    let mut post = Vec::new();
    let mut stack: Vec<(usize, usize)> = vec![(cfg.entry, 0)];
    visited[cfg.entry] = true;
    while let Some(&mut (b, ref mut i)) = stack.last_mut() {
        let ss = succs(&cfg.blocks[b].term);
        if *i < ss.len() {
            let s = ss[*i];
            *i += 1;
            if !visited[s] {
                visited[s] = true;
                stack.push((s, 0));
            }
        } else {
            post.push(b);
            stack.pop();
        }
    }
    let rpo_list: Vec<usize> = post.iter().rev().copied().collect();
    let mut rpo = vec![usize::MAX; n];
    for (i, &b) in rpo_list.iter().enumerate() {
        rpo[b] = i;
    }
    let reachable = visited;

    // Predecessors among reachable blocks.
    let mut preds: Vec<Vec<usize>> = vec![vec![]; n];
    for &b in &rpo_list {
        for s in succs(&cfg.blocks[b].term) {
            preds[s].push(b);
        }
    }

    // Dominators (Cooper, Harvey, Kennedy).
    let mut idom = vec![usize::MAX; n];
    idom[cfg.entry] = cfg.entry;
    let mut changed = true;
    while changed {
        changed = false;
        for &b in rpo_list.iter().skip(1) {
            let mut new = usize::MAX;
            for &p in &preds[b] {
                if idom[p] == usize::MAX {
                    continue;
                }
                new = if new == usize::MAX {
                    p
                } else {
                    let (mut a, mut c) = (p, new);
                    while a != c {
                        while rpo[a] > rpo[c] {
                            a = idom[a];
                        }
                        while rpo[c] > rpo[a] {
                            c = idom[c];
                        }
                    }
                    a
                };
            }
            if idom[b] != new {
                idom[b] = new;
                changed = true;
            }
        }
    }
    let dominates = |a: usize, mut b: usize| -> bool {
        loop {
            if a == b {
                return true;
            }
            if b == cfg.entry {
                return false;
            }
            b = idom[b];
        }
    };

    // Back edges, forward in-edge counts, loop headers.
    let mut is_header = vec![false; n];
    let mut fwd_in = vec![0usize; n];
    let mut back_sources: HashMap<usize, Vec<usize>> = HashMap::new();
    for &u in &rpo_list {
        for v in succs(&cfg.blocks[u].term) {
            if rpo[v] <= rpo[u] {
                if !dominates(v, u) {
                    return Err(StructureError::Irreducible {
                        function: name.to_string(),
                    });
                }
                is_header[v] = true;
                back_sources.entry(v).or_default().push(u);
            } else {
                fwd_in[v] += 1;
            }
        }
    }
    let merge: Vec<bool> = (0..n).map(|b| fwd_in[b] >= 2).collect();

    // Natural loops.
    let mut loop_set: HashMap<usize, Vec<bool>> = HashMap::new();
    for (&h, sources) in &back_sources {
        let mut set = vec![false; n];
        set[h] = true;
        let mut work = Vec::new();
        for &u in sources {
            if !set[u] {
                set[u] = true;
                work.push(u);
            }
        }
        while let Some(x) = work.pop() {
            for &p in &preds[x] {
                if !set[p] {
                    set[p] = true;
                    work.push(p);
                }
            }
        }
        loop_set.insert(h, set);
    }

    // Dominator tree children, ordered by reverse postorder.
    let mut children: Vec<Vec<usize>> = vec![vec![]; n];
    for &b in rpo_list.iter().skip(1) {
        children[idom[b]].push(b);
    }
    for c in children.iter_mut() {
        c.sort_by_key(|&b| rpo[b]);
    }

    // The block each loop exits to, and which loop places that block's code.
    // A loop with a single exit target uses it. Otherwise the loop uses the
    // first block (in reverse postorder) that the header dominates outside the
    // loop. A block whose forward predecessors all lie inside the loop is
    // placed directly after it. When loops nest and share such a block, the
    // outermost loop places it.
    let mut cand: HashMap<usize, Option<usize>> = HashMap::new();
    let mut owner: Vec<Option<usize>> = vec![None; n];
    let mut headers: Vec<usize> = loop_set.keys().copied().collect();
    headers.sort_by_key(|&h| rpo[h]);
    for &h in &headers {
        let set = &loop_set[&h];
        let mut targets: Vec<usize> = Vec::new();
        for &u in &rpo_list {
            if !set[u] {
                continue;
            }
            for v in succs(&cfg.blocks[u].term) {
                if !set[v] && rpo[v] > rpo[u] && !targets.contains(&v) {
                    targets.push(v);
                }
            }
        }
        let first_child = children[h].iter().copied().find(|&c| !set[c]);
        let t = if targets.len() == 1 {
            Some(targets[0])
        } else {
            first_child
        };
        cand.insert(h, t);
        if let Some(t) = t {
            let all_inside = preds[t]
                .iter()
                .filter(|&&p| rpo[p] < rpo[t])
                .all(|&p| set[p]);
            if all_inside && owner[t].is_none() {
                owner[t] = Some(h);
            }
        }
    }
    let mut ctx = Ctx {
        name,
        cfg,
        rpo,
        reachable,
        idom,
        children,
        is_header,
        loop_set,
        merge,
        cand,
        owner,
        locals,
        flags: HashMap::new(),
        next_frame: 0,
        stats: StructureStats::default(),
        emitted: vec![0; n],
    };
    let mut frames: Vec<Frame> = Vec::new();
    let body = ctx.do_tree(cfg.entry, &mut frames)?;
    let _ = &ctx.idom;
    for b in 0..n {
        if ctx.reachable[b] {
            if ctx.emitted[b] != 1 {
                return Err(err(&format!(
                    "block {b} was emitted {} times",
                    ctx.emitted[b]
                )));
            }
            ctx.stats.emitted_blocks += 1;
        } else {
            ctx.stats.unreachable_blocks += 1;
        }
    }
    Ok((body, ctx.stats))
}

impl<'a> Ctx<'a> {
    fn internal(&self, m: String) -> StructureError {
        StructureError::Internal {
            function: self.name.to_string(),
            message: m,
        }
    }

    fn in_loop(&self, header: usize, b: usize) -> bool {
        self.loop_set[&header][b]
    }

    fn new_frame(&mut self, kind: FrameKind) -> Frame {
        self.next_frame += 1;
        Frame {
            id: self.next_frame,
            kind,
        }
    }

    fn do_tree(&mut self, x: usize, frames: &mut Vec<Frame>) -> Result<Vec<Stmt>, StructureError> {
        if self.is_header[x] {
            let kids = self.children[x].clone();
            let inner: Vec<usize> = kids
                .iter()
                .copied()
                .filter(|&c| self.in_loop(x, c) && self.merge[c] && self.owner[c].is_none())
                .collect();
            // Merge blocks outside the loop that no loop places get blocks that wrap it.
            let outer: Vec<usize> = kids
                .iter()
                .rev()
                .copied()
                .filter(|&c| !self.in_loop(x, c) && self.merge[c] && self.owner[c].is_none())
                .collect();
            self.chain(
                &outer,
                frames,
                &mut |this: &mut Self, frames: &mut Vec<Frame>| this.emit_loop(x, &inner, frames),
            )
        } else {
            let ys: Vec<usize> = self.children[x]
                .iter()
                .copied()
                .filter(|&c| self.merge[c] && self.owner[c].is_none())
                .rev()
                .collect();
            self.chain(
                &ys,
                frames,
                &mut |this: &mut Self, frames: &mut Vec<Frame>| this.code_for_node(x, frames),
            )
        }
    }

    /// `ys` is in descending reverse-postorder: the first becomes the outermost block.
    fn chain(
        &mut self,
        ys: &[usize],
        frames: &mut Vec<Frame>,
        base: &mut ChainBase<'a, '_>,
    ) -> Result<Vec<Stmt>, StructureError> {
        let Some((&y, rest)) = ys.split_first() else {
            return base(self, frames);
        };
        let frame = self.new_frame(FrameKind::Block { target: y });
        frames.push(frame);
        let inner = self.chain(rest, frames, base)?;
        frames.pop();
        self.stats.breakable_blocks += 1;
        let mut out = vec![Stmt::Block { body: inner }];
        out.extend(self.do_tree(y, frames)?);
        Ok(out)
    }

    fn emit_loop(
        &mut self,
        h: usize,
        inner: &[usize],
        frames: &mut Vec<Frame>,
    ) -> Result<Vec<Stmt>, StructureError> {
        let exit = self.cand[&h];
        let frame = self.new_frame(FrameKind::Loop {
            header: h,
            exit,
            pending: Vec::new(),
        });
        let loop_id = frame.id;
        frames.push(frame);
        self.stats.loops += 1;
        let ys: Vec<usize> = inner.iter().rev().copied().collect();
        let body = self.chain(
            &ys,
            frames,
            &mut |this: &mut Self, frames: &mut Vec<Frame>| this.code_for_node(h, frames),
        )?;
        let popped = frames.pop().expect("loop frame");
        assert_eq!(popped.id, loop_id);
        let mut out = vec![Stmt::Loop { body }];
        let FrameKind::Loop { pending, .. } = popped.kind else {
            unreachable!()
        };
        for p in pending {
            let mut then = vec![Stmt::Assign {
                place: Place::local(p.flag),
                value: Expr::ConstBool(false),
            }];
            let target_idx = frames
                .iter()
                .position(|f| f.id == p.target)
                .ok_or_else(|| self.internal("pending exit target vanished".into()))?;
            then.extend(self.transfer(frames, target_idx, p.kind)?);
            out.push(Stmt::If {
                cond: Expr::Read(Place::local(p.flag)),
                then,
                els: vec![],
            });
        }
        if let Some(t) = exit {
            if self.owner[t] == Some(h) {
                out.extend(self.do_tree(t, frames)?);
            } else {
                out.extend(self.do_branch(h, t, frames)?);
            }
        }
        Ok(out)
    }

    fn code_for_node(
        &mut self,
        x: usize,
        frames: &mut Vec<Frame>,
    ) -> Result<Vec<Stmt>, StructureError> {
        self.emitted[x] += 1;
        let blk = &self.cfg.blocks[x];
        let mut out = blk.stmts.clone();
        match &blk.term {
            Term::Goto(t) => {
                let t = *t;
                out.extend(self.do_branch(x, t, frames)?);
            }
            Term::Branch {
                cond,
                then_bb,
                else_bb,
            } => {
                let (cond, a, b) = (cond.clone(), *then_bb, *else_bb);
                let then = self.do_branch(x, a, frames)?;
                let els = self.do_branch(x, b, frames)?;
                out.push(Stmt::If { cond, then, els });
            }
            Term::Return(e) => out.push(Stmt::Return(e.clone())),
        }
        Ok(out)
    }

    fn do_branch(
        &mut self,
        src: usize,
        tgt: usize,
        frames: &mut Vec<Frame>,
    ) -> Result<Vec<Stmt>, StructureError> {
        if self.rpo[tgt] <= self.rpo[src] {
            let idx = frames
                .iter()
                .rposition(|f| matches!(f.kind, FrameKind::Loop { header, .. } if header == tgt))
                .ok_or_else(|| self.internal(format!("no loop frame for back edge to {tgt}")))?;
            return self.transfer(frames, idx, Kind::Continue);
        }
        for idx in (0..frames.len()).rev() {
            match &frames[idx].kind {
                FrameKind::Loop { exit: Some(e), .. } if *e == tgt => {
                    return self.transfer(frames, idx, Kind::Break);
                }
                FrameKind::Block { target } if *target == tgt => {
                    return self.transfer(frames, idx, Kind::Leave);
                }
                _ => {}
            }
        }
        if self.merge[tgt] || self.owner[tgt].is_some() {
            return Err(self.internal(format!("no frame for block {tgt}")));
        }
        self.do_tree(tgt, frames)
    }

    /// Statements that transfer control from the current position to the frame at `target_idx`.
    fn transfer(
        &mut self,
        frames: &mut [Frame],
        target_idx: usize,
        kind: Kind,
    ) -> Result<Vec<Stmt>, StructureError> {
        let between = &frames[target_idx + 1..];
        let crossed: Vec<usize> = between
            .iter()
            .enumerate()
            .filter(|(_, f)| matches!(f.kind, FrameKind::Loop { .. }))
            .map(|(i, _)| target_idx + 1 + i)
            .collect();
        if crossed.is_empty() {
            return Ok(vec![match kind {
                Kind::Leave => {
                    let depth = between
                        .iter()
                        .filter(|f| matches!(f.kind, FrameKind::Block { .. }))
                        .count();
                    Stmt::Leave(depth as u32)
                }
                Kind::Break => Stmt::Break,
                Kind::Continue => Stmt::Continue,
            }]);
        }
        let innermost = *crossed.last().unwrap();
        let target_id = frames[target_idx].id;
        let key = (target_id, kind as u8);
        let flag = match self.flags.get(&key) {
            Some(&f) => f,
            None => {
                self.locals.push(LocalDecl {
                    name: format!("exit{}", self.flags.len()),
                    ty: Ty::Bool,
                });
                let f = self.locals.len() - 1;
                self.flags.insert(key, f);
                f
            }
        };
        self.stats.flag_exits += 1;
        if let FrameKind::Loop { pending, .. } = &mut frames[innermost].kind
            && !pending
                .iter()
                .any(|p| p.flag == flag && p.target == target_id && p.kind == kind)
        {
            pending.push(Pending {
                flag,
                target: target_id,
                kind,
            });
        }
        Ok(vec![
            Stmt::Assign {
                place: Place::local(flag),
                value: Expr::ConstBool(true),
            },
            Stmt::Break,
        ])
    }
}
