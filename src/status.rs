//! Only an explicit operator refresh reads sources. Consumers age the saved observations locally.
use super::*;
use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;
use serve::limits;
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
};
use tokio::time::Instant;

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub field: String,
    #[serde(deserialize_with = "duration")]
    max_age: TimeDelta,
    #[serde(deserialize_with = "duration")]
    check_every: TimeDelta,
}

pub fn duration<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<TimeDelta, D::Error> {
    let s = String::deserialize(d)?;
    let parse = || {
        let (unit, n) = s.as_bytes().split_last()?;
        let scale = match unit {
            b's' => 1,
            b'm' => 60,
            b'h' => 3600,
            b'd' => 86400,
            _ => return None,
        };
        if !n.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let seconds = std::str::from_utf8(n)
            .ok()?
            .parse::<i64>()
            .ok()?
            .checked_mul(scale)?;
        let delta = TimeDelta::try_seconds(seconds)?;
        Utc::now().checked_add_signed(delta)?;
        (seconds > 0).then_some(delta)
    };
    parse()
        .ok_or_else(|| serde::de::Error::custom("expected a positive duration such as 15m or 2h"))
}

pub fn validate(o: &Ontology) -> Result<()> {
    for names in o
        .purposes
        .values()
        .filter_map(|p| p.require_quality.as_ref())
    {
        if names.is_empty()
            || names.iter().any(|n| {
                o.objects
                    .get(n)
                    .and_then(|ob| ob.quality.as_ref())
                    .is_none()
            })
        {
            return Err("require_quality needs local sources with quality checks".into());
        }
    }
    for (n, ob) in &o.objects {
        if let Some(q) = &ob.quality {
            q.dependencies(o, n)?;
        }
        let Some(rule) = &ob.freshness else { continue };
        if o.security.is_some()
            || ob.source.is_none()
            || ob
                .properties
                .get(&rule.field)
                .is_none_or(|p| p.tags.iter().any(|t| t == "identifier"))
            || o.actions
                .values()
                .any(|a| a.on == *n && a.set.contains(&rule.field))
        {
            return Err(format!(
                "{n}: freshness requires a local source property without identifier protection or actions"
            )
            .into());
        }
    }
    Ok(())
}

