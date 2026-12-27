//! Confirmed cross-source identities. Decisions reference keys and fingerprints, never copied rows.
use super::*;
use serde::Serialize;
use serve::limits;
use std::{
    collections::BTreeSet as Set,
    io::{self, IsTerminal},
};
type Dict<T> = BTreeMap<String, T>;
const INVALID: &str = "invalid reconciliation definition or reviewer access";
const STALE: &str = "review changed or unavailable, scan again";
const LIMIT: &str = "incomplete reconciliation, narrow the project or match rules";
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub sources: Vec<String>,
    #[serde(rename = "match")]
    rules: Vec<Rule>,
    pub fields: Vec<String>,
    #[serde(default)]
    prefer: Dict<String>,
    pub reviewers: Vec<String>,
}
#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Rule {
    fields: Vec<String>,
    #[serde(default)]
    normalize: Vec<String>,
}
pub fn definitions<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Dict<View>, D::Error> {
    let serve::Unique(value) = serve::Unique::deserialize(d)?;
    serde_json::from_value(value).map_err(serde::de::Error::custom)
}
fn distinct(v: &[String]) -> bool {
    !v.is_empty() && v.iter().collect::<Set<_>>().len() == v.len()
}
impl View {
    pub fn uses(&self, f: &str) -> bool {
        self.fields.iter().any(|x| x == f) || self.rules.iter().any(|r| r.fields.iter().any(|x| x == f))
    }
    fn matching(&self) -> impl Iterator<Item = &String> {
        self.rules.iter().flat_map(|r| r.fields.iter())
    }
    fn normalize(&self, f: &str, v: &Value) -> Option<Value> {
        if v.is_null() {
            return None;
        }
        let Some(text) = v.as_str() else { return Some(v.clone()) };
        let mut s = text.to_owned();
        if let Some(r) = self.rules.iter().find(|r| r.fields.iter().any(|x| x == f)) {
            for op in &r.normalize {
                s = match op.as_str() {
                    "trim" => s.trim().to_string(),
                    "lowercase" => s.to_lowercase(),
                    _ => s.chars().filter(char::is_ascii_digit).collect(),
                };
            }
        }
        (!s.trim().is_empty()).then(|| json!(s))
    }
}
pub fn install(o: &mut Ontology) -> Result<()> {
    for (name, v) in &o.reconciliation {
        if o.security.is_some()
            || !plain(name)
            || o.objects.keys().any(|k| k.eq_ignore_ascii_case(name))
            || v.sources.len() < 2
            || !distinct(&v.sources)
            || !distinct(&v.fields)
            || !distinct(&v.reviewers)
            || v.rules.is_empty()
            || v.sources
                .iter()
                .any(|s| o.objects.get(s).is_none_or(|ob| ob.source.is_none()))
        {
            return Err(INVALID.into());
        }
        if v.rules.iter().enumerate().any(|(i, r)| v.rules[..i].contains(r)) {
            return Err(INVALID.into());
        }
        let mut norms = BTreeMap::new();
        for r in &v.rules {
            if !distinct(&r.fields)
                || !r.normalize.is_empty() && !distinct(&r.normalize)
                || r.normalize
                    .iter()
                    .any(|x| !matches!(x.as_str(), "trim" | "digits" | "lowercase"))
            {
                return Err(INVALID.into());
            }
            for f in &r.fields {
                if norms.insert(f, &r.normalize).is_some_and(|n| n != &r.normalize)
                    || v.sources.iter().any(|s| !o.objects[s].properties.contains_key(f))
                {
                    return Err(INVALID.into());
                }
            }
        }
        // Treat virtual objects as derived for mutation guards. Never plan them as private SQL.
        let mut obj = Object {
            key: "id".into(),
            sql: Some(String::new()),
            ..Object::default()
        };
        obj.properties.insert(
            "id".into(),
            Property {
                tags: vec![],
                r#type: None,
            },
        );
        for f in &v.fields {
            let props = v
                .sources
                .iter()
                .filter_map(|s| o.objects[s].properties.get(f))
                .collect::<Vec<_>>();
            if props.is_empty() || !plain(f) || obj.properties.keys().any(|x| x.eq_ignore_ascii_case(f)) {
                return Err(INVALID.into());
            }
            obj.properties.insert(
                f.clone(),
                Property {
                    tags: props
                        .iter()
                        .flat_map(|p| p.tags.clone())
                        .collect::<Set<_>>()
                        .into_iter()
                        .collect(),
                    r#type: None,
                },
            );
        }
        if v.prefer
            .iter()
            .any(|(f, s)| !v.fields.contains(f) || !v.sources.contains(s) || !o.objects[s].properties.contains_key(f))
        {
            return Err(INVALID.into());
        }
        o.objects.insert(name.clone(), obj);
    }
    Ok(())
}
pub fn policies(o: &Ontology, out: &mut String) {
    for (name, v) in &o.reconciliation {
        for (purpose, p) in &o.purposes {
            let has = |s: &str, f: &str| {
                p.reads
                    .iter()
                    .any(|r| r == &format!("{s}.*") || r == &format!("{s}.{f}"))
            };
            let source = |s: &str, f: &str| has(s, f) || p.reads.iter().any(|r| r == "*");
            let identity = has(name, "id")
                && v.sources.iter().all(|s| {
                    !p.filters.contains_key(s) && source(s, &o.objects[s].key) && v.matching().all(|f| source(s, f))
                });
            for f in o.objects[name].properties.keys() {
                if !identity
                    || !has(name, f)
                    || f != "id"
                        && v.sources
                            .iter()
                            .any(|s| o.objects[s].properties.contains_key(f) && !source(s, f))
                {
                    out.push_str(&format!("forbid(principal, action == Action::\"read\", resource == Field::\"{name}.{f}\") when {{ context.purpose == \"{purpose}\" }};\n"));
                }
            }
        }
    }
}
pub fn validate(o: &Ontology) -> Result<()> {
    for (n, v) in &o.reconciliation {
        for p in &v.reviewers {
            for s in v.sources.iter().chain([n]) {
                let ob = &o.objects[s];
                for f in ob.properties.keys().filter(|f| *f == &ob.key || v.uses(f)) {
                    if operator::decision(o, p, &format!("{s}.{f}"))? != "allowed" {
                        return Err(INVALID.into());
                    }
                }
            }
        }
    }
    Ok(())
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
struct Group {
    id: Option<String>,
    anchor_binding: Option<String>,
    members: Dict<Pair>,
    rejected: Vec<Pair>,
    choices: Dict<Choice>,
}
#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct Pair {
    source: String,
    key: String,
    evidence: String,
}
#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct Choice {
    source: String,
    evidence: String,
}
#[derive(Serialize, Deserialize, Clone)]
struct Event {
    decision: String,
    at: String,
    actor: String,
    purpose: String,
    reason: String,
    anchor: String,
    operation: Value,
    before: Group,
    after: Group,
}
fn digest(v: &impl Serialize) -> String {
    hash(&serde_json::to_vec(v).expect("serializable evidence"))
}
fn project_key(name: &str) -> Result<String> {
    Ok(digest(&(std::env::current_dir()?.as_os_str().as_encoded_bytes(), name)))
}
async fn events(db: &Store, name: &str) -> Result<Vec<Event>> {
    let project = project_key(name)?;
    let sizes: Vec<(i64,)> = rows!(
        db,
        "SELECT CAST(COALESCE(SUM(length(event)),0) AS BIGINT) FROM onto_identity_log WHERE project=$1",
        &project
    );
    let bytes = usize::try_from(sizes[0].0)?.saturating_mul(4);
    if bytes > limits::load()?.memory {
        return Err(LIMIT.into());
    }
    limits::reserve(bytes)?;
    let rows: Vec<(String,)> = rows!(
        db,
        "SELECT event FROM onto_identity_log WHERE project=$1 ORDER BY seq",
        project
    );
    rows.into_iter().map(|(s,)| Ok(serde_json::from_str(&s)?)).collect()
}
async fn cut(db: &Store) -> Result<i64> {
    let rows: Vec<(i64,)> = rows!(db, "SELECT COALESCE(MAX(id),0) FROM edits");
    Ok(rows[0].0)
}
async fn append(db: &Store, name: &str, seq: i64, edits: i64, event: &Event) -> Result<()> {
    let project = project_key(name)?;
    let body = serde_json::to_string(event)?;
    locked!(db, tx, {
        let (next,current):(i64,i64)=sqlx::query_as("SELECT COALESCE(MAX(seq),0)+1,(SELECT COALESCE(MAX(id),0) FROM edits) FROM onto_identity_log WHERE project=$1").bind(&project).fetch_one(&mut *tx).await?;
        if next != seq || current != edits {
            return Err(STALE.into());
        }
        sqlx::query("INSERT INTO onto_identity_log(project,seq,event) VALUES($1,$2,$3)")
            .bind(&project)
            .bind(seq)
            .bind(&body)
            .execute(&mut *tx)
            .await?;
    });
    Ok(())
}

