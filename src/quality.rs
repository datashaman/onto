//! Source-only checks. Only aggregates cross the status persistence boundary.
use super::*;
use chrono::{DateTime, TimeDelta, Utc};
use datafusion::sql::sqlparser::{
    ast::{BinaryOperator as B, Expr as E, UnaryOperator as U, Value as V},
    dialect::GenericDialect,
    parser::Parser,
    tokenizer::Token,
};
use serde::Serialize;
use serve::limits;
use std::collections::{BTreeSet, HashMap};

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(deserialize_with = "status::duration")]
    pub check_every: TimeDelta,
    #[serde(default, deserialize_with = "named")]
    rules: BTreeMap<String, Rule>,
    #[serde(default, deserialize_with = "named")]
    anomalies: BTreeMap<String, Metric>,
}

fn named<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(
    d: D,
) -> std::result::Result<BTreeMap<String, T>, D::Error> {
    let serve::Unique(value) = serve::Unique::deserialize(d)?;
    let map =
        serde_json::from_value::<BTreeMap<String, T>>(value).map_err(serde::de::Error::custom)?;
    if map.is_empty() || map.keys().any(|n| !plain(n)) {
        return Err(serde::de::Error::custom("expected named quality checks"));
    }
    Ok(map)
}

#[derive(Deserialize, PartialEq)]
#[serde(untagged, deny_unknown_fields)]
enum Rule {
    Required {
        field: String,
        required: bool,
    },
    Unique {
        field: String,
        unique: bool,
    },
    Allowed {
        field: String,
        allowed: Vec<Value>,
    },
    Range {
        field: String,
        min: Option<f64>,
        max: Option<f64>,
    },
    Link {
        link: String,
        exists: bool,
    },
    Sql {
        assert: String,
    },
}

#[derive(Deserialize, PartialEq)]
#[serde(tag = "metric", rename_all = "snake_case", deny_unknown_fields)]
enum Metric {
    RowCount { change_pct: f64 },
    Median { field: String, change_pct: f64 },
    MissingRate { field: String, increase_pp: f64 },
    NewCategories { field: String },
}

fn assertion(sql: &str, fields: &mut BTreeSet<String>) -> Result<Expr> {
    fn compile(e: &E, fields: &mut BTreeSet<String>, depth: usize) -> Result<Expr> {
        if depth > 64 {
            return Err("quality expression too deep".into());
        }
        let mut child = |x: &E| compile(x, fields, depth + 1);
        Ok(match e {
            E::Identifier(i) => {
                fields.insert(i.value.clone());
                Expr::Column(Column::new_unqualified(&i.value))
            }
            E::Value(v) => match &v.value {
                V::Boolean(b) => lit(*b),
                V::SingleQuotedString(s) => lit(s.clone()),
                V::Null => lit(ScalarValue::Null),
                V::Number(s, false) => {
                    if let Ok(i) = s.parse::<i64>() {
                        lit(i)
                    } else {
                        let n = s.parse::<f64>()?;
                        if !n.is_finite() {
                            return Err("invalid number".into());
                        }
                        lit(n)
                    }
                }
                _ => return Err("unsupported quality literal".into()),
            },
            E::Nested(x) => child(x)?,
            E::IsNull(x) => child(x)?.is_null(),
            E::IsNotNull(x) => child(x)?.is_not_null(),
            E::UnaryOp { op: U::Not, expr } => !child(expr)?,
            E::UnaryOp { op: U::Minus, expr } => -child(expr)?,
            E::BinaryOp { left, op, right } => {
                let (a, b) = (child(left)?, child(right)?);
                match op {
                    B::Eq => a.eq(b),
                    B::NotEq => a.not_eq(b),
                    B::Gt => a.gt(b),
                    B::Lt => a.lt(b),
                    B::GtEq => a.gt_eq(b),
                    B::LtEq => a.lt_eq(b),
                    B::And => a.and(b),
                    B::Or => a.or(b),
                    B::Plus => a + b,
                    B::Minus => a - b,
                    B::Multiply => a * b,
                    B::Divide => a / b,
                    B::Modulo => a % b,
                    _ => return Err("unsupported quality operator".into()),
                }
            }
            _ => return Err("expected a row predicate".into()),
        })
    }
    if sql.len() > 4096 {
        return Err("quality assertion too long".into());
    }
    let mut parser = Parser::new(&GenericDialect).try_with_sql(sql)?;
    let ast = parser.parse_expr()?;
    if parser.peek_token().token != Token::EOF {
        return Err("expected one predicate".into());
    }
    let expr = compile(&ast, fields, 0)?;
    use datafusion::logical_expr::Operator as Op;
    match &expr {
        Expr::BinaryExpr(b)
            if matches!(
                b.op,
                Op::Plus | Op::Minus | Op::Multiply | Op::Divide | Op::Modulo
            ) =>
        {
            return Err("expected boolean predicate".into());
        }
        Expr::Literal(ScalarValue::Boolean(_), _) => (),
        Expr::Negative(_) | Expr::Literal(_, _) => return Err("expected boolean predicate".into()),
        _ => (),
    }
    Ok(expr)
}