type Time = DateTime<Utc>;
#[derive(Default)]
pub struct Latest {
    fields: std::collections::BTreeSet<String>,
    batches: Vec<RecordBatch>,
    newest: Option<Time>,
    invalid: bool,
}
impl Latest {
    pub fn capture(&mut self, batch: &RecordBatch) -> Result<()> {
        if self.fields.is_empty() {
            return Ok(());
        }
        let schema = batch.schema();
        let indices = self
            .fields
            .iter()
            .filter_map(|f| schema.index_of(f).ok())
            .collect::<Vec<_>>();
        let projected = batch.project(&indices)?;
        limits::reserve(projected.get_array_memory_size())?;
        self.batches.push(projected);
        Ok(())
    }
    #[cfg(test)]
    pub fn newest(&self) -> Option<Time> {
        self.newest
    }
    pub fn observe(&mut self, col: &ArrayRef) -> Result<()> {
        use datafusion::arrow::datatypes::TimeUnit;
        for i in 0..col.len() {
            if col.is_null(i) {
                continue;
            }
            let value = ScalarValue::try_from_array(col, i)?;
            let t = match col.data_type() {
                DataType::Timestamp(unit, Some(_)) => {
                    let n = match value {
                        ScalarValue::TimestampSecond(Some(v), _)
                        | ScalarValue::TimestampMillisecond(Some(v), _)
                        | ScalarValue::TimestampMicrosecond(Some(v), _)
                        | ScalarValue::TimestampNanosecond(Some(v), _) => v,
                        _ => return Err("invalid timestamp".into()),
                    };
                    match unit {
                        TimeUnit::Second => Time::from_timestamp_secs(n),
                        TimeUnit::Millisecond => Time::from_timestamp_millis(n),
                        TimeUnit::Microsecond => Time::from_timestamp_micros(n),
                        TimeUnit::Nanosecond => Some(Time::from_timestamp_nanos(n)),
                    }
                }
                ty if ty.is_string() => {
                    let s = value.to_string();
                    DateTime::parse_from_rfc3339(&s)
                        .ok()
                        .filter(|_| matches!(s.as_bytes().get(10), Some(b'T' | b't')))
                        .map(|v| v.to_utc())
                }
                _ => None,
            };
            self.invalid |= t.is_none();
            self.newest = self.newest.max(t);
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize, PartialEq, Clone, Copy, Debug)]
#[serde(rename_all = "snake_case")]
enum Health {
    Reachable,
    AuthRequired,
    Forbidden,
    Unavailable,
    Incompatible,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    checked_at: Time,
    source: Health,
    expires: Option<Time>,
    invalid: bool,
    binding: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    quality: Option<quality::Evidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    input: Option<String>,
}

pub fn binding(ob: &Object) -> String {
    let path = ob.source.as_deref().unwrap();
    let mut locator = String::new();
    if let Some((scheme, rest)) = path.split_once("://") {
        let alias = rest.split('/').next().unwrap().to_ascii_uppercase();
        match scheme {
            "sheets" => {
                locator = std::env::var(format!("{alias}_SPREADSHEET_ID")).unwrap_or_default()
            }
            "rest" => locator = std::env::var(format!("{alias}_HTTP_URL")).unwrap_or_default(),
            "postgres" | "mysql" | "mariadb" => {
                if let Ok(raw) = std::env::var(format!("{alias}_DATABASE_URL"))
                    && let Ok(url) = reqwest::Url::parse(&raw)
                {
                    let socket = url
                        .query_pairs()
                        .find(|(k, _)| k == "host" || k == "socket")
                        .map(|(_, v)| v);
                    locator = format!(
                        "{:?}",
                        (
                            url.host_str(),
                            url.port(),
                            url.path(),
                            url.username(),
                            socket
                        )
                    );
                }
            }
            _ => (),
        }
    }
    temporal::hash(format!("{path}\n{locator}").as_bytes())
}

fn classify(e: &(dyn Error + Send + Sync)) -> Health {
    let msg = e.to_string();
    if msg.starts_with("HTTP 401,")
        || msg.starts_with("Google sign-in required.")
        || msg == "refresh the Google access token and restart Onto"
    {
        Health::AuthRequired
    } else if msg.starts_with("HTTP 403,") || msg == "Google Sheets viewer access forbidden" {
        Health::Forbidden
    } else {
        Health::Unavailable
    }
}

async fn probe(ob: &mut Object, table: Option<&typed::Table>, latest: &mut Latest) -> Result<bool> {
    if let Some(t) = table {
        if t.rows.is_empty() && ob.http.is_some() {
            return Ok(true);
        }
        let Ok(batch) = t.batch(ob) else {
            return Ok(false);
        };
        if let Some(rule) = &ob.freshness {
            latest.observe(batch.column_by_name(&rule.field).ok_or("missing column")?)?;
        }
        latest.capture(&batch)?;
        Ok(true)
    } else {
        drift::check_source(ob, latest).await
    }
}

type Entries = BTreeMap<String, Observation>;
// Keep file identity separate from the rule binding so refresh retains anomaly baselines.
pub async fn local_input(path: &str) -> Result<String> {
    if !path.ends_with('/') {
        let m = fs::metadata(path)?;
        if !m.is_file() {
            return Err(UNSAFE.into());
        }
        return Ok(temporal::hash(
            format!(
                "{:?}",
                (
                    m.dev(),
                    m.ino(),
                    m.len(),
                    m.mtime(),
                    m.mtime_nsec(),
                    m.ctime(),
                    m.ctime_nsec()
                )
            )
            .as_bytes(),
        ));
    }
    let mut files = part_files(&new_ctx(), path).await?;
    files.sort_unstable_by(|a, b| a.0.location.cmp(&b.0.location));
    let parts = files
        .into_iter()
        .map(|(m, _)| (m.location, m.e_tag, m.last_modified, m.size))
        .collect::<Vec<_>>();
    Ok(temporal::hash(format!("{parts:?}").as_bytes()))
}

async fn unchanged(ob: &Object, saved: Option<&Observation>) -> bool {
    let path = ob.source.as_deref().unwrap();
    Connector::of(path) != Connector::File
        || match saved.and_then(|v| v.input.as_ref()) {
            Some(old) => local_input(path).await.is_ok_and(|current| current == *old),
            None => false,
        }
}

fn quality_binding(o: &Ontology, n: &str, q: &quality::Config, key: &[u8]) -> Result<String> {
    let sources = q
        .dependencies(o, n)?
        .keys()
        .map(|k| binding(&o.objects[k]))
        .collect::<Vec<_>>();
    let key_id = if q.categories() {
        temporal::hash(key)
    } else {
        String::new()
    };
    Ok(temporal::hash(format!("{sources:?}{key_id}").as_bytes()))
}
async fn refresh(o: &mut Ontology, mut previous: Entries, key: &[u8]) -> Result<Entries> {
    let mut data = quality::Data::new();
    let mut fields = quality::Dependencies::new();
    let mut bindings = BTreeMap::new();
    for (n, ob) in &o.objects {
        if let Some(q) = &ob.quality {
            bindings.insert(n.clone(), quality_binding(o, n, q, key)?);
            for (target, columns) in q.dependencies(o, n)? {
                fields.entry(target).or_default().extend(columns);
            }
        }
    }
    let mut results = BTreeMap::new();
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, ob) in &o.objects {
        let Some(path) = &ob.source else { continue };
        let id = if sheet::matches(path) {
            sheet::source(path)?.0.to_owned()
        } else if ob.http.is_some() {
            path.to_ascii_lowercase()
        } else {
            name.clone()
        };
        groups.entry(id).or_default().push(name.clone());
    }
    let mut budget = rest::Budget::default();
    for (id, names) in groups {
        let first = &o.objects[&names[0]];
        let sheets = sheet::matches(&id);
        let http = first.http.is_some();
        let group = if sheets {
            sheet::tables(
                Path::new("."),
                names.iter().map(|n| (n.as_str(), &o.objects[n])),
            )
            .await
        } else if http {
            rest::metadata(first, &mut budget)
                .await
                .map(|t| BTreeMap::from([(id.clone(), t)]))
        } else {
            Ok(BTreeMap::new())
        };
        for n in names {
            let ob = o.objects.get_mut(&n).unwrap();
            let mut latest = Latest {
                fields: fields.remove(&n).unwrap_or_default(),
                ..Latest::default()
            };
            let path = ob.source.as_deref().unwrap();
            let track = !latest.fields.is_empty() && Connector::of(path) == Connector::File;
            let input = if track {
                local_input(path).await.ok()
            } else {
                None
            };
            let source = match &group {
                Err(e) => classify(e.as_ref()),
                Ok(tables) => {
                    let table = tables.get(if http {
                        &id
                    } else {
                        ob.source.as_ref().unwrap()
                    });
                    if sheets && table.is_none() {
                        Health::Incompatible
                    } else {
                        match probe(ob, table, &mut latest).await {
                            Ok(true) => Health::Reachable,
                            Ok(false) => Health::Incompatible,
                            Err(e) => classify(e.as_ref()),
                        }
                    }
                }
            };
            if track
                && source == Health::Reachable
                && (input.is_none()
                    || local_input(ob.source.as_deref().unwrap()).await.ok() != input)
            {
                return Err("local input changed during quality refresh".into());
            }
            let checked_at = Utc::now();
            let invalid = latest.invalid || latest.newest.is_some_and(|t| t > checked_at);
            let expires = if source == Health::Reachable && !invalid {
                latest
                    .newest
                    .zip(ob.freshness.as_ref())
                    .and_then(|(t, r)| t.checked_add_signed(r.max_age))
            } else {
                None
            };
            if source == Health::Reachable && !latest.fields.is_empty() {
                data.insert(n.clone(), latest.batches);
            }
            results.insert(
                n,
                Observation {
                    checked_at,
                    source,
                    expires,
                    invalid,
                    binding: binding(ob),
                    quality: None,
                    input,
                },
            );
        }
    }
    for (n, v) in &mut results {
        if let Some(q) = &o.objects[n].quality {
            let e = quality::Evidence::new(
                bindings.remove(n).ok_or(UNSAFE)?,
                v.checked_at,
                previous.remove(n).and_then(|v| v.quality),
            );
            v.quality = Some(q.observe(o, n, &data, key, e).await);
        }
    }
    Ok(results)
}

