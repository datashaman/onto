//! One bounded, read-only collection per alias. Only validated batches are reusable.
use super::*;
use datafusion::execution::memory_pool::{GreedyMemoryPool, MemoryConsumer, MemoryPool, MemoryReservation};
use std::{
    collections::{BTreeSet, HashSet},
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use transport::Endpoint;
use typed::{Cell, MAX_CELLS, Table};
mod transport;

#[derive(Deserialize, PartialEq, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    auth: String,
    #[serde(default, deserialize_with = "security::required_if_present")]
    items: Option<String>,
    #[serde(default, deserialize_with = "security::required_if_present")]
    cursor: Option<Cursor>,
    #[serde(default, deserialize_with = "security::required_if_present")]
    next: Option<Next>,
    #[serde(default, deserialize_with = "security::required_if_present")]
    offset: Option<Offset>,
    #[serde(default)]
    cache_seconds: u64,
}

#[derive(Deserialize, PartialEq, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    param: String,
    next: String,
}
#[derive(Deserialize, PartialEq, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Next {
    param: String,
    field: String,
}
#[derive(Deserialize, PartialEq, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Offset {
    param: String,
    limit: String,
    size: usize,
}

impl Config {
    fn check(&self) -> Result<()> {
        let modes = [self.cursor.is_some(), self.next.is_some(), self.offset.is_some()];
        let continuation = |param: &str, field: &str| {
            plain(param) && plain(field) && self.items.as_deref().is_some_and(|k| k != field)
        };
        if !matches!(self.auth.as_str(), "none" | "bearer" | "api_key")
            || self.cache_seconds > 300
            || self.items.as_deref().is_some_and(|v| !plain(v))
            || modes.into_iter().filter(|x| *x).count() > 1
            || self.cursor.as_ref().is_some_and(|p| !continuation(&p.param, &p.next))
            || self.next.as_ref().is_some_and(|p| !continuation(&p.param, &p.field))
            || self.offset.as_ref().is_some_and(|o| {
                !plain(&o.param) || !plain(&o.limit) || o.limit == o.param || !(1..=1000).contains(&o.size)
            })
        {
            return Err("invalid HTTP authentication, collection, pagination or cache settings".into());
        }
        Ok(())
    }
}

type Batches = BTreeMap<String, RecordBatch>;
struct Cache {
    until: Instant,
    identity: String,
    batches: Batches,
    _memory: MemoryReservation,
}
#[derive(Default)]
struct State {
    wait: Option<(Instant, u64)>,
    cache: Option<Cache>,
}

pub struct Remote {
    alias: String,
    state: Mutex<State>,
    memory: Arc<dyn MemoryPool>,
}

pub fn validate(o: &mut Ontology) -> Result<()> {
    if !o
        .objects
        .values()
        .any(|ob| ob.http.is_some() || ob.source.as_deref().is_some_and(|s| s.starts_with("rest:")))
    {
        return Ok(());
    }
    let mut remotes = BTreeMap::new();
    let memory: Arc<dyn MemoryPool> = RUNTIME
        .get()
        .map(|r| r.memory_pool.clone())
        .unwrap_or_else(|| Arc::new(GreedyMemoryPool::new(32 << 20)));
    for ob in o.objects.values_mut() {
        let src = ob.source.as_deref().unwrap_or_default();
        if !src.starts_with("rest:") && ob.http.is_none() {
            continue;
        }
        let alias = src
            .strip_prefix("rest://")
            .filter(|a| postgres::valid_alias(a))
            .ok_or("expected rest://alias")?
            .to_ascii_uppercase();
        let config = ob.http.as_ref().ok_or("REST sources require http settings")?;
        config.check()?;
        let (first, remote) = remotes.entry(alias.clone()).or_insert_with(|| {
            (
                config,
                Arc::new(Remote {
                    alias,
                    state: Mutex::default(),
                    memory: memory.clone(),
                }),
            )
        });
        if *first != config {
            return Err("conflicting HTTP settings for one alias".into());
        }
        ob.remote = Some(remote.clone());
    }
    Ok(())
}

