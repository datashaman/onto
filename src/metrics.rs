//! Metric definitions describe existing governed fields. Queries still own the calculation.
use super::*;
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    owner: String,
    unit: String,
    inclusion: String,
    rollup: Rollup,
    pub grain: Vec<String>,
    time: Time,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Rollup {
    Sum,
    Min,
    Max,
    None,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Time {
    AllTime {},
    Window {
        field: String,
        period: String,
        timezone: String,
    },
}

pub fn definitions<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, Definition>, D::Error> {
    let serve::Unique(value) = serve::Unique::deserialize(d)?;
    serde_json::from_value(value).map_err(serde::de::Error::custom)
}

pub fn validate(o: &Ontology) -> Result<()> {
    for (name, ob) in &o.objects {
        for (field, m) in &ob.metrics {
            let grain: BTreeSet<_> = m.grain.iter().collect();
            let date = match &m.time {
                Time::AllTime {} => None,
                Time::Window {
                    field,
                    period,
                    timezone,
                } => {
                    if !grain.contains(field)
                        || period.trim().is_empty()
                        || timezone.trim().is_empty()
                    {
                        return Err(format!(
                            "{name}: metric time needs a grain field, period and timezone"
                        )
                        .into());
                    }
                    Some(field)
                }
            };
            if [&m.owner, &m.unit, &m.inclusion]
                .iter()
                .any(|s| s.trim().is_empty())
                || !ob.properties.contains_key(field)
                || grain.contains(field)
                || grain.len() != m.grain.len()
                || grain.iter().any(|f| !ob.properties.contains_key(*f))
                || ob.materialize.as_ref().is_some_and(|r| {
                    date != Some(&r.date)
                        || grain.len() != r.dimensions.len() + 1
                        || !r.dimensions.iter().all(|f| grain.contains(f))
                })
            {
                return Err(
                    format!("invalid metric definition or grain for {name}.{field}").into(),
                );
            }
        }
    }
    Ok(())
}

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