type Row = Dict<Value>;
struct Scan<'a> {
    view: &'a View,
    keys: Dict<String>,
    rows: Dict<Dict<Row>>,
    types: Dict<DataType>,
    edits: Set<(String, String, String)>,
    binding: String,
    anchor_binding: String,
    log: Vec<Event>,
    groups: Dict<Group>,
    pairs: Dict<Vec<(Pair, Vec<Vec<String>>)>>,
    owners: Dict<Dict<String>>,
}
type Built<'a> = [(&'a String, DataFrame)];
impl<'a> Scan<'a> {
    async fn load(o: &'a Ontology, db: &Store, name: &str, built: &Built<'_>) -> Result<Self> {
        let view = &o.reconciliation[name];
        let mut types = Dict::new();
        let mut keys = Dict::new();
        let mut rows = Dict::new();
        let mut edits = Set::new();
        let mut bindings = vec![];
        let bound = limits::load()?.rows;
        let mut remaining = bound;
        for source in &view.sources {
            let ob = &o.objects[source];

            let df = &built.iter().find(|(n, _)| *n == source).ok_or(INVALID)?.1;
            keys.insert(source.clone(), ob.key.clone());
            let key_type = df.schema().field_with_unqualified_name(&ob.key)?.data_type();
            bindings.push((
                status::binding(ob),
                &ob.key,
                if key_type.is_integer() { "integer" } else { "text" },
            ));
            let mut fields = vec![];
            for f in df.schema().fields() {
                let k = f.name();
                if !view.uses(k) && k != &ob.key {
                    continue;
                }
                let ty = f.data_type();
                if (k == &ob.key || view.matching().any(|x| x == k)) && !(ty.is_string() || ty.is_integer())
                    || view
                        .rules
                        .iter()
                        .any(|r| r.fields.contains(k) && !r.normalize.is_empty())
                        && !ty.is_string()
                {
                    return Err(INVALID.into());
                }
                if view.uses(k) {
                    let t = if ty.is_string() { DataType::Utf8 } else { ty.clone() };
                    if types.insert(k.clone(), t.clone()).is_some_and(|old| old != t) {
                        return Err(INVALID.into());
                    }
                }
                fields.push(Expr::Column(Column::from_name(k)));
            }
            let mut records = Dict::new();
            for batch in limits::collect(df.clone().select(fields)?, true).await? {
                for i in 0..batch.num_rows() {
                    remaining = remaining.checked_sub(1).ok_or(LIMIT)?;
                    let mut row = Row::new();
                    for (col, f) in batch.columns().iter().zip(batch.schema().fields()) {
                        let value = ScalarValue::try_from_array(col, i)?;
                        let raw = if value.is_null() {
                            Value::Null
                        } else if matches!(f.data_type(), DataType::Decimal128(..)) {
                            json!(value.cast_to(&DataType::Utf8)?.to_string())
                        } else {
                            approvals::typed(&value)?
                        };
                        row.insert(f.name().clone(), raw);
                    }
                    limits::reserve(serde_json::to_vec(&row)?.len() * 3 + row.len() * 128)?;
                    let id = &row[&ob.key];
                    let key = id.as_str().map(str::to_owned).unwrap_or_else(|| id.to_string());
                    if id.is_null() || key.trim().is_empty() || records.insert(key, row).is_some() {
                        return Err(INVALID.into());
                    }
                }
            }
            for (k, f, _) in db.latest(source).await? {
                edits.insert((source.clone(), k, f));
            }
            rows.insert(source.clone(), records);
        }
        let log = events(db, name).await?;
        let groups: Dict<_> = log.iter().map(|e| (e.anchor.clone(), e.after.clone())).collect();
        let mut owners = Dict::<Dict<String>>::new();
        for (a, g) in &groups {
            for (s, p) in &g.members {
                owners.entry(s.clone()).or_default().insert(p.key.clone(), a.clone());
            }
        }
        let anchor_binding = digest(&(&view.sources[0], &bindings[0]));
        let binding = digest(&(&view.sources, &view.rules, bindings));
        let mut scan = Self {
            view,
            keys,
            rows,
            types,
            edits,
            binding,
            anchor_binding,
            log,
            groups,
            owners,
            pairs: Dict::new(),
        };
        scan.index(bound)?;
        Ok(scan)
    }
    fn tuple(&self, r: &Rule, row: &Row) -> Option<Vec<Value>> {
        r.fields.iter().map(|f| self.view.normalize(f, &row[f])).collect()
    }
    fn index(&mut self, mut remaining: usize) -> Result<()> {
        let v = self.view;
        let mut edges = BTreeMap::new();
        let anchor = &self.rows[&v.sources[0]];
        for r in &v.rules {
            let mut index = Dict::new();
            for (a, row) in anchor {
                if let Some(t) = self.tuple(r, row) {
                    index.entry(digest(&t)).or_insert_with(Vec::new).push(a);
                }
            }
            for s in &v.sources[1..] {
                for (k, row) in &self.rows[s] {
                    if let Some(t) = self.tuple(r, row)
                        && let Some(matches) = index.get(&digest(&t))
                    {
                        for &a in matches {
                            remaining = remaining.checked_sub(1).ok_or(LIMIT)?;
                            edges.entry((a, s, k)).or_insert_with(Vec::new).push(r.fields.clone());
                        }
                    }
                }
            }
        }
        for ((a, s, k), why) in edges {
            let evidence = digest(&(
                &self.binding,
                a,
                s,
                k,
                v.matching()
                    .map(|f| (v.normalize(f, &anchor[a][f]), v.normalize(f, &self.rows[s][k][f])))
                    .collect::<Vec<_>>(),
            ));
            self.pairs.entry(a.clone()).or_default().push((
                Pair {
                    source: s.clone(),
                    key: k.clone(),
                    evidence,
                },
                why,
            ));
        }
        for pairs in self.pairs.values_mut() {
            pairs.sort_by_key(|(p, _)| v.sources.iter().position(|s| s == &p.source));
        }
        Ok(())
    }
    fn active(&self, a: &str, g: &Group) -> bool {
        !g.members.is_empty()
            && g.members
                .values()
                .all(|p| self.pairs.get(a).is_some_and(|ps| ps.iter().any(|(x, _)| x == p)))
    }
    fn resolve(&self, a: &str, g: &Group, f: &str) -> (Value, Value, String) {
        let mut values = vec![];
        for s in &self.view.sources {
            let key = if s == &self.view.sources[0] {
                a
            } else if let Some(p) = g.members.get(s) {
                &p.key
            } else {
                continue;
            };
            if let Some(raw) = self.rows[s].get(key).and_then(|r| r.get(f))
                && let Some(normal) = self.view.normalize(f, raw)
            {
                values.push((
                    s,
                    key,
                    raw,
                    normal,
                    self.edits.contains(&(s.clone(), key.to_string(), f.into())),
                ));
            }
        }
        let evidence = digest(&(&self.binding, f, &g.members, &values, self.view.prefer.get(f)));
        let choice = g.choices.get(f);
        let same = values.iter().all(|x| x.3 == values[0].3);
        let (state, win) = if values.is_empty() {
            ("missing", None)
        } else if same {
            ("agreement", values.first())
        } else if let Some(c) = choice {
            (
                "chosen",
                values.iter().find(|x| x.0 == &c.source && c.evidence == evidence),
            )
        } else {
            (
                "preferred",
                values.iter().find(|x| Some(x.0) == self.view.prefer.get(f)),
            )
        };
        let state = if !same && win.is_none() { "unresolved" } else { state };
        let contributors = values
            .iter()
            .filter(|x| same || Some(x.0) == win.map(|w| w.0))
            .map(|x| json!({"source":x.0,"key":x.1,"corrected":x.4}))
            .collect::<Vec<_>>();
        (
            win.map_or(Value::Null, |w| w.2.clone()),
            json!({"state":state,"contributors":contributors,"disagreement":!same}),
            evidence,
        )
    }
    fn output(&self, a: &str, g: &Group) -> Value {
        if !self.active(a, g) {
            return Value::Null;
        }
        let mut result = json!({"id":g.id,"fields":{}});
        for f in &self.view.fields {
            let (value, mut info, _) = self.resolve(a, g, f);
            info["value"] = value;
            result["fields"][f] = info;
        }
        result
    }
}