pub type Dependencies = BTreeMap<String, BTreeSet<String>>;
impl Config {
    pub fn dependencies(&self, o: &Ontology, name: &str) -> Result<Dependencies> {
        let ob = &o.objects[name];
        let mut fields = BTreeSet::from([ob.key.clone()]);
        let mut deps = Dependencies::new();
        let invalid = "invalid quality configuration";
        if o.security.is_some() || self.rules.is_empty() && self.anomalies.is_empty() {
            return Err(invalid.into());
        }
        for (n, r) in &self.rules {
            if self.anomalies.contains_key(n) {
                return Err(invalid.into());
            }
            match r {
                Rule::Required {
                    field,
                    required: true,
                }
                | Rule::Unique {
                    field,
                    unique: true,
                } => {
                    fields.insert(field.clone());
                }
                Rule::Allowed { field, allowed } => {
                    let mut seen = BTreeSet::new();
                    if allowed.is_empty()
                        || !allowed.iter().all(|v| {
                            (v.is_string() || v.is_boolean() || v.is_number())
                                && std::mem::discriminant(v) == std::mem::discriminant(&allowed[0])
                                && seen.insert(v.to_string())
                        })
                    {
                        return Err(invalid.into());
                    }
                    fields.insert(field.clone());
                }
                Rule::Range { field, min, max } => {
                    if min.or(*max).is_none()
                        || min.iter().chain(max).any(|x| !x.is_finite())
                        || min.zip(*max).is_some_and(|(a, b)| a > b)
                    {
                        return Err(invalid.into());
                    }
                    fields.insert(field.clone());
                }
                Rule::Link { link, exists: true } => {
                    let l = ob.links.get(link).ok_or(invalid)?;
                    fields.insert(l.via.clone());
                    deps.entry(l.to.clone())
                        .or_default()
                        .insert(o.objects[&l.to].key.clone());
                }
                Rule::Sql { assert } => {
                    assertion(assert, &mut fields).map_err(|_| "invalid quality assertion")?;
                }
                _ => return Err(invalid.into()),
            }
        }
        for m in self.anomalies.values() {
            match m {
                Metric::RowCount { change_pct } | Metric::Median { change_pct, .. }
                    if !change_pct.is_finite() || *change_pct < 0. =>
                {
                    return Err(invalid.into());
                }
                Metric::MissingRate { increase_pp, .. } if !(0.0..=100.).contains(increase_pp) => {
                    return Err(invalid.into());
                }
                Metric::Median { field, .. }
                | Metric::MissingRate { field, .. }
                | Metric::NewCategories { field } => {
                    fields.insert(field.clone());
                }
                _ => (),
            }
        }
        deps.insert(name.to_owned(), fields);
        for (n, fs) in &deps {
            let obj = &o.objects[n];
            if obj.source.is_none()
                || fs.iter().any(|f| {
                    obj.properties
                        .get(f)
                        .is_none_or(|p| p.tags.iter().any(|t| t == "identifier"))
                })
            {
                return Err("quality requires direct, unprotected source fields".into());
            }
        }
        Ok(deps)
    }
    pub fn categories(&self) -> bool {
        self.anomalies
            .values()
            .any(|m| matches!(m, Metric::NewCategories { .. }))
    }
}