fn evaluate(ob: &Object, saved: Option<&Observation>, now: Time) -> Value {
    let rule = ob.freshness.as_ref();
    let entry = saved.filter(|v| v.checked_at <= now && v.binding == binding(ob));
    let monitor = match (rule, entry) {
        (None, _) => "unconfigured",
        (_, None) => "never_checked",
        (Some(r), Some(v)) if now - v.checked_at > r.check_every => "overdue",
        _ => "current",
    };
    let mut data = if rule.is_some() {
        "unknown"
    } else {
        "unconfigured"
    };
    let reason = match entry {
        None => "refresh_required",
        Some(_) if monitor == "overdue" => "check_overdue",
        Some(v) if v.source != Health::Reachable => "source_failed",
        _ if rule.is_none() => "ok",
        Some(v) if v.invalid => "invalid_timestamp",
        Some(v) => match v.expires {
            None => "no_timestamp",
            Some(end) if now > end => {
                data = "stale";
                "max_age_exceeded"
            }
            _ => {
                data = "fresh";
                "ok"
            }
        },
    };
    json!({"checked_at":entry.map(|v|v.checked_at),"source":entry.map_or(json!("unknown"),|v|json!(v.source)),
        "monitor":monitor,"data":data,"reason":reason})
}

const FILE: &str = ".onto/status.json";
const UNSAFE: &str = "invalid or unsafe status report";
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    version: u8,
    project: String,
    revision: String,
    objects: Entries,
}
fn project() -> Result<String> {
    Ok(temporal::hash(
        std::env::current_dir()?.as_os_str().as_encoded_bytes(),
    ))
}