pub async fn table(o: &Ontology, db: &Store, name: &str, built: &Built<'_>) -> Result<DataFrame> {
    if hash(&std::fs::read("ontology.yaml")?) != o.revision {
        return Err(STALE.into());
    }
    let scan = Scan::load(o, db, name, built).await?;
    if scan.groups.values().any(|g| !g.members.is_empty() && g.id.is_none()) {
        return Err(STALE.into());
    }
    let groups = scan
        .groups
        .iter()
        .filter(|(a, g)| scan.active(a, g))
        .collect::<Vec<_>>();
    let mut cols = vec![(
        "id".to_owned(),
        Arc::new(StringArray::from_iter_values(
            groups.iter().map(|(_, g)| g.id.as_deref().unwrap()),
        )) as ArrayRef,
    )];
    for f in &scan.view.fields {
        let values = groups
            .iter()
            .map(|(a, g)| {
                let (v, _, _) = scan.resolve(a, g, f);
                match v {
                    Value::Null => None,
                    Value::String(s) => Some(s),
                    _ => Some(v.to_string()),
                }
            })
            .collect::<Vec<_>>();
        let arr = StringArray::from(values);
        let ty = &scan.types[f];
        let cast = datafusion::arrow::compute::cast_with_options(
            &arr,
            ty,
            &datafusion::arrow::compute::CastOptions {
                safe: false,
                ..Default::default()
            },
        )?;
        cols.push((f.clone(), cast));
    }
    Ok(new_ctx().read_batch(RecordBatch::try_from_iter(cols)?)?)
}