pub type Data = BTreeMap<String, Vec<RecordBatch>>;
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "snake_case")]
enum Measure {
    Number(f64),
    Categories(BTreeSet<String>),
    Unknown,
    Overflow,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Sample {
    at: DateTime<Utc>,
    metrics: BTreeMap<String, Measure>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub binding: String,
    #[serde(skip)]
    pub mismatched: bool,
    id: Option<String>,
    rules: BTreeMap<String, Option<usize>>,
    current: Sample,
    baseline: Option<Sample>,
}

fn visit(
    batches: &[RecordBatch],
    field: &str,
    mut f: impl FnMut(Value) -> Result<()>,
) -> Result<()> {
    for batch in batches {
        let col = batch.column_by_name(field).ok_or("missing field")?;
        let ty = col.data_type();
        if !ty.is_string() && !ty.is_numeric() && !matches!(ty, DataType::Null | DataType::Boolean)
        {
            return Err("unsupported field".into());
        }
        for i in 0..col.len() {
            let raw = ScalarValue::try_from_array(col, i)?;
            let mut v = approvals::typed(&raw)?;
            if v.as_str().is_some_and(|s| s.trim().is_empty()) {
                v = Value::Null
            }
            f(v)?;
        }
    }
    Ok(())
}
async fn violations(
    r: &Rule,
    ob: &Object,
    o: &Ontology,
    batches: &[RecordBatch],
    data: &Data,
) -> Result<usize> {
    let mut count = 0;
    match r {
        Rule::Sql { assert } => {
            let expr = assertion(assert, &mut BTreeSet::new())?;
            let ctx = new_ctx();
            for batch in batches {
                let df = ctx.read_batch(batch.clone())?.select(vec![expr.clone()])?;
                for b in df.collect().await? {
                    let values = b.column(0).as_boolean_opt().ok_or("expected boolean")?;
                    count += b.num_rows() - values.true_count();
                }
            }
        }
        Rule::Link { link, .. } => {
            let l = &ob.links[link];
            let mut keys = BTreeSet::new();
            // Use the same text representation as get and incoming link traversal.
            let target = data.get(&l.to).ok_or("target unavailable")?;
            for (rows, field, collect) in [
                (target.as_slice(), &o.objects[&l.to].key, true),
                (batches, &l.via, false),
            ] {
                for batch in rows {
                    let col = batch.column_by_name(field).ok_or("missing link column")?;
                    let values = datafusion::arrow::compute::cast(col, &DataType::Utf8)?;
                    for k in values
                        .as_string::<i32>()
                        .iter()
                        .flatten()
                        .filter(|s| !s.trim().is_empty())
                    {
                        if collect {
                            limits::reserve(k.len() + 64)?;
                            keys.insert(k.to_owned());
                        } else {
                            count += usize::from(!keys.contains(k));
                        }
                    }
                }
            }
        }
        Rule::Unique { field, .. } => {
            let mut seen = HashMap::new();
            visit(batches, field, |v| {
                if !v.is_null() {
                    let key = v.to_string();
                    if let Some(duplicate) = seen.get_mut(&key) {
                        count += if *duplicate { 1 } else { 2 };
                        *duplicate = true;
                    } else {
                        limits::reserve(key.len() + 64)?;
                        seen.insert(key, false);
                    }
                }
                Ok(())
            })?;
        }
        Rule::Required { field, .. } | Rule::Allowed { field, .. } | Rule::Range { field, .. } => {
            visit(batches, field, |v| {
                let bad = if v.is_null() {
                    matches!(r, Rule::Required { .. })
                } else {
                    match r {
                        Rule::Range { min, max, .. } => {
                            let x = v.as_f64().ok_or("expected number")?;
                            min.is_some_and(|a| x < a) || max.is_some_and(|b| x > b)
                        }
                        Rule::Allowed { allowed, .. } => {
                            if std::mem::discriminant(&v) != std::mem::discriminant(&allowed[0]) {
                                return Err("incompatible allowed values".into());
                            }
                            !allowed.contains(&v)
                        }
                        _ => false,
                    }
                };
                count += usize::from(bad);
                Ok(())
            })?;
        }
    }
    Ok(count)
}

fn measure(m: &Metric, batches: &[RecordBatch], key: &[u8]) -> Result<Measure> {
    let rows = batches.iter().map(RecordBatch::num_rows).sum::<usize>();
    let n = match m {
        Metric::RowCount { .. } => rows as f64,
        Metric::MissingRate { field, .. } => {
            let mut missing = 0usize;
            visit(batches, field, |v| {
                missing += usize::from(v.is_null());
                Ok(())
            })?;
            100. * missing as f64 / rows as f64
        }
        Metric::Median { field, .. } => {
            limits::reserve(rows * 8)?;
            let mut values = Vec::with_capacity(rows);
            visit(batches, field, |v| {
                if !v.is_null() {
                    values.push(v.as_f64().ok_or("expected number")?)
                }
                Ok(())
            })?;
            if values.is_empty() {
                return Ok(Measure::Unknown);
            }
            values.sort_unstable_by(f64::total_cmp);
            values[values.len() / 2].midpoint(values[(values.len() - 1) / 2])
        }
        Metric::NewCategories { field } => {
            use hmac::{Hmac, KeyInit, Mac};
            let h = Hmac::<sha2::Sha256>::new_from_slice(key)?;
            let mut set = BTreeSet::new();
            visit(batches, field, |v| {
                if !v.is_null() && set.len() <= 1000 {
                    let mut mac = h.clone();
                    mac.update(v.as_str().ok_or("expected text")?.as_bytes());
                    if set.insert(temporal::hex(&mac.finalize().into_bytes())) {
                        limits::reserve(128)?;
                    }
                }
                Ok(())
            })?;
            return Ok(if set.len() > 1000 {
                Measure::Overflow
            } else {
                Measure::Categories(set)
            });
        }
    };
    Ok(if n.is_finite() {
        Measure::Number(n)
    } else {
        Measure::Unknown
    })
}

impl Config {
    pub async fn observe(
        &self,
        o: &Ontology,
        name: &str,
        data: &Data,
        key: &[u8],
        mut evidence: Evidence,
    ) -> Evidence {
        if let Some(batches) = data.get(name) {
            for (n, r) in &self.rules {
                evidence.rules.insert(
                    n.clone(),
                    violations(r, &o.objects[name], o, batches, data).await.ok(),
                );
            }
            for (n, m) in &self.anomalies {
                evidence.current.metrics.insert(
                    n.clone(),
                    measure(m, batches, key).unwrap_or(Measure::Unknown),
                );
            }
        }
        evidence
    }
}

impl Evidence {
    pub fn new(binding: String, at: DateTime<Utc>, previous: Option<Self>) -> Self {
        let baseline = previous
            .filter(|e| e.binding == binding)
            .and_then(|e| e.baseline);
        Self {
            binding,
            mismatched: false,
            id: Some(uuid::Uuid::new_v4().to_string()),
            rules: BTreeMap::new(),
            current: Sample {
                at,
                metrics: BTreeMap::new(),
            },
            baseline,
        }
    }
    pub fn valid(&self, q: &Config, at: DateTime<Utc>, reachable: bool) -> bool {
        let complete = |sample: &Sample, approved: bool| {
            sample.metrics.len() == q.anomalies.len()
                && q.anomalies
                    .iter()
                    .all(|(name, m)| match (m, sample.metrics.get(name)) {
                        (_, Some(Measure::Unknown)) => !approved,
                        (Metric::NewCategories { .. }, Some(Measure::Overflow)) => !approved,
                        (Metric::NewCategories { .. }, Some(Measure::Categories(set))) => {
                            set.len() <= 1000
                                && set.iter().all(|s| {
                                    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
                                })
                        }
                        (Metric::NewCategories { .. }, _) => false,
                        (Metric::RowCount { .. }, Some(Measure::Number(x))) => {
                            *x >= 0. && x.fract() == 0.
                        }
                        (Metric::MissingRate { .. }, Some(Measure::Number(x))) => {
                            (0.0..=100.).contains(x)
                        }
                        (Metric::Median { .. }, Some(Measure::Number(x))) => x.is_finite(),
                        _ => false,
                    })
        };
        self.current.at == at
            && self
                .id
                .as_ref()
                .is_none_or(|id| uuid::Uuid::parse_str(id).is_ok())
            && self.baseline.as_ref().is_none_or(|b| complete(b, true))
            && if reachable {
                self.rules.keys().eq(q.rules.keys()) && complete(&self.current, false)
            } else {
                self.rules.is_empty() && self.current.metrics.is_empty()
            }
    }
    pub fn promote(&mut self) {
        self.baseline = Some(self.current.clone());
        self.id = None;
    }
}

impl Metric {
    fn compare(&self, current: Option<&Measure>, baseline: Option<&Measure>) -> Value {
        let mut row =
            json!({"state":"unknown","current":null,"baseline":null,"reason":"missing_evidence"});
        match self {
            Self::RowCount { change_pct } | Self::Median { change_pct, .. } => {
                row["change_pct"] = json!(change_pct)
            }
            Self::MissingRate { increase_pp, .. } => row["increase_pp"] = json!(increase_pp),
            Self::NewCategories { .. } => (),
        }
        let display = |m: Option<&Measure>| match m {
            Some(Measure::Number(n)) => json!(n),
            Some(Measure::Categories(s)) => json!(s.len()),
            _ => Value::Null,
        };
        row["current"] = display(current);
        row["baseline"] = display(baseline);
        if matches!(current, Some(Measure::Overflow)) {
            row["reason"] = json!("category_limit")
        }
        if row["current"].is_null() {
            return row;
        }
        if baseline.is_none() {
            row["state"] = json!("unbaselined");
            row["reason"] = json!("baseline_required");
            return row;
        }
        let warn = match (self, current, baseline) {
            (
                Self::NewCategories { .. },
                Some(Measure::Categories(c)),
                Some(Measure::Categories(b)),
            ) => {
                let added = c.difference(b).count();
                row["added"] = json!(added);
                added > 0
            }
            (
                Self::MissingRate { increase_pp, .. },
                Some(Measure::Number(c)),
                Some(Measure::Number(b)),
            ) => {
                row["delta_pp"] = json!(c - b);
                c - b > *increase_pp
            }
            (
                Self::RowCount { change_pct } | Self::Median { change_pct, .. },
                Some(Measure::Number(c)),
                Some(Measure::Number(b)),
            ) => {
                if *b == 0. {
                    row["delta"] = json!(c);
                    *c != 0.
                } else {
                    let delta = (c - b) / b.abs() * 100.;
                    if !delta.is_finite() {
                        row["reason"] = json!("numeric_overflow");
                        return row;
                    }
                    row["delta_pct"] = json!(delta);
                    delta.abs() > *change_pct
                }
            }
            _ => return row,
        };
        row["state"] = json!(if warn { "warn" } else { "pass" });
        row["reason"] = json!(if warn { "threshold_exceeded" } else { "ok" });
        row
    }
}

impl Config {
    pub fn evaluate(&self, saved: Option<&Evidence>, now: DateTime<Utc>, fresh: bool) -> Value {
        let monitor = match saved {
            Some(e) if e.current.at <= now => {
                if now - e.current.at > self.check_every {
                    "overdue"
                } else {
                    "current"
                }
            }
            _ => "never_checked",
        };
        let current = saved.filter(|_| monitor == "current");
        let baseline = saved.and_then(|e| e.baseline.as_ref());
        let mut row = json!({"monitor":monitor,"baseline_at":baseline.map(|b|b.at),"promotion_id":null,"rules":{},"anomalies":{}});
        for n in self.rules.keys() {
            let violations = current.and_then(|e| e.rules.get(n).copied().flatten());
            let state = match violations {
                Some(0) => "pass",
                Some(_) => "fail",
                None => "unknown",
            };
            row["rules"][n] = json!({"state":state,"violations":violations});
        }
        for (n, m) in &self.anomalies {
            row["anomalies"][n] = m.compare(
                current.and_then(|e| e.current.metrics.get(n)),
                baseline.and_then(|b| b.metrics.get(n)),
            );
        }
        if fresh
            && !self.anomalies.is_empty()
            && let Some(e) = current
            && checks(&row).all(|r| r["state"] != "fail" && r["state"] != "unknown")
        {
            row["promotion_id"] = json!(e.id);
        }
        row
    }
}
fn checks(row: &Value) -> impl Iterator<Item = &Value> {
    ["rules", "anomalies"]
        .into_iter()
        .flat_map(|k| row[k].as_object().unwrap().values())
}
pub fn verdict(row: &Value) -> &'static str {
    for state in ["fail", "unknown", "unbaselined", "warn"] {
        if checks(row).any(|r| r["state"] == state) {
            return if state == "unbaselined" {
                "unknown"
            } else {
                state
            };
        }
    }
    "pass"
}
pub fn print(name: &str, q: &Value) {
    println!(
        "  Quality {} · baseline {}",
        q["monitor"].as_str().unwrap(),
        q["baseline_at"].as_str().unwrap_or("none")
    );
    for group in ["rules", "anomalies"] {
        for (n, r) in q[group].as_object().unwrap() {
            let details = r
                .as_object()
                .unwrap()
                .iter()
                .filter(|(k, v)| k.as_str() != "state" && !v.is_null() && *v != "ok")
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" ");
            println!(
                "  {}  {n}  {details}",
                r["state"].as_str().unwrap().to_uppercase()
            );
        }
    }
    if let Some(id) = q["promotion_id"].as_str() {
        println!("  After review: onto status --promote {name} --observation {id}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds_and_expiry() -> Result<()> {
        let metric = Metric::Median {
            field: "value".into(),
            change_pct: 25.,
        };
        let compare = |x, y| metric.compare(Some(&Measure::Number(x)), Some(&Measure::Number(y)));
        assert_eq!(compare(-75., -100.)["state"], "pass");
        assert_eq!(compare(-126., -100.)["state"], "warn");
        assert_eq!(compare(0., 0.)["state"], "pass");
        assert_eq!(compare(1., 0.)["delta"], 1.);
        let q: Config = serde_norway::from_str(
            "check_every: 5m\nanomalies: {count: {metric: row_count, change_pct: 25}}",
        )?;
        let now = Utc::now();
        let mut e = Evidence::new(String::new(), now, None);
        e.current
            .metrics
            .insert("count".into(), Measure::Number(0.));
        let at = |s| q.evaluate(Some(&e), now + TimeDelta::seconds(s), true);
        assert!(at(300)["promotion_id"].is_string());
        assert_eq!(at(301)["monitor"], "overdue");
        assert!(at(301)["promotion_id"].is_null());
        assert_eq!(verdict(&at(-1)), "unknown");
        Ok(())
    }

    #[test]
    fn exact_categories_and_missing_values() -> Result<()> {
        let batch = |values: Vec<Option<String>>| {
            RecordBatch::try_from_iter([("v", Arc::new(StringArray::from(values)) as ArrayRef)])
                .unwrap()
        };
        let categories = Metric::NewCategories { field: "v".into() };
        let many = batch((0..1001).map(|v| Some(v.to_string())).collect());
        assert!(matches!(
            measure(&categories, &[many], b"key")?,
            Measure::Overflow
        ));
        let missing = Metric::MissingRate {
            field: "v".into(),
            increase_pp: 10.,
        };
        assert!(matches!(measure(&missing, &[], &[])?, Measure::Unknown));
        let rows = batch(vec![
            None,
            Some("  ".into()),
            Some("ok".into()),
            Some("ok".into()),
        ]);
        assert!(matches!(
            measure(&missing, &[rows], &[])?,
            Measure::Number(50.)
        ));
        Ok(())
    }
}
