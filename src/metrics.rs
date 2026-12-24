//! Trusted local tests over the same governed views as an interactive query.
use super::*;

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Check {
    Assert { purpose: String, assert: String },
    Reconcile { purpose: String, reconcile: String },
}

impl Check {
    async fn passes(&self, o: &Ontology, db: &Store, user: &str) -> Result<bool> {
        let (purpose, sql) = match self {
            Self::Assert { purpose, assert } => (purpose, assert),
            Self::Reconcile { purpose, reconcile } => (purpose, reconcile),
        };
        if !o.purposes.contains_key(purpose) {
            return Err("unknown metric purpose".into());
        }
        let (session, df, inputs) = plan_query(o, db, user, purpose, "", sql, None).await?;
        let batches = df.limit(0, Some(2))?.collect().await?;
        report_reads(db, &session, user, purpose, "", "query", &inputs).await?;
        let mut rows = batches.iter().filter(|b| b.num_rows() > 0);
        let row = rows
            .next()
            .filter(|b| b.num_rows() == 1 && rows.next().is_none())
            .ok_or("expected a single metric row")?;
        match (self, row.columns()) {
            (Self::Assert { .. }, [ok]) => Ok(ok
                .as_boolean_opt()
                .is_some_and(|v| v.is_valid(0) && v.value(0))),
            (Self::Reconcile { .. }, [actual, reference]) => {
                // Never round monetary totals through floating point or JSON.
                let ty = actual.data_type();
                Ok((ty.is_integer()
                    || matches!(ty, DataType::Decimal128(..) | DataType::Decimal256(..)))
                    && ty == reference.data_type()
                    && actual.is_valid(0)
                    && reference.is_valid(0)
                    && actual == reference)
            }
            _ => Ok(false),
        }
    }
}

pub async fn run(o: &Ontology, user: &str) -> Result<()> {
    let yaml = std::fs::read_to_string("onto.metrics.yaml")?;
    let serve::Unique(value) = serde_norway::from_str(&yaml).map_err(|_| "invalid metric suite")?;
    let suite: BTreeMap<String, Check> =
        serde_json::from_value(value).map_err(|_| "invalid metric suite")?;
    if suite.is_empty() || suite.keys().any(|k| !plain(k)) {
        return Err("expected named metric checks".into());
    }
    let db = storage::open().await?;
    let mut failed = false;
    for (name, check) in suite {
        let outcome = match check.passes(o, &db, user).await {
            Ok(true) => "pass",
            Ok(false) => "fail",
            Err(_) => "error",
        };
        println!("{name} {outcome}");
        failed |= outcome != "pass";
    }
    if failed {
        return Err("metric checks failed".into());
    }
    Ok(())
}