async fn scan<'a>(o: &'a Ontology, db: &Store, name: &str) -> Result<Scan<'a>> {
    let built = build_selected(
        o,
        Some(db),
        &mut Dict::new(),
        Some(&o.reconciliation[name].sources),
        false,
    )
    .await?;
    Scan::load(o, db, name, &built).await
}
pub async fn provenance(o: &Ontology, db: &Store, purpose: &str, name: &str, id: &str, f: &str) -> Result<Value> {
    if !o
        .reconciliation
        .get(name)
        .is_some_and(|v| v.fields.iter().any(|x| x == f))
        || operator::decision(o, purpose, &format!("{name}.{f}"))? != "allowed"
    {
        return Err(INVALID.into());
    }
    if hash(&std::fs::read("ontology.yaml")?) != o.revision {
        return Err(STALE.into());
    }
    let data = scan(o, db, name).await.map_err(|_| STALE)?;
    let (a, g) = data
        .groups
        .iter()
        .find(|(a, g)| g.id.as_deref() == Some(id) && data.active(a, g))
        .ok_or(STALE)?;
    Ok(data.resolve(a, g, f).1)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    anchor: String,
    kind: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    field: String,
    #[serde(default)]
    members: Dict<String>,
}
impl Scan<'_> {
    fn revision(&self, edits: i64) -> String {
        digest(&(&self.binding, &self.rows, &self.groups, self.log.len(), edits))
    }
    fn candidates(&self, a: &str) -> &[(Pair, Vec<Vec<String>>)] {
        self.pairs.get(a).map_or(&[], Vec::as_slice)
    }
    fn owner(&self, p: &Pair) -> Option<&String> {
        self.owners.get(&p.source)?.get(&p.key)
    }
    fn report(&self, name: &str, edits: i64) -> Result<Value> {
        let v = self.view;
        let mut anchors = vec![];
        let mut seen = Set::new();
        let mut competition = Dict::<Dict<Vec<&String>>>::new();
        for (a, pairs) in &self.pairs {
            for (p, _) in pairs {
                seen.insert((&p.source, &p.key));
                if !self.groups.get(a).is_some_and(|g| g.rejected.contains(p)) {
                    competition
                        .entry(p.source.clone())
                        .or_default()
                        .entry(p.key.clone())
                        .or_default()
                        .push(a);
                }
            }
        }
        let mut counts = Dict::<usize>::new();
        let mut budget = limits::load()?.bytes;
        for a in self.rows[&v.sources[0]].keys().chain(
            self.groups
                .keys()
                .filter(|a| !self.rows[&v.sources[0]].contains_key(*a)),
        ) {
            let empty = Group::default();
            let g = self.groups.get(a).unwrap_or(&empty);
            let mut candidates = vec![];
            let mut sources = Set::new();
            let (mut ambiguous, mut pending) = (false, false);
            let mut rejected = false;
            for (p, why) in self.candidates(a) {
                let others = competition
                    .get(&p.source)
                    .and_then(|m| m.get(&p.key))
                    .cloned()
                    .unwrap_or_default();
                let owner = self.owner(p);
                let state = if g.rejected.contains(p) {
                    rejected = true;
                    *counts.entry("rejected".into()).or_default() += 1;
                    "rejected"
                } else if g.members.get(&p.source) == Some(p) {
                    "confirmed"
                } else if owner.is_some_and(|x| x != a) {
                    "assigned"
                } else {
                    pending = true;
                    ambiguous |= others.len() > 1 || !sources.insert(&p.source) || g.members.contains_key(&p.source);
                    "proposed"
                };
                budget = budget
                    .checked_sub(serde_json::to_vec(&(&others, &self.rows[&p.source][&p.key]))?.len())
                    .ok_or(LIMIT)?;
                candidates.push(json!({"source":p.source,"key":p.key,"key_value":self.rows[&p.source][&p.key][&self.keys[&p.source]],"state":state,"owner":owner,"matches":why,"anchors":others,"values":self.rows[&p.source][&p.key]}));
            }
            let output = self.output(a, g);
            let state = if !g.members.is_empty() && output.is_null() {
                "needs_review"
            } else if ambiguous {
                "ambiguous"
            } else if pending {
                "proposed"
            } else if !output.is_null() {
                "confirmed"
            } else if rejected {
                "rejected_only"
            } else {
                "unmatched"
            };
            *counts.entry(state.into()).or_default() += 1;
            for value in output["fields"].as_object().into_iter().flatten().map(|(_, v)| v) {
                if value["disagreement"] == true {
                    *counts.entry("conflicts".into()).or_default() += 1
                }
                if value["state"] == "unresolved" {
                    *counts.entry("unresolved".into()).or_default() += 1
                }
            }
            let members = g
                .members
                .iter()
                .map(|(s, p)| (s.clone(), json!(p.key)))
                .collect::<Map<_, _>>();
            anchors.push(json!({"anchor":a,"competing":ambiguous,"key_value":self.rows[&v.sources[0]].get(a).map(|r|&r[&self.keys[&v.sources[0]]]),"source":v.sources[0],"values":self.rows[&v.sources[0]].get(a),"state":state,"members":members,"candidates":candidates,"output":output,"id":g.id,"history":self.log.iter().filter(|e|e.anchor==*a).collect::<Vec<_>>()}));
        }
        let mut unattached = vec![];
        for s in &v.sources[1..] {
            for (k, row) in &self.rows[s] {
                if !seen.contains(&(s, k)) && !self.owners.get(s).is_some_and(|m| m.contains_key(k)) {
                    unattached.push(json!({"source":s,"key":k,"key_value":row[&self.keys[s]],"values":row}));
                }
            }
        }
        counts.insert("unattached".into(), unattached.len());
        Ok(
            json!({"version":1,"view":name,"checked_at":chrono::Utc::now(),"revision":self.revision(edits),"counts":counts,"anchors":anchors,"unattached":unattached}),
        )
    }
    fn change(&self, op: &Action, id: &str) -> Result<(Group, Group)> {
        let a = &op.anchor;
        let before = self.groups.get(a).cloned().unwrap_or_default();
        if op.anchor.len() > 4096
            || op.key.len() > 4096
            || op.source.len() > 256
            || op.field.len() > 256
            || op.members.len() > self.view.sources.len()
            || op.members.iter().any(|(s, k)| s.len() > 256 || k.len() > 4096)
        {
            return Err(INVALID.into());
        }
        let mut g = before.clone();
        g.choices.retain(|f, _| self.view.fields.contains(f));
        let pair = |s: &str, k: &str| {
            self.candidates(a)
                .iter()
                .find(|(p, _)| p.source == s && p.key == k)
                .map(|(p, _)| p.clone())
                .ok_or(STALE)
        };
        match op.kind.as_str() {
            "confirm" if !op.members.is_empty() => {
                for (s, k) in &op.members {
                    let p = pair(s, k)?;
                    if g.rejected.contains(&p)
                        || self.owner(&p).is_some_and(|x| x != a)
                        || g.members.get(s).is_some_and(|old| old.key != *k)
                    {
                        return Err(STALE.into());
                    }
                    g.members.insert(s.clone(), p);
                }
                if g.anchor_binding.as_ref() != Some(&self.anchor_binding) {
                    g.id = Some(id.into());
                    g.anchor_binding = Some(self.anchor_binding.clone());
                }
                if !self.active(a, &g) {
                    return Err(STALE.into());
                }
            }
            "reject" => {
                let p = pair(&op.source, &op.key)?;
                if self.owner(&p).is_some() || g.rejected.contains(&p) {
                    return Err(STALE.into());
                }
                g.rejected.push(p);
            }
            "detach" => {
                g.members.remove(&op.source).ok_or(STALE)?;
            }
            "choose" if self.active(a, &g) && self.view.fields.contains(&op.field) => {
                let key = if op.source == self.view.sources[0] {
                    a
                } else {
                    &g.members.get(&op.source).ok_or(STALE)?.key
                };
                let value = self.rows[&op.source][key].get(&op.field).ok_or(STALE)?;
                let (_, info, evidence) = self.resolve(a, &g, &op.field);
                if info["disagreement"] != true || self.view.normalize(&op.field, value).is_none() {
                    return Err(STALE.into());
                }
                g.choices.insert(
                    op.field.clone(),
                    Choice {
                        source: op.source.clone(),
                        evidence,
                    },
                );
            }
            "reverse" => {
                let e = self.log.iter().rev().find(|e| e.anchor == *a).ok_or(STALE)?;
                if op.key != e.decision {
                    return Err(STALE.into());
                }
                g = e.before.clone();
                if g.id.is_none() {
                    g.id.clone_from(&before.id);
                    g.anchor_binding.clone_from(&before.anchor_binding);
                }
                if !g.members.is_empty() && !self.active(a, &g)
                    || g.members.values().any(|p| self.owner(p).is_some_and(|x| x != a))
                {
                    return Err(STALE.into());
                }
            }
            _ => return Err(STALE.into()),
        }
        if op.kind == "reverse"
            && g.choices.iter().any(|(f, c)| {
                !self.view.fields.contains(f) || !self.active(a, &g) || self.resolve(a, &g, f).2 != c.evidence
            })
        {
            return Err(STALE.into());
        }
        if g == before {
            return Err(STALE.into());
        }
        Ok((before, g))
    }
}

