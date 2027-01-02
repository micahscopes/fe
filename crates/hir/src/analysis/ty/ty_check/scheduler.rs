use std::collections::VecDeque;

use rustc_hash::FxHashMap;
use smallvec1::SmallVec;

use super::env::{
    PendingBinary, PendingCast, PendingEffects, PendingField, PendingIndex, PendingLateMethod,
    PendingMethod, PendingMutDemand, PendingNegation, PendingTry, PendingUnary, PendingValueCall,
    SiteId, TraitObligation, TypeEquality,
};
use crate::analysis::ty::{trait_def::TraitInstId, ty_def::ClosureDef, unify::InferenceKey};
use crate::hir_def::ExprId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct TaskId(pub(super) u32);

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ScheduleOrder {
    #[default]
    Fifo,
    Lifo,
    Reverse,
    Shuffle(u64),
}

#[cfg(test)]
std::thread_local! {
    static CURRENT_SCHEDULE_ORDER: std::cell::Cell<ScheduleOrder> =
        const { std::cell::Cell::new(ScheduleOrder::Fifo) };
}

#[cfg(test)]
pub(super) fn current_schedule_order() -> ScheduleOrder {
    CURRENT_SCHEDULE_ORDER.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(super) fn with_schedule_order<R>(order: ScheduleOrder, f: impl FnOnce() -> R) -> R {
    struct ResetGuard(ScheduleOrder);
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            CURRENT_SCHEDULE_ORDER.with(|cell| cell.set(self.0));
        }
    }
    let prev = CURRENT_SCHEDULE_ORDER.with(|cell| cell.replace(order));
    let _guard = ResetGuard(prev);
    f()
}