fn directory(create: bool) -> Result<Option<File>> {
    if create
        && let Err(e) = fs::DirBuilder::new().mode(0o700).create(".onto")
        && e.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let dir = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(".onto")
    {
        Err(e) if !create && e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let meta = dir.metadata()?;
    // SAFETY: geteuid reads the process identity and takes no arguments.
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
        return Err(UNSAFE.into());
    }
    Ok(Some(dir))
}

fn private_file(path: &str) -> Result<Option<File>> {
    let f = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let m = f.metadata()?;
    // SAFETY: geteuid reads the process identity and takes no arguments.
    if !m.is_file()
        || m.nlink() != 1
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
    {
        return Err(UNSAFE.into());
    }
    Ok(Some(f))
}

fn category_key(o: &Ontology, create: bool) -> Result<Vec<u8>> {
    if !o
        .objects
        .values()
        .any(|ob| ob.quality.as_ref().is_some_and(quality::Config::categories))
    {
        return Ok(vec![]);
    }
    const PATH: &str = ".onto/quality.key";
    if directory(false)?.is_some()
        && let Some(file) = private_file(PATH)?
    {
        let mut key = vec![];
        file.take(33).read_to_end(&mut key)?;
        if key.len() != 32 {
            return Err(UNSAFE.into());
        }
        return Ok(key);
    }
    if !create {
        return Ok(vec![]);
    }
    let key = [
        uuid::Uuid::new_v4().into_bytes(),
        uuid::Uuid::new_v4().into_bytes(),
    ]
    .concat();
    let mut tmp = tempfile::NamedTempFile::new_in(".onto")?;
    tmp.write_all(&key)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(PATH)?;
    Ok(key)
}