fn table(rows: Vec<Value>, fields: Option<&HashSet<&str>>) -> Result<Table> {
    let mut names = BTreeSet::new();
    for row in &rows {
        for k in row.as_object().ok_or("expected JSON object")?.keys() {
            if fields.is_some_and(|f| !f.contains(k.as_str())) {
                continue;
            }
            if !plain(k) {
                eprintln!("Skipped unsupported HTTP field name");
                continue;
            }
            names.insert(k.as_str());
            if names.len() * rows.len() > MAX_CELLS {
                return Err("too many HTTP cells".into());
            }
        }
    }
    serve::limits::reserve(names.len() * rows.len() * 64)?;
    let columns: BTreeMap<_, _> = names.into_iter().enumerate().map(|(i, k)| (k.to_owned(), i)).collect();
    let rows = rows
        .into_iter()
        .map(|mut row| {
            columns
                .keys()
                .map(|k| match row.get_mut(k).map(Value::take).unwrap_or_default() {
                    Value::Null => Cell::Blank,
                    Value::Bool(b) => Cell::Literal(DataType::Boolean, b.to_string()),
                    Value::String(s) => Cell::Literal(DataType::Utf8, s),
                    Value::Number(n) => Cell::number(n.as_f64().unwrap_or(f64::NAN)),
                    _ => Cell::Invalid("nested value"),
                })
                .collect()
        })
        .collect();
    Ok(Table { columns, rows })
}

#[derive(Default)]
pub struct Budget {
    requests: usize,
    bytes: usize,
    rows: usize,
}
const DEADLINE: Duration = Duration::from_secs(15);

impl Remote {
    async fn collection(
        self: &Arc<Self>,
        group: &[(&str, &Object)],
        budget: &mut Budget,
        force: bool,
        doctor: bool,
    ) -> Result<Batches> {
        let c = group[0].1.http.as_ref().unwrap();
        let mut state = self.state.lock().await;
        if force {
            state.cache = None;
        }
        let endpoint = Endpoint::load(&self.alias, &c.auth).await?;
        if let Some(cache) = &state.cache
            && cache.until > Instant::now()
            && cache.identity == endpoint.identity
        {
            return Ok(cache.batches.clone());
        }
        state.cache = None;
        if let Some((since, delay)) = state.wait {
            let left = delay.saturating_sub(since.elapsed().as_secs());
            if left > 0 {
                return Err(format!("HTTP 429, retry in {left} seconds").into());
            }
        }
        let start = (budget.requests, budget.bytes);
        let rows = endpoint.fetch(c, budget, &mut state).await?;
        let count = rows.len();
        let fields = group
            .iter()
            .flat_map(|(_, ob)| ob.properties.keys().map(String::as_str))
            .collect();
        let table = table(rows, Some(&fields))?;
        let mut batches = BTreeMap::new();
        for &(name, ob) in group {
            let batch = if count == 0 {
                RecordBatch::new_empty(typed::schema(ob)?)
            } else {
                table.batch(ob).map_err(|e| format!("{name}: {e}"))?
            };
            batches.insert(name.to_owned(), batch);
        }
        if doctor {
            println!(
                "PASS {}: {} requests, {} bytes, {count} records",
                self.alias,
                budget.requests - start.0,
                budget.bytes - start.1
            );
        }
        if !force && c.cache_seconds > 0 {
            let size = batches.values().map(RecordBatch::get_array_memory_size).sum();
            let memory = MemoryConsumer::new("HTTP collections").register(&self.memory);
            if memory.try_grow(size).is_ok() {
                let until = Instant::now() + Duration::from_secs(c.cache_seconds);
                state.cache = Some(Cache {
                    until,
                    identity: endpoint.identity,
                    batches: batches.clone(),
                    _memory: memory,
                });
                let weak = Arc::downgrade(self);
                tokio::spawn(async move {
                    tokio::time::sleep_until(until.into()).await;
                    if let Some(remote) = weak.upgrade() {
                        let mut state = remote.state.lock().await;
                        if state.cache.as_ref().is_some_and(|v| v.until == until) {
                            state.cache = None;
                        }
                    }
                });
            }
        }
        Ok(batches)
    }
}

pub async fn metadata(ob: &Object, budget: &mut Budget) -> Result<Table> {
    let remote = ob.remote.as_ref().ok_or("missing binding")?;
    let c = ob.http.as_ref().unwrap();
    let mut state = remote.state.lock().await;
    let endpoint = Endpoint::load(&remote.alias, &c.auth).await?;
    let rows = tokio::time::timeout(DEADLINE, endpoint.fetch(c, budget, &mut state)).await??;
    table(rows, None)
}