#[derive(Clone)]
pub struct Preview {
    name: String,
    revision: String,
    event: Event,
    started: std::time::Instant,
    competing: bool,
}
pub struct Review<'a> {
    pub o: &'a Ontology,
    pub db: &'a Store,
    pub user: &'a str,
    pub purpose: &'a str,
}
impl Review<'_> {
    fn authorize(&self, name: &str) -> Result<()> {
        if !self
            .o
            .reconciliation
            .get(name)
            .is_some_and(|v| v.reviewers.iter().any(|p| p == self.purpose))
            || hash(&std::fs::read("ontology.yaml")?) != self.o.revision
        {
            return Err(STALE.into());
        }
        Ok(())
    }
    pub async fn request(&self, r: &Value, prior: Option<Preview>) -> Result<(Value, Option<Preview>)> {
        let name = r["view"].as_str().ok_or(INVALID)?;
        self.authorize(name)?;
        if r["operation"] == "cancel" {
            return Ok((json!({"cancelled":true}), None));
        }
        let confirm = r["operation"] == "confirm";
        if confirm {
            let p = prior.as_ref().ok_or(STALE)?;
            if p.name != name || r["decision"] != p.event.decision || p.competing && r["acknowledge"] != true {
                return Err(STALE.into());
            }
            if events(self.db, name)
                .await?
                .iter()
                .any(|e| e.decision == p.event.decision)
            {
                return Ok((json!({"recorded":p.event.decision}), prior));
            }
            if p.started.elapsed().as_secs() >= 120 {
                return Err(STALE.into());
            }
        }
        let edits = cut(self.db).await?;
        let data = scan(self.o, self.db, name).await.map_err(|_| LIMIT)?;
        if edits != cut(self.db).await? {
            return Err(STALE.into());
        }
        let revision = data.revision(edits);
        if confirm {
            let p = prior.as_ref().ok_or(STALE)?;
            if p.revision != revision || p.started.elapsed().as_secs() >= 120 {
                return Err(STALE.into());
            }
            self.authorize(name)?;
            let mut e = p.event.clone();
            e.at = chrono::Utc::now().to_rfc3339();
            append(self.db, name, data.log.len() as i64 + 1, edits, &e).await?;
            return Ok((json!({"recorded":e.decision}), prior));
        }
        if r["operation"] == "scan" {
            return Ok((data.report(name, edits)?, None));
        }
        if r["operation"] != "preview" || r["revision"] != revision {
            return Err(STALE.into());
        }
        let op: Action = serde_json::from_value(r["action"].clone())?;
        let reason = r["reason"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 1024)
            .ok_or(INVALID)?;
        let competing = op.kind == "confirm"
            && data.report(name, edits)?["anchors"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["anchor"] == op.anchor && a["competing"] == true);
        let (before, mut after) = data.change(&op, &Uuid::new_v4().to_string())?;
        if before.members != after.members && op.kind != "reverse" {
            for c in after.choices.values_mut() {
                c.evidence.clear();
            }
        }
        let event = Event {
            decision: Uuid::new_v4().to_string(),
            at: String::new(),
            actor: self.user.into(),
            purpose: self.purpose.into(),
            reason: reason.into(),
            anchor: op.anchor.clone(),
            operation: r["action"].clone(),
            before,
            after,
        };
        let invalidated = event
            .before
            .choices
            .iter()
            .filter(|(f, c)| {
                !data.active(&op.anchor, &event.after)
                    || !data.view.fields.contains(f)
                    || data.resolve(&op.anchor, &event.after, f).2 != c.evidence
            })
            .map(|(f, _)| f)
            .collect::<Vec<_>>();
        let result = json!({"competing":competing,"invalidated":invalidated,"decision":event.decision,"action":event.operation,"reason":reason,"before":data.output(&op.anchor,&event.before),"after":data.output(&op.anchor,&event.after),"expires_in":120});
        Ok((
            result,
            Some(Preview {
                name: name.into(),
                revision,
                event,
                started: std::time::Instant::now(),
                competing,
            }),
        ))
    }
}