fn read(o: &Ontology, max: usize) -> Result<Entries> {
    let Some(_dir) = directory(false)? else {
        return Ok(Entries::new());
    };
    let Some(file) = private_file(FILE)? else {
        return Ok(Entries::new());
    };
    let mut bytes = vec![];
    file.take(max as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err(UNSAFE.into());
    }
    let serve::Unique(v) = serde_json::from_slice(&bytes)?;
    let saved: Report = serde_json::from_value(v)?;
    if !matches!(saved.version, 1 | 2) {
        return Err(UNSAFE.into());
    }
    if saved.project != project()? || saved.revision != o.revision {
        return Ok(Entries::new());
    }
    if saved.objects.len() != o.objects.values().filter(|ob| ob.source.is_some()).count() {
        return Err(UNSAFE.into());
    }
    for (name, v) in &saved.objects {
        let ob = o
            .objects
            .get(name)
            .filter(|ob| ob.source.is_some())
            .ok_or(UNSAFE)?;
        if let Some(q) = &ob.quality
            && (saved.version != 2
                || !v
                    .quality
                    .as_ref()
                    .is_some_and(|e| e.valid(q, v.checked_at, v.source == Health::Reachable)))
        {
            return Err(UNSAFE.into());
        }
        if v.expires.is_some_and(|end| {
            v.source != Health::Reachable
                || v.invalid
                || ob
                    .freshness
                    .as_ref()
                    .is_none_or(|r| end - v.checked_at > r.max_age)
        }) {
            return Err(UNSAFE.into());
        }
    }
    let key = category_key(o, false)?;
    let mut entries = saved.objects;
    for (n, v) in &mut entries {
        if let Some(q) = &o.objects[n].quality {
            let expected = quality_binding(o, n, q, &key)?;
            if let Some(e) = &mut v.quality {
                e.mismatched = e.binding != expected;
            }
        }
    }
    Ok(entries)
}

async fn corrected(pool: &Store, name: &str, field: &str) -> Result<bool> {
    Ok(match pool {
        Store::Local(db) => {
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edits e,json_each(e.after) j WHERE e.object=? AND j.key=?)")
                .bind(name)
                .bind(field)
                .fetch_one(db)
                .await?
        }
        Store::Postgres(db) => {
            sqlx::query_scalar("SELECT EXISTS(SELECT FROM edits WHERE object=$1 AND after ? $2)")
                .bind(name)
                .bind(field)
                .fetch_one(db)
                .await?
        }
        _ => true,
    })
}

pub async fn gate(o: &Ontology, pool: &Store, required: &[String]) -> Result<()> {
    if matches!(pool, Store::Replay(..))
        || temporal::hash(&fs::read("ontology.yaml")?) != o.revision
    {
        return Err(UNSAFE.into());
    }
    let saved = read(o, limits::load()?.bytes)?;
    for name in required {
        let q = o.objects[name].quality.as_ref().ok_or(UNSAFE)?;
        let evidence = saved
            .get(name)
            .and_then(|v| v.quality.as_ref())
            .filter(|e| !e.mismatched);
        if quality::verdict(&q.evaluate(evidence, Utc::now(), false)) != "pass" {
            return Err(UNSAFE.into());
        }
        for (target, fields) in q.dependencies(o, name)? {
            if !unchanged(&o.objects[&target], saved.get(&target)).await {
                return Err(UNSAFE.into());
            }
            for field in fields {
                if corrected(pool, &target, &field).await? {
                    return Err(UNSAFE.into());
                }
            }
        }
    }
    Ok(())
}

