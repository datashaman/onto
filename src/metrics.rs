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
                    if timezone.parse::<chrono_tz::Tz>().is_err() {
                        return Err(format!("{name}: expected an IANA metric timezone").into());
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

fn readable(
    o: &Ontology,
    purpose: &str,
    name: &str,
    field: &str,
    metric: &Definition,
) -> Result<bool> {
    for f in std::iter::once(field).chain(metric.grain.iter().map(String::as_str)) {
        if operator::decision(o, purpose, &format!("{name}.{f}"))? != "allowed" {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn catalog(o: &Ontology, purpose: &str) -> Result<()> {
    if !o.purposes.contains_key(purpose) {
        return Err("unknown purpose".into());
    }
    let mut out = BTreeMap::new();
    for (name, ob) in &o.objects {
        for (field, m) in &ob.metrics {
            if readable(o, purpose, name, field, m)? {
                out.insert(format!("{name}.{field}"), m);
            }
        }
    }
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}

fn grain_sql(o: &Ontology, purpose: &str, target: &str) -> Result<String> {
    let (name, field) = target.split_once('.').ok_or("expected Object.measure")?;
    let metric = o
        .objects
        .get(name)
        .and_then(|ob| ob.metrics.get(field))
        .ok_or("unknown metric")?;
    if !readable(o, purpose, name, field, metric)? {
        return Err("metric unavailable".into());
    }
    // Only validated plain object and property names enter the query.
    let table = format!(r#""{}""#, name.to_lowercase());
    if metric.grain.is_empty() {
        return Ok(format!("SELECT count(*) = 1 FROM {table}"));
    }
    let keys = metric
        .grain
        .iter()
        .map(|k| format!(r#""{k}""#))
        .collect::<Vec<_>>();
    let present = keys
        .iter()
        .map(|k| format!("{k} IS NOT NULL"))
        .collect::<Vec<_>>()
        .join(" AND ");
    let group = keys.join(", ");
    Ok(format!(
        "SELECT count(*) > 0 AND max(n) = 1 AND min(valid) = 1 FROM
         (SELECT count(*) AS n, CASE WHEN {present} THEN 1 ELSE 0 END AS valid
          FROM {table} GROUP BY {group}) AS groups_checked"
    ))
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Check {
    Grain {
        purpose: String,
        grain: String,
    },
    Assert {
        purpose: String,
        assert: String,
    },
    Grouped {
        purpose: String,
        actual: String,
        reference: String,
    },
    Reconcile {
        purpose: String,
        reconcile: String,
    },
}

fn exact(ty: &DataType) -> bool {
    ty.is_integer() || matches!(ty, DataType::Decimal128(..) | DataType::Decimal256(..))
}

// The last column is the measure. All preceding columns form one composite key.
async fn groups(
    o: &Ontology,
    db: &Store,
    user: &str,
    purpose: &str,
    sql: &str,
) -> Result<std::collections::HashMap<Vec<ScalarValue>, ScalarValue>> {
    let (session, df, inputs) = plan_query(o, db, user, purpose, "", sql, None).await?;
    let mut stream = df.execute_stream().await?;
    let mut totals = std::collections::HashMap::new();
    let mut valid = true;
    while let Some(batch) = stream.try_next().await? {
        let Some((measure, keys)) = batch.columns().split_last() else {
            return Err("missing measure".into());
        };
        if keys.is_empty()
            || !exact(measure.data_type())
            || batch.columns().iter().any(|a| a.logical_null_count() != 0)
        {
            valid = false;
            break;
        }
        for row in 0..batch.num_rows() {
            let key = keys
                .iter()
                .map(|a| ScalarValue::try_from_array(a, row))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            if totals
                .insert(key, ScalarValue::try_from_array(measure, row)?)
                .is_some()
            {
                valid = false;
                break;
            }
        }
        if !valid {
            break;
        }
    }
    report_reads(db, &session, user, purpose, "", "query", &inputs).await?;
    if !valid {
        totals.clear();
    }
    Ok(totals)
}

impl Check {
    async fn passes(&self, o: &Ontology, db: &Store, user: &str, details: bool) -> Result<bool> {
        let generated;
        let (purpose, sql) = match self {
            Self::Grouped {
                purpose,
                actual,
                reference,
            } => {
                if !o.purposes.contains_key(purpose) {
                    return Err("unknown metric purpose".into());
                }
                let values = groups(o, db, user, purpose, actual).await?;
                let expected = groups(o, db, user, purpose, reference).await?;
                if values.is_empty() || expected.is_empty() {
                    if details { println!("empty or invalid groups: check nulls, duplicate keys and exact numeric types"); }
                    return Ok(false);
                }
                if details && values != expected {
                    let mut sample = vec![];
                    let mut missing = 0;
                    let mut extra = 0;
                    let mut changed = 0;
                    for key in values.keys().chain(expected.keys().filter(|k| !values.contains_key(*k))) {
                        let (a, b) = (values.get(key), expected.get(key));
                        match (a, b) {
                            (None, _) => missing += 1,
                            (_, None) => extra += 1,
                            _ if a != b => changed += 1,
                            _ => continue,
                        }
                        if sample.len() < 5 {
                            let show = |v: &ScalarValue| v.to_string().chars().take(100).collect::<String>();
                            sample.push(json!({"key":key.iter().take(8).map(show).collect::<Vec<_>>(),
                                "actual":a.map(show),"reference":b.map(show)}));
                        }
                    }
                    println!("{}", json!({"missing":missing,"extra":extra,"changed":changed,"sample":sample}));
                }
                return Ok(values == expected);
            }
            Self::Grain { purpose, grain } => {
                generated = grain_sql(o, purpose, grain)?;
                (purpose, &generated)
            }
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
            (Self::Assert { .. } | Self::Grain { .. }, [ok]) => Ok(ok
                .as_boolean_opt()
                .is_some_and(|v| v.is_valid(0) && v.value(0))),
            (Self::Reconcile { .. }, [actual, reference]) => {
                // Never round monetary totals through floating point or JSON.
                let ty = actual.data_type();
                Ok(exact(ty)
                    && ty == reference.data_type()
                    && actual.is_valid(0)
                    && reference.is_valid(0)
                    && actual == reference)
            }
            _ => Ok(false),
        }
    }
}

pub async fn suite(o:&Ontology,user:&str,path:&str,details:bool)->Result<()> {
    let yaml = std::fs::read_to_string(path)?;
    let serve::Unique(value) = serde_norway::from_str(&yaml).map_err(|_| "invalid metric suite")?;
    let suite: BTreeMap<String, Check> =
        serde_json::from_value(value).map_err(|_| "invalid metric suite")?;
    if suite.is_empty() || suite.keys().any(|k| !plain(k)) {
        return Err("expected named metric checks".into());
    }
    let db = storage::open().await?;
    let mut failed = false;
    for (name, check) in suite {
        if details { println!("Checking {name}"); }
        let outcome = match check.passes(o, &db, user, details).await {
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