fn prompt(label: &str) -> Result<String> {
    eprint!("{label} ");
    io::stderr().flush()?;
    let mut s = String::new();
    io::stdin().read_line(&mut s)?;
    Ok(s.trim().to_owned())
}
pub async fn cli(args: &[&str]) -> Result<bool> {
    let [purpose, name, rest @ ..] = args else {
        return Err("see onto reconcile --help".into());
    };
    let l = limits::load()?;
    limits::init(&l)?;
    let o = load(&std::fs::read_to_string("ontology.yaml")?).map_err(|_| INVALID)?;
    if !o
        .reconciliation
        .get(*name)
        .is_some_and(|v| v.reviewers.contains(&purpose.to_string()))
    {
        return Err(INVALID.into());
    }
    let db = storage::open().await?;
    let user = std::env::var("USER").unwrap_or_else(|_| "unknown".into());
    let reviewer = Review {
        o: &o,
        db: &db,
        user: &user,
        purpose,
    };
    let json = rest.contains(&"--json");
    let flags = rest.iter().copied().filter(|s| *s != "--json").collect::<Vec<_>>();
    if rest.len() > flags.len() + 1 {
        return Err("see onto reconcile --help".into());
    }
    let print = |v: &Value| -> Result<()> {
        let text = if json {
            serde_json::to_string(v)?
        } else {
            serde_json::to_string_pretty(v)?
        };
        if text.len() > l.bytes {
            return Err(LIMIT.into());
        }
        println!("{text}");
        Ok(())
    };
    let request = async |r: Value, prior: Option<Preview>| -> Result<(Value, Option<Preview>)> {
        limits::scoped(&l, async {
            limits::start(tokio::time::Instant::now() + l.timeout);
            tokio::time::timeout(l.timeout, reviewer.request(&r, prior)).await?
        })
        .await
    };
    match flags.as_slice() {
        ["--preview-json" | "--confirm-json"] if !json => {
            let mut input = String::new();
            std::io::Read::read_to_string(&mut std::io::Read::take(io::stdin(), 65537), &mut input)?;
            if input.len() > 65536 {
                return Err(LIMIT.into());
            }
            let body: Value = serde_json::from_str(&input)?;
            let (preview, prior) = request(json!({"operation":"preview","view":name,
                "action":body["action"],"revision":body["revision"],"reason":body["reason"]}), None).await?;
            if flags[0] == "--confirm-json" {
                let (receipt, _) = request(json!({"operation":"confirm","view":name,
                    "decision":preview["decision"],"acknowledge":body["acknowledge"]}), prior).await?;
                print(&receipt)?;
            } else {
                print(&preview)?;
            }
            Ok(false)
        }
        ["--history", _] | ["--history-pair", _, _, _] => {
            let history = events(&db, name)
                .await?
                .into_iter()
                .filter(|e| match flags.as_slice() {
                    [_, id] => e.after.id.as_deref() == Some(*id),
                    [_, a, s, k] => {
                        e.anchor == *a
                            && [&e.before, &e.after].iter().any(|g| {
                                g.members
                                    .values()
                                    .chain(&g.rejected)
                                    .any(|p| p.source == *s && p.key == *k)
                            })
                    }
                    _ => false,
                })
                .collect::<Vec<_>>();
            if history.len() > l.rows {
                return Err(LIMIT.into());
            }
            print(&json!({"version":1,"view":name,"history":history}))?;
            Ok(false)
        }
        [] | ["--check"] | ["--review"] => {
            let review = flags == ["--review"];
            if review && (json || !io::stdin().is_terminal()) {
                return Err("review requires a terminal".into());
            }
            let (report, _) = request(json!({"operation":"scan","view":name}), None).await?;
            if json {
                print(&report)?
            } else {
                let mut lines = vec![format!("{name} · {}", report["counts"])];
                for a in report["anchors"].as_array().unwrap() {
                    lines.push(format!(
                        "{} {} · {}  {}",
                        a["source"], a["anchor"], a["state"], a["values"]
                    ));
                    for c in a["candidates"].as_array().unwrap() {
                        lines.push(format!(
                            "  {} {} · {} via {} · anchors {}  {}",
                            c["source"], c["key"], c["state"], c["matches"], c["anchors"], c["values"]
                        ));
                    }
                    if !a["output"].is_null() {
                        lines.push(format!("  Published {}", a["output"]));
                    }
                    if let Some(last) = a["history"].as_array().and_then(|h| h.last()) {
                        lines.push(format!(
                            "  Last decision {} · members {}",
                            last["decision"], a["members"]
                        ));
                    }
                }
                for row in report["unattached"].as_array().unwrap() {
                    lines.push(format!("Unmatched {} {}", row["source"], row["key"]));
                }
                let text = lines.join("\n");
                if text.len() > l.bytes {
                    return Err(LIMIT.into());
                }
                println!("{text}");
            }
            if review {
                let anchor = prompt("Anchor key (empty cancels):")?;
                if anchor.is_empty() {
                    return Ok(false);
                }
                let kind = prompt("Decision (confirm, reject, detach, choose, reverse):")?;
                let mut action = json!({"kind":kind,"anchor":anchor});
                match kind.as_str() {
                    "confirm" => {
                        action["members"] = json!({});
                        for s in &o.reconciliation[*name].sources[1..] {
                            let k = prompt(&format!("{s} key (empty skips):"))?;
                            if !k.is_empty() {
                                action["members"][s] = json!(k)
                            }
                        }
                    }
                    "reverse" => action["key"] = json!(prompt("Latest decision ID:")?),
                    "choose" | "detach" | "reject" => {
                        action["source"] = json!(prompt("Source:")?);
                        if kind == "choose" {
                            action["field"] = json!(prompt("Field:")?)
                        }
                        if kind == "reject" {
                            action["key"] = json!(prompt("Member key:")?)
                        }
                    }
                    _ => return Err(INVALID.into()),
                }
                let ambiguous = kind == "confirm"
                    && report["anchors"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|a| a["anchor"] == anchor && a["competing"] == true);
                if ambiguous && prompt("Have you checked the competing matches? [y/N]")? != "y" {
                    return Ok(false);
                }
                let (preview,prior)=request(json!({"view":name,"operation":"preview","revision":report["revision"],"action":action,"reason":prompt("Reason:")?}),None).await?;
                print(&preview)?;
                if prompt("Confirm this decision including any competing matches? [y/N]")? == "y" {
                    print(
                        &request(
                            json!({"view":name,"operation":"confirm","decision":preview["decision"],"acknowledge":ambiguous}),
                            prior,
                        )
                        .await?
                        .0,
                    )?;
                }
            }
            Ok(flags == ["--check"]
                && [
                    "needs_review",
                    "unmatched",
                    "unattached",
                    "ambiguous",
                    "proposed",
                    "unresolved",
                ]
                .iter()
                .any(|k| report["counts"][k].as_u64().unwrap_or(0) > 0))
        }
        _ => Err("see onto reconcile --help".into()),
    }
}