pub async fn attach(o: &Ontology, pool: &Store, purpose: &str, objects: &mut Map<String, Value>) {
    if o.security.is_some()
        || !o
            .objects
            .values()
            .any(|ob| ob.freshness.is_some() || ob.quality.is_some())
    {
        return;
    }
    let saved = limits::load()
        .ok()
        .filter(|_| fs::read("ontology.yaml").is_ok_and(|yaml| temporal::hash(&yaml) == o.revision))
        .and_then(|l| read(o, l.bytes).ok())
        .unwrap_or_default();
    for (name, ob) in &o.objects {
        let Some(q) = &ob.quality else { continue };
        let Ok(deps) = q.dependencies(o, name) else {
            continue;
        };
        let mut visible = true;
        let mut current = true;
        for (target, fields) in deps {
            for f in fields {
                if o.purposes[purpose].filters.contains_key(&target)
                    || objects
                        .get(&target)
                        .is_none_or(|info| info["fields"][&f] != "readable")
                    || corrected(pool, &target, &f).await.unwrap_or(true)
                {
                    visible = false;
                    break;
                }
            }
            if !visible {
                break;
            }
            current &= unchanged(&o.objects[&target], saved.get(&target)).await;
        }
        if visible && let Some(info) = objects.get_mut(name) {
            let entry = saved.get(name).filter(|_| current).and_then(|v| {
                v.quality
                    .as_ref()
                    .filter(|e| !e.mismatched)
                    .map(|e| (v.checked_at, e))
            });
            let row = q.evaluate(entry.map(|(_, e)| e), Utc::now(), false);
            info["quality"] =
                json!({"checked_at":entry.map(|(t,_)|t),"state":quality::verdict(&row)});
        }
    }
    for (name, info) in objects {
        let ob = &o.objects[name];
        let Some(r) = &ob.freshness else { continue };
        if info["fields"][&ob.key] != "readable"
            || info["fields"][&r.field] != "readable"
            || o.purposes[purpose].filters.contains_key(name)
            || corrected(pool, name, &r.field).await.unwrap_or(true)
            || corrected(pool, name, &ob.key).await.unwrap_or(true)
        {
            continue;
        }
        let mut row = evaluate(ob, saved.get(name), Utc::now());
        row.as_object_mut().unwrap().remove("reason");
        if row["source"] != "reachable" && row["source"] != "unknown" {
            row["source"] = json!("unavailable")
        }
        info["status"] = row;
    }
}