pub async fn selected(o: &Ontology, doctor: bool, selected: Option<&[String]>, isolate: bool) -> Result<Batches> {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for (name, ob) in &o.objects {
        if selected.is_none_or(|names|names.contains(name)) && let Some(remote) = &ob.remote {
            groups.entry(&remote.alias).or_default().push((name.as_str(), ob));
        }
    }
    let mut budget = Budget::default();
    let mut out = Batches::new();
    tokio::time::timeout(DEADLINE, async {
        for (alias, group) in groups {
            let remote = group[0].1.remote.as_ref().unwrap();
            let fresh=doctor || group.iter().any(|(n,_)|o.reconciliation.values().any(|v|v.sources.iter().any(|s|s==n)));
            match remote.collection(&group,&mut budget,fresh,doctor).await{
                Ok(batch)=>out.extend(batch),
                Err(_) if isolate=>continue,
                Err(e)=>return Err(format!("{alias}: {e}").into()),
            }
        }
        Ok(out)
    })
    .await
    .map_err(|_| "HTTP deadline exceeded")?
}

// Action validation invalidates the whole alias and checks the selected object against a fresh response.
pub async fn fresh(ob: &Object) -> Result<RecordBatch> {
    let remote = ob.remote.as_ref().ok_or("missing REST binding")?;
    let mut batches = tokio::time::timeout(
        DEADLINE,
        remote.collection(&[("", ob)], &mut Budget::default(), true, false),
    )
    .await
    .map_err(|_| "HTTP deadline exceeded")??;
    batches.remove("").ok_or_else(|| "missing HTTP batch".into())
}

pub async fn discover(input: &str, mut args: &[&str]) -> Result<BTreeMap<String, discover::Dataset>> {
    let url = transport::endpoint(input)?;
    let mut name = url.path().trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let mut alias = "";
    let mut opts = json!({"auth":"bearer"});
    let mut seen = HashSet::new();
    while let [flag, rest @ ..] = args
        && flag.starts_with("--")
    {
        if !seen.insert(flag) {
            return Err("duplicate HTTP option".into());
        }
        match (*flag, rest) {
            ("--alias", [v, tail @ ..]) => {
                alias = v;
                args = tail;
            }
            ("--object", [v, tail @ ..]) => {
                name = v;
                args = tail;
            }
            ("--auth" | "--items", [v, tail @ ..]) => {
                opts[&flag[2..]] = json!(v);
                args = tail;
            }
            ("--offset", [param, limit, size, tail @ ..]) => {
                opts["offset"] =
                    json!({"param":param,"limit":limit,"size":size.parse::<usize>().map_err(|_|"invalid page size")?});
                args = tail;
            }
            ("--cursor", [param, next, tail @ ..]) => {
                opts["cursor"] = json!({"param":param,"next":next});
                args = tail;
            }
            ("--next", [field, param, tail @ ..]) => {
                opts["next"] = json!({"param":param,"field":field});
                args = tail;
            }
            _ => return Err("invalid HTTP discovery options".into()),
        }
    }
    if !plain(name) || !postgres::valid_alias(alias) {
        return Err("supply --alias NAME and a plain --object NAME".into());
    }
    let key = match args {
        [] => None,
        [pair] => Some(
            pair.split_once('=')
                .filter(|(o, k)| *o == name && plain(k))
                .ok_or("expected Object=key")?
                .1,
        ),
        _ => return Err("expected one Object=key".into()),
    };
    let config: Config = serde_json::from_value(opts.clone())?;
    config.check()?;
    let endpoint = Endpoint::load(&alias.to_ascii_uppercase(), &config.auth).await?;
    if endpoint.url != url {
        return Err("endpoint does not match alias HTTP_URL".into());
    }
    let mut budget = Budget::default();
    tokio::time::timeout(DEADLINE, async {
        let rows = endpoint.fetch(&config, &mut budget, &mut State::default()).await?;
        println!(
            "{name}: {} requests, {} bytes, {} records",
            budget.requests, budget.bytes, budget.rows
        );
        let mut data = table(rows, None)?.inspect(name, format!("rest://{alias}"), key)?;
        data.http = Some(opts);
        Ok(BTreeMap::from([(name.into(), data)]))
    })
    .await
    .map_err(|_| "HTTP deadline exceeded")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_collection() {
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rest.py");
        assert!(
            std::process::Command::new("python3")
                .arg("-B")
                .arg(script)
                .arg(std::env::current_exe().unwrap())
                .status()
                .unwrap()
                .success()
        );
    }

    // Re-enter the normal CLI in an isolated child with the test-only TLS binding.
    #[tokio::test]
    #[ignore = "launched by tests/rest.py"]
    async fn fixture_cli() -> Result<()> {
        crate::cli(serde_json::from_str(&std::env::var("ONTO_TEST_ARGS")?)?).await
    }
}