/// Deferred work item stored inside [`WorklistScheduler`].
#[derive(Debug, Clone)]
pub(super) enum ScheduledTask<'db> {
    Obligation(TraitObligation<'db>),
    Method(PendingMethod<'db>),
    Effects(PendingEffects),
    Negation(PendingNegation),
    TypeEquality(TypeEquality<'db>),
    Index(PendingIndex<'db>),
    Field(PendingField<'db>),
    LateMethod(PendingLateMethod<'db>),
    ValueCall(PendingValueCall<'db>),
    Try(PendingTry<'db>),
    Binary(PendingBinary<'db>),
    Unary(PendingUnary<'db>),
    Cast(PendingCast<'db>),
    MutDemand(PendingMutDemand<'db>),
}

impl<'db> ScheduledTask<'db> {
    pub(super) fn expr_id(&self) -> Option<ExprId> {
        match self {
            Self::Method(p) => Some(p.expr),
            Self::Index(p) => Some(p.expr),
            Self::Field(p) => Some(p.expr),
            Self::LateMethod(p) => Some(p.expr),
            Self::ValueCall(p) => Some(p.expr),
            Self::Try(p) => Some(p.expr),
            Self::Binary(p) => Some(p.expr),
            Self::Unary(p) => Some(p.expr),
            Self::Cast(p) => Some(p.expr),
            Self::MutDemand(p) => Some(p.expr),
            Self::Obligation(_) | Self::Effects(_) | Self::Negation(_) | Self::TypeEquality(_) => {
                None
            }
        }
    }

    pub(super) fn site(&self) -> Option<SiteId> {
        match self {
            Self::Method(p) => Some(p.site),
            Self::Effects(p) => Some(p.site),
            Self::Index(p) => Some(p.site),
            Self::Field(p) => Some(p.site),
            Self::LateMethod(p) => Some(p.site),
            Self::ValueCall(p) => Some(p.site),
            Self::Try(p) => Some(p.site),
            Self::Binary(p) => Some(p.site),
            Self::Unary(p) => Some(p.site),
            Self::Cast(p) => Some(p.site),
            Self::MutDemand(p) => Some(p.site),
            Self::Obligation(_) | Self::Negation(_) | Self::TypeEquality(_) => None,
        }
    }
}

struct TaskSlot<'db> {
    task: Option<ScheduledTask<'db>>,
    watched_vars: SmallVec<[InferenceKey<'db>; 4]>,
    watched_exprs: SmallVec<[ExprId; 2]>,
    watched_closure: Option<ExprId>,
    in_queue: bool,
}

/// Dense, watch-indexed worklist scheduler for deferred type-checking tasks.
///
/// Tasks are keyed by dense [`TaskId`]s, deduplicated in `ready_queue` via
/// per-slot `in_queue`, and woken selectively by unifier events (`Bound` and
/// `Merged` with watcher-list splicing), expression completion (`ArgSlot`
/// commit or deferred call resolution), and closure-row sealing.
pub(super) struct WorklistScheduler<'db> {
    tasks: Vec<TaskSlot<'db>>,
    var_watchers: FxHashMap<InferenceKey<'db>, SmallVec<[TaskId; 4]>>,
    expr_watchers: FxHashMap<ExprId, SmallVec<[TaskId; 2]>>,
    closure_watchers: FxHashMap<ExprId, SmallVec<[TaskId; 2]>>,
    expr_producers: FxHashMap<ExprId, TaskId>,
    ready_queue: VecDeque<TaskId>,
    #[cfg(test)]
    schedule_order: ScheduleOrder,
    #[cfg(test)]
    shuffle_state: u64,
}

impl<'db> Default for WorklistScheduler<'db> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'db> WorklistScheduler<'db> {
    pub(super) fn new() -> Self {
        #[cfg(test)]
        let schedule_order = current_schedule_order();
        #[cfg(test)]
        let shuffle_state = match schedule_order {
            ScheduleOrder::Shuffle(seed) => seed.wrapping_add(0x9e37_79b9_7f4a_7c15),
            _ => 0,
        };
        Self {
            tasks: Vec::new(),
            var_watchers: FxHashMap::default(),
            expr_watchers: FxHashMap::default(),
            closure_watchers: FxHashMap::default(),
            expr_producers: FxHashMap::default(),
            ready_queue: VecDeque::new(),
            #[cfg(test)]
            schedule_order,
            #[cfg(test)]
            shuffle_state,
        }
    }

    #[cfg(test)]
    fn next_shuffle(&mut self) -> u64 {
        let mut z = self.shuffle_state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        self.shuffle_state = z;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub(super) fn push(&mut self, task: ScheduledTask<'db>) -> TaskId {
        let id = TaskId(u32::try_from(self.tasks.len()).expect("scheduler task arena overflow"));
        if let Some(expr) = task.expr_id() {
            self.expr_producers.insert(expr, id);
        }
        self.tasks.push(TaskSlot {
            task: Some(task),
            watched_vars: SmallVec::new(),
            watched_exprs: SmallVec::new(),
            watched_closure: None,
            in_queue: true,
        });
        self.ready_queue.push_back(id);
        id
    }

    pub(super) fn has_pending_expr(&self, expr: ExprId) -> bool {
        self.expr_producers.contains_key(&expr)
    }

    pub(super) fn expr_producer(&self, expr: ExprId) -> Option<TaskId> {
        self.expr_producers.get(&expr).copied()
    }

    pub(super) fn clear_producer_if_eq(&mut self, expr: ExprId, id: TaskId) {
        if self.expr_producers.get(&expr) == Some(&id) {
            self.expr_producers.remove(&expr);
        }
    }

    pub(super) fn remove_ids(&mut self, ids: &[TaskId]) {
        for &id in ids {
            let Some(slot) = self.tasks.get_mut(id.0 as usize) else {
                continue;
            };
            slot.in_queue = false;
            if let Some(task) = slot.task.take() {
                if let Some(expr) = task.expr_id() {
                    self.clear_producer_if_eq(expr, id);
                }
                self.unsubscribe(id);
            }
        }
    }

    pub(super) fn iter_tasks_with_ids(
        &self,
    ) -> impl Iterator<Item = (TaskId, &ScheduledTask<'db>)> {
        self.tasks
            .iter()
            .enumerate()
            .filter_map(|(idx, slot)| slot.task.as_ref().map(|task| (TaskId(idx as u32), task)))
    }

    pub(super) fn checkpoint_len(&self) -> usize {
        self.tasks.len()
    }

    pub(super) fn rollback_to_len(&mut self, len: usize) {
        if len >= self.tasks.len() {
            return;
        }
        for idx in len..self.tasks.len() {
            let id = TaskId(idx as u32);
            if let Some(expr) = self.tasks[idx]
                .task
                .as_ref()
                .and_then(ScheduledTask::expr_id)
            {
                self.clear_producer_if_eq(expr, id);
            }
            self.unsubscribe(id);
        }
        self.tasks.truncate(len);
        self.ready_queue.retain(|id| (id.0 as usize) < len);
    }

    pub(super) fn enqueue_existing(&mut self, id: TaskId) {
        let Some(slot) = self.tasks.get_mut(id.0 as usize) else {
            return;
        };
        if slot.task.is_some() && !slot.in_queue {
            slot.in_queue = true;
            self.ready_queue.push_back(id);
        }
    }

    /// Pops the next ready task matching `filter`, unsubscribes its stale
    /// watch edges, and leaves its slot temporarily empty until the caller
    /// either completes it or calls [`Self::park`].
    pub(super) fn pop_ready(
        &mut self,
        filter: impl Fn(&ScheduledTask<'db>) -> bool,
    ) -> Option<(TaskId, ScheduledTask<'db>)> {
        loop {
            let chosen_pos = self.pick_ready_pos(&filter)?;
            let id = self
                .ready_queue
                .remove(chosen_pos)
                .expect("chosen_pos in bounds");
            let Some(slot) = self.tasks.get_mut(id.0 as usize) else {
                continue;
            };
            slot.in_queue = false;
            if let Some(task) = slot.task.take() {
                self.unsubscribe(id);
                return Some((id, task));
            }
        }
    }

    fn pick_ready_pos(&mut self, filter: &impl Fn(&ScheduledTask<'db>) -> bool) -> Option<usize> {
        #[cfg(test)]
        match self.schedule_order {
            ScheduleOrder::Fifo => (0..self.ready_queue.len()).find(|&pos| {
                let id = self.ready_queue[pos];
                self.tasks
                    .get(id.0 as usize)
                    .is_none_or(|slot| slot.task.as_ref().is_none_or(filter))
            }),
            ScheduleOrder::Lifo => (0..self.ready_queue.len()).rev().find(|&pos| {
                let id = self.ready_queue[pos];
                self.tasks
                    .get(id.0 as usize)
                    .is_none_or(|slot| slot.task.as_ref().is_none_or(filter))
            }),
            ScheduleOrder::Reverse => (0..self.ready_queue.len())
                .filter(|&pos| {
                    let id = self.ready_queue[pos];
                    self.tasks
                        .get(id.0 as usize)
                        .is_none_or(|slot| slot.task.as_ref().is_none_or(filter))
                })
                .max_by_key(|&pos| self.ready_queue[pos].0),
            ScheduleOrder::Shuffle(_) => {
                let eligible: SmallVec<[usize; 8]> = (0..self.ready_queue.len())
                    .filter(|&pos| {
                        let id = self.ready_queue[pos];
                        self.tasks
                            .get(id.0 as usize)
                            .is_none_or(|slot| slot.task.as_ref().is_none_or(filter))
                    })
                    .collect();
                if eligible.is_empty() {
                    None
                } else {
                    let idx = (self.next_shuffle() as usize) % eligible.len();
                    Some(eligible[idx])
                }
            }
        }
        #[cfg(not(test))]
        {
            (0..self.ready_queue.len()).find(|&pos| {
                let id = self.ready_queue[pos];
                self.tasks
                    .get(id.0 as usize)
                    .is_none_or(|slot| slot.task.as_ref().is_none_or(filter))
            })
        }
    }

    /// Re-installs `task` at `id` with fresh deduplicated watch subscriptions.
    /// When `ready` is true, also places `id` back onto `ready_queue`.
    pub(super) fn park(
        &mut self,
        id: TaskId,
        task: ScheduledTask<'db>,
        var_keys: SmallVec<[InferenceKey<'db>; 4]>,
        expr_keys: SmallVec<[ExprId; 2]>,
        closure_key: Option<ExprId>,
        ready: bool,
    ) {
        self.unsubscribe(id);
        let mut dedup_vars: SmallVec<[InferenceKey<'db>; 4]> = SmallVec::new();
        for key in var_keys {
            if !dedup_vars.contains(&key) {
                dedup_vars.push(key);
                let watchers = self.var_watchers.entry(key).or_default();
                if !watchers.contains(&id) {
                    watchers.push(id);
                }
            }
        }
        let mut dedup_exprs: SmallVec<[ExprId; 2]> = SmallVec::new();
        for expr in expr_keys {
            if !dedup_exprs.contains(&expr) {
                dedup_exprs.push(expr);
                let watchers = self.expr_watchers.entry(expr).or_default();
                if !watchers.contains(&id) {
                    watchers.push(id);
                }
            }
        }
        if let Some(closure_expr) = closure_key {
            let watchers = self.closure_watchers.entry(closure_expr).or_default();
            if !watchers.contains(&id) {
                watchers.push(id);
            }
        }
        if let Some(expr) = task.expr_id() {
            self.expr_producers.insert(expr, id);
        }
        let slot = &mut self.tasks[id.0 as usize];
        slot.task = Some(task);
        slot.watched_vars = dedup_vars;
        slot.watched_exprs = dedup_exprs;
        slot.watched_closure = closure_key;
        if ready && !slot.in_queue {
            slot.in_queue = true;
            self.ready_queue.push_back(id);
        }
    }

    fn unsubscribe(&mut self, id: TaskId) {
        let (vars, exprs, closure) = {
            let slot = &mut self.tasks[id.0 as usize];
            (
                std::mem::take(&mut slot.watched_vars),
                std::mem::take(&mut slot.watched_exprs),
                slot.watched_closure.take(),
            )
        };
        for key in vars {
            if let Some(list) = self.var_watchers.get_mut(&key) {
                list.retain(|w| *w != id);
                if list.is_empty() {
                    self.var_watchers.remove(&key);
                }
            }
        }
        for expr in exprs {
            if let Some(list) = self.expr_watchers.get_mut(&expr) {
                list.retain(|w| *w != id);
                if list.is_empty() {
                    self.expr_watchers.remove(&expr);
                }
            }
        }
        if let Some(closure_expr) = closure
            && let Some(list) = self.closure_watchers.get_mut(&closure_expr)
        {
            list.retain(|w| *w != id);
            if list.is_empty() {
                self.closure_watchers.remove(&closure_expr);
            }
        }
    }

    pub(super) fn wake_bound(&mut self, key: InferenceKey<'db>, rep: InferenceKey<'db>) {
        let mut to_wake: SmallVec<[TaskId; 4]> = SmallVec::new();
        if let Some(list) = self.var_watchers.get(&key) {
            to_wake.extend(list.iter().copied());
        }
        if rep != key
            && let Some(list) = self.var_watchers.get(&rep)
        {
            to_wake.extend(list.iter().copied());
        }
        for id in to_wake {
            self.enqueue_existing(id);
        }
    }

    pub(super) fn wake_merged(
        &mut self,
        lhs: InferenceKey<'db>,
        rhs: InferenceKey<'db>,
        new_root: InferenceKey<'db>,
    ) {
        let mut spliced: SmallVec<[TaskId; 4]> = SmallVec::new();
        let mut to_wake: SmallVec<[TaskId; 4]> = SmallVec::new();
        for old_key in [lhs, rhs] {
            if old_key != new_root
                && let Some(list) = self.var_watchers.remove(&old_key)
            {
                for id in list {
                    to_wake.push(id);
                    if !spliced.contains(&id) {
                        spliced.push(id);
                    }
                    if let Some(slot) = self.tasks.get_mut(id.0 as usize) {
                        slot.watched_vars.retain(|k| *k != old_key);
                        if !slot.watched_vars.contains(&new_root) {
                            slot.watched_vars.push(new_root);
                        }
                    }
                }
            }
        }
        if let Some(existing) = self.var_watchers.get(&new_root) {
            to_wake.extend(existing.iter().copied());
        }
        if !spliced.is_empty() {
            let dest = self.var_watchers.entry(new_root).or_default();
            for id in spliced {
                if !dest.contains(&id) {
                    dest.push(id);
                }
            }
        }
        for id in to_wake {
            self.enqueue_existing(id);
        }
    }

    pub(super) fn wake_expr(&mut self, expr: ExprId) {
        if let Some(list) = self.expr_watchers.get(&expr).cloned() {
            for id in list {
                self.enqueue_existing(id);
            }
        }
    }

    pub(super) fn wake_closure(&mut self, closure_expr: ExprId) {
        if let Some(list) = self.closure_watchers.get(&closure_expr).cloned() {
            for id in list {
                self.enqueue_existing(id);
            }
        }
    }

    /// Enqueues every remaining parked task in ascending `TaskId` (source)
    /// order for Stratum 4 deterministic fallback.
    pub(super) fn enqueue_all_parked(&mut self) {
        for idx in 0..self.tasks.len() {
            self.enqueue_existing(TaskId(idx as u32));
        }
    }

    /// Takes all remaining `PendingEffects` tasks in ascending `TaskId` order.
    pub(super) fn take_all_effects(&mut self) -> Vec<PendingEffects> {
        let mut effects = Vec::new();
        for idx in 0..self.tasks.len() {
            if matches!(self.tasks[idx].task, Some(ScheduledTask::Effects(_))) {
                let id = TaskId(idx as u32);
                self.tasks[idx].in_queue = false;
                if let Some(ScheduledTask::Effects(pending)) = self.tasks[idx].task.take() {
                    self.unsubscribe(id);
                    effects.push(pending);
                }
            }
        }
        effects
    }

    /// Takes every remaining task in ascending `TaskId` order for Stratum 5
    /// finalization and diagnostics.
    pub(super) fn take_all_remaining(&mut self) -> Vec<ScheduledTask<'db>> {
        let mut out = Vec::new();
        for idx in 0..self.tasks.len() {
            if self.tasks[idx].task.is_some() {
                let id = TaskId(idx as u32);
                self.tasks[idx].in_queue = false;
                if let Some(task) = self.tasks[idx].task.take() {
                    self.unsubscribe(id);
                    out.push(task);
                }
            }
        }
        self.ready_queue.clear();
        self.var_watchers.clear();
        self.expr_watchers.clear();
        self.closure_watchers.clear();
        self.expr_producers.clear();
        out
    }

    pub(super) fn take_negation(&mut self, expr: ExprId) {
        for idx in 0..self.tasks.len() {
            if matches!(
                self.tasks[idx].task,
                Some(ScheduledTask::Negation(pending)) if pending.expr == expr
            ) {
                let id = TaskId(idx as u32);
                self.tasks[idx].in_queue = false;
                self.tasks[idx].task = None;
                self.unsubscribe(id);
            }
        }
    }

    pub(super) fn pending_obligation_goals(&self) -> Vec<TraitInstId<'db>> {
        self.tasks
            .iter()
            .filter_map(|slot| match &slot.task {
                Some(ScheduledTask::Obligation(obligation)) => Some(obligation.goal),
                _ => None,
            })
            .collect()
    }

    pub(super) fn pending_type_equalities(&self) -> Vec<TypeEquality<'db>> {
        self.tasks
            .iter()
            .filter_map(|slot| match &slot.task {
                Some(ScheduledTask::TypeEquality(equality)) => Some(equality.clone()),
                _ => None,
            })
            .collect()
    }

    pub(super) fn has_pending_work_in(
        &self,
        closure: ClosureDef<'db>,
        site_closure: impl Fn(SiteId) -> Option<ClosureDef<'db>>,
    ) -> bool {
        self.tasks.iter().any(|slot| match &slot.task {
            Some(ScheduledTask::Effects(_)) | None => false,
            Some(task) => task
                .site()
                .is_some_and(|site| site_closure(site) == Some(closure)),
        })
    }

    pub(super) fn iter_tasks(&self) -> impl Iterator<Item = &ScheduledTask<'db>> {
        self.tasks.iter().filter_map(|slot| slot.task.as_ref())
    }

    #[cfg(test)]
    pub(super) fn watched_vars_contain(&self, key: InferenceKey<'db>, id: TaskId) -> bool {
        self.var_watchers
            .get(&key)
            .is_some_and(|list| list.contains(&id))
    }

    #[cfg(test)]
    pub(super) fn has_task(&self, id: TaskId) -> bool {
        self.tasks
            .get(id.0 as usize)
            .is_some_and(|slot| slot.task.is_some())
    }
}