const USAGE: &str = "usage: onto status [--refresh] [--json] [--check]\n       onto status --promote OBJECT --observation ID [--json]\nFreshness measures the newest update anywhere in the source. It does not guarantee every row is current.";
pub async fn run(args: &[&str]) -> Result<bool> {
    let (mut live, mut json_out, mut check) = (false, false, false);
    let (mut promote, mut observation) = (None, None);
    let mut args = args.iter().copied();
    while let Some(arg) = args.next() {
        match arg {
            "--promote" if promote.is_none() => promote = Some(args.next().ok_or(USAGE)?),
            "--observation" if observation.is_none() => {
                observation = Some(args.next().ok_or(USAGE)?)
            }
            "--refresh" if !live => live = true,
            "--json" if !json_out => json_out = true,
            "--check" if !check => check = true,
            _ => return Err(USAGE.into()),
        }
    }
    if promote.is_some() != observation.is_some() || promote.is_some() && (live || check) {
        return Err(USAGE.into());
    }
    if let Some(dir) = std::env::var_os("ONTO_DIR") {
        std::env::set_current_dir(dir).map_err(|_| "cannot open ONTO_DIR")?
    }
    let yaml = fs::read_to_string("ontology.yaml").map_err(|_| "cannot read ontology.yaml")?;
    let mut o = load(&yaml).map_err(
        |_| "invalid ontology.yaml, check freshness and quality rules and run onto doctor",
    )?;
    let count = o.objects.values().filter(|ob| ob.source.is_some()).count();
    if o.objects.values().any(|ob| ob.materialize.is_some()) {
        if promote.is_some() { return Err(USAGE.into()); }
        return materialize::status(&o, json_out, check).await;
    }
    if count == 0 || o.security.is_some() {
        return Err("status requires local sources".into());
    }
    let limits = limits::load()?;
    if count > limits.rows {
        return Err("too many sources".into());
    }
    let mut lock = None;
    let quality_enabled = o.objects.values().any(|ob| ob.quality.is_some());
    let version = if quality_enabled { 2 } else { 1 };
    if live || promote.is_some() {
        let dir = directory(true).map_err(|_| UNSAFE)?.ok_or(UNSAFE)?;
        dir.try_lock()
            .map_err(|_| "cannot lock project, another refresh may be running")?;
        private_file(FILE).map_err(|_| UNSAFE)?;
        lock = Some(dir);
    }
    let mut entries = if live {
        let old = if quality_enabled {
            read(&o, limits.bytes).map_err(|_| {
                "invalid status state, recover or move the damaged report aside before rebaselining"
            })?
        } else {
            Entries::new()
        };
        let key = category_key(&o, true).map_err(|_| UNSAFE)?;
        if o.objects.values().any(|ob| {
            ob.source
                .as_deref()
                .is_some_and(|s| s.starts_with("sheets:"))
        }) {
            auth::unattended()?;
        }
        limits::init(&limits)?;
        limits::scoped(&limits, async {
            let deadline = Instant::now() + limits.timeout;
            limits::start(deadline);
            let result = tokio::time::timeout_at(deadline, refresh(&mut o, old, &key))
                .await
                .map_err(|_| "status refresh timed out")??;
            if limits::finish().is_some() || Instant::now() > deadline {
                return Err("incomplete status refresh".into());
            }
            Result::Ok(result)
        })
        .await?
    } else {
        read(&o, limits.bytes).map_err(|_| UNSAFE)?
    };
    let now = Utc::now();
    let mut rows = vec![];
    let mut unhealthy = false;
    let mut promoted = false;
    for (name, ob) in &o.objects {
        if ob.source.is_none() {
            continue;
        }
        let mut row = evaluate(ob, entries.get(name), now);
        unhealthy |= row["reason"] != "ok";
        if let Some(q) = &ob.quality {
            let fresh = matches!(row["data"].as_str(), Some("fresh" | "unconfigured"))
                && row["source"] == "reachable";
            let mut evidence = entries
                .get_mut(name)
                .and_then(|v| v.quality.as_mut())
                .filter(|e| !e.mismatched);
            let mut result = q.evaluate(evidence.as_deref(), now, fresh);
            if promote == Some(name.as_str())
                && result["promotion_id"].as_str() == observation
                && let Some(e) = evidence.as_mut()
            {
                e.promote();
                promoted = true;
                result = q.evaluate(Some(e), now, fresh);
            }
            unhealthy |= matches!(quality::verdict(&result), "fail" | "unknown");
            row["quality"] = result;
        }
        row["object"] = json!(name);
        rows.push(row);
    }
    if promote.is_some() && !promoted {
        return Err("observation changed or ineligible, review onto status again".into());
    }
    let report = json!({"version":version,"evaluated_at":now,"objects":rows});
    let encoded = serde_json::to_string(&report)?;
    if encoded.len() > limits.bytes {
        return Err("status exceeds output limit".into());
    }
    if let Some(dir) = lock {
        let state = Report {
            version,
            project: project()?,
            revision: o.revision,
            objects: entries,
        };
        let bytes = serde_json::to_vec(&state)?;
        if bytes.len() > limits.bytes {
            return Err("status exceeds storage limit".into());
        }
        let mut tmp = tempfile::NamedTempFile::new_in(".onto").map_err(|_| UNSAFE)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        let m = dir.metadata()?;
        let current = fs::symlink_metadata(".onto")?;
        if (m.dev(), m.ino()) != (current.dev(), current.ino())
            || fs::read("ontology.yaml").ok().as_deref() != Some(yaml.as_bytes())
        {
            return Err("project changed during refresh".into());
        }
        private_file(FILE).map_err(|_| UNSAFE)?;
        tmp.persist(FILE).map_err(|_| "cannot publish status")?;
    }
    if json_out {
        println!("{encoded}")
    } else {
        println!("Object\tLast check (UTC)\tSource\tData\tMonitor");
        for row in rows {
            let text = |k: &str| row[k].as_str().unwrap_or("Never checked");
            println!(
                "{}\t{}\t{}{}\t{}\t{}",
                text("object"),
                text("checked_at"),
                text("source"),
                if text("monitor") == "overdue" {
                    " (historical)"
                } else {
                    ""
                },
                text("data"),
                text("monitor")
            );
            if let Some(q) = row.get("quality") {
                quality::print(text("object"), q)
            }
            match text("reason") {
                "max_age_exceeded" => {
                    let rule = o.objects[text("object")].freshness.as_ref().unwrap();
                    println!(
                        "  Newest {} exceeds the {} second limit. Check the upstream job.",
                        rule.field,
                        rule.max_age.num_seconds()
                    );
                }
                "refresh_required" | "check_overdue" => {
                    println!("  Run onto status --refresh and check the schedule.")
                }
                "invalid_timestamp" => println!("  Check for malformed or future timestamps."),
                "no_timestamp" => println!("  No source timestamps found."),
                "source_failed" => println!("  Check source access and the declared schema."),
                _ => (),
            }
        }
    }
    Ok(check && unhealthy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_without_another_read() -> Result<()> {
        let ob: Object = serde_norway::from_str(
            "source: feed.csv\nkey: id\nproperties: {id: {}, at: {}}\nfreshness: {field: at, max_age: 1h, check_every: 15m}",
        )?;
        let t: Time = "2026-12-23T10:00:00Z".parse()?;
        let v = Observation {
            checked_at: t,
            source: Health::Reachable,
            expires: Some(t + TimeDelta::minutes(5)),
            invalid: false,
            binding: binding(&ob),
            quality: None,
            input: None,
        };
        let at = |seconds| evaluate(&ob, Some(&v), t + TimeDelta::seconds(seconds));
        assert_eq!(at(-1)["source"], "unknown");
        assert_eq!(at(300)["data"], "fresh");
        assert_eq!(at(301)["data"], "stale");
        assert_eq!(at(900)["monitor"], "current");
        assert_eq!(at(901)["monitor"], "overdue");
        assert_eq!(at(901)["data"], "unknown");
        Ok(())
    }

    #[test]
    fn timestamp_offsets_and_native_zones() -> Result<()> {
        use datafusion::arrow::array::TimestampSecondArray;
        let mut latest = Latest::default();
        latest.observe(
            &(Arc::new(StringArray::from(vec![
                "2026-12-23T08:00:00Z",
                "2026-12-23T11:00:00+02:00",
            ])) as ArrayRef),
        )?;
        assert_eq!(latest.newest, Some("2026-12-23T09:00:00Z".parse()?));
        latest.observe(
            &(Arc::new(
                TimestampSecondArray::from(vec![latest.newest.unwrap().timestamp() + 1])
                    .with_timezone("UTC"),
            ) as ArrayRef),
        )?;
        assert_eq!(latest.newest, Some("2026-12-23T09:00:01Z".parse()?));
        assert!(!latest.invalid);
        latest.observe(&(Arc::new(TimestampSecondArray::from(vec![1])) as ArrayRef))?;
        assert!(latest.invalid);
        Ok(())
    }
}
