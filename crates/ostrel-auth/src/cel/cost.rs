use cel::IdedExpr;
use cel::common::ast::{EntryExpr, Expr};

/// An upper bound on an evaluation's cost, one unit per expression node evaluated.
///
/// Outside comprehension loops every node is evaluated at most once, so one pass costs `single_pass`. Each
/// comprehension iteration evaluates one loop condition and one loop step, which costs at most `per_iteration`, so an
/// evaluation of `n` iterations costs at most `single_pass + n * per_iteration`. Function calls cost one unit
/// whatever their arguments' sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CostEstimate {
    pub(crate) single_pass: u64,
    pub(crate) per_iteration: u64,
}

impl CostEstimate {
    pub(crate) fn of(expression: &IdedExpr) -> Self {
        Self {
            single_pass: node_count(expression),
            per_iteration: max_iteration_cost(expression),
        }
    }

    /// How many comprehension iterations fit into `max_cost` after one pass; `None` when even one pass does not.
    pub(crate) fn iteration_allowance(&self, max_cost: u64) -> Option<u64> {
        let remaining = max_cost.checked_sub(self.single_pass)?;
        Some(
            remaining
                .checked_div(self.per_iteration)
                .unwrap_or(u64::MAX),
        )
    }
}

fn node_count(expression: &IdedExpr) -> u64 {
    children(expression)
        .iter()
        .fold(1, |count, child| count.saturating_add(node_count(child)))
}

fn max_iteration_cost(expression: &IdedExpr) -> u64 {
    let own = match &expression.expr {
        Expr::Comprehension(comprehension) => node_count(&comprehension.loop_cond)
            .saturating_add(node_count(&comprehension.loop_step)),
        Expr::Unspecified
        | Expr::Call(_)
        | Expr::Ident(_)
        | Expr::List(_)
        | Expr::Literal(_)
        | Expr::Map(_)
        | Expr::Select(_)
        | Expr::Struct(_) => 0,
    };
    children(expression)
        .iter()
        .map(|child| max_iteration_cost(child))
        .fold(own, u64::max)
}

fn children(expression: &IdedExpr) -> Vec<&IdedExpr> {
    match &expression.expr {
        Expr::Unspecified | Expr::Ident(_) | Expr::Literal(_) => Vec::new(),
        Expr::Call(call) => call
            .target
            .as_deref()
            .into_iter()
            .chain(&call.args)
            .collect(),
        Expr::Comprehension(comprehension) => vec![
            &comprehension.iter_range,
            &comprehension.accu_init,
            &comprehension.loop_cond,
            &comprehension.loop_step,
            &comprehension.result,
        ],
        Expr::List(list) => list.elements.iter().collect(),
        Expr::Map(map) => map
            .entries
            .iter()
            .flat_map(|entry| entry_children(&entry.expr))
            .collect(),
        Expr::Select(select) => vec![&select.operand],
        Expr::Struct(construction) => construction
            .entries
            .iter()
            .flat_map(|entry| entry_children(&entry.expr))
            .collect(),
    }
}

fn entry_children(entry: &EntryExpr) -> Vec<&IdedExpr> {
    match entry {
        EntryExpr::MapEntry(entry) => vec![&entry.key, &entry.value],
        EntryExpr::StructField(field) => vec![&field.value],
    }
}

#[cfg(test)]
#[path = "cost_test.rs"]
mod cost_test;
