//! Identifier-read tracking. Each identifier column in a request's views is wrapped in a `Tracked`
//! marker. `Untrack` runs after the optimizer has pruned unused columns: every marker still in the
//! plan is a column the query evaluates, so it is flagged and replaced by its plain column.
//! Because the marker is gone before execution, filters on identifiers reach the scan (a volatile
//! UDF here would keep them above the masking projection, so Parquet could not skip row groups).

use std::{
    hash::{Hash, Hasher},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use datafusion::{
    arrow::datatypes::{DataType, FieldRef},
    common::{
        Result,
        tree_node::{Transformed, TreeNode},
    },
    logical_expr::{
        ColumnarValue, Expr, LogicalPlan, ReturnFieldArgs, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature, Volatility,
        expr::ScalarFunction, expr_rewriter::NamePreserver,
    },
    optimizer::{ApplyOrder, OptimizerConfig, OptimizerRule},
};

#[derive(Debug)]
struct Tracked {
    name: String,
    signature: Signature,
    used: Arc<AtomicBool>,
}

impl PartialEq for Tracked {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && Arc::ptr_eq(&self.used, &other.used)
    }
}
impl Eq for Tracked {}
impl Hash for Tracked {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.name.hash(state);
    }
}

impl ScalarUDFImpl for Tracked {
    fn name(&self) -> &str {
        &self.name
    }
    fn signature(&self) -> &Signature {
        &self.signature
    }
    fn return_type(&self, arg_types: &[DataType]) -> Result<DataType> {
        Ok(arg_types[0].clone())
    }
    // Same nullability as the column, so removing the marker leaves the plan's schema unchanged.
    fn return_field_from_args(&self, args: ReturnFieldArgs) -> Result<FieldRef> {
        Ok(Arc::new(args.arg_fields[0].as_ref().clone().with_name(&self.name)))
    }
    // Only reached if a plan skipped `Untrack` (e.g. a view read through another session).
    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        self.used.store(true, Ordering::Relaxed);
        Ok(args.args[0].clone())
    }
}

/// `column` wrapped in a marker for `field` (`Object.property`), and the flag set when a query evaluates it.
pub fn track(field: &str, column: Expr) -> (Expr, Arc<AtomicBool>) {
    let used = Arc::new(AtomicBool::new(false));
    let udf = Tracked { name: field.to_string(), signature: Signature::any(1, Volatility::Immutable), used: used.clone() };
    (ScalarUDF::new_from_impl(udf).call(vec![column]), used)
}

#[derive(Debug)]
pub struct Untrack;

impl OptimizerRule for Untrack {
    fn name(&self) -> &str {
        "onto_untrack_identifiers"
    }

    fn apply_order(&self) -> Option<ApplyOrder> {
        Some(ApplyOrder::BottomUp)
    }

    fn rewrite(&self, plan: LogicalPlan, _: &dyn OptimizerConfig) -> Result<Transformed<LogicalPlan>> {
        let names = NamePreserver::new(&plan);
        let out = plan.map_expressions(|e| {
            let saved = names.save(&e);
            let stripped = e.transform_up(|mut e| match e {
                Expr::ScalarFunction(ScalarFunction { ref func, ref mut args }) if let Some(t) = func.inner().downcast_ref::<Tracked>() => {
                    t.used.store(true, Ordering::Relaxed);
                    Ok(Transformed::yes(args.remove(0)))
                }
                e => Ok(Transformed::no(e)),
            })?;
            Ok(stripped.update_data(|e| saved.restore(e)))
        })?;
        if out.transformed { out.map_data(|p| p.recompute_schema()) } else { Ok(out) }
    }
}
