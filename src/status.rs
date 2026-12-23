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

fn duration<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<TimeDelta, D::Error> {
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
    for (n, ob) in &o.objects {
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
    newest: Option<Time>,
    invalid: bool,
}
impl Latest {
    #[cfg(test)]
    pub fn newest(&self) -> Option<Time> { self.newest }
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
}

fn binding(ob: &Object) -> String {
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
        Ok(true)
    } else {
        drift::check_source(ob, latest).await
    }
}

type Entries = BTreeMap<String, Observation>;
async fn refresh(o: &mut Ontology) -> Result<Entries> {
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
            let mut latest = Latest::default();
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
            results.insert(
                n,
                Observation {
                    checked_at,
                    source,
                    expires,
                    invalid,
                    binding: binding(ob),
                },
            );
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

fn report_file() -> Result<Option<File>> {
    let f = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(FILE)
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

fn read(o: &Ontology, max: usize) -> Result<Entries> {
    let Some(_dir) = directory(false)? else {
        return Ok(Entries::new());
    };
    let Some(file) = report_file()? else {
        return Ok(Entries::new());
    };
    let mut bytes = vec![];
    file.take(max as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err(UNSAFE.into());
    }
    let serve::Unique(v) = serde_json::from_slice(&bytes)?;
    let saved: Report = serde_json::from_value(v)?;
    if saved.version != 1 {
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
    Ok(saved.objects)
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

pub async fn attach(o: &Ontology, pool: &Store, purpose: &str, objects: &mut Map<String, Value>) {
    if o.security.is_some() || !o.objects.values().any(|ob| ob.freshness.is_some()) {
        return;
    }
    let saved = limits::load()
        .ok()
        .filter(|_| fs::read("ontology.yaml").is_ok_and(|yaml| temporal::hash(&yaml) == o.revision))
        .and_then(|l| read(o, l.bytes).ok())
        .unwrap_or_default();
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

const USAGE: &str = "usage: onto status [--refresh] [--json] [--check]\nFreshness measures the newest update anywhere in the source. It does not guarantee every row is current.";
pub async fn run(args: &[&str]) -> Result<bool> {
    if args == ["--help"] {
        println!("{USAGE}");
        return Ok(false);
    }
    let (mut live, mut json_out, mut check) = (false, false, false);
    for arg in args {
        match *arg {
            "--refresh" if !live => live = true,
            "--json" if !json_out => json_out = true,
            "--check" if !check => check = true,
            _ => return Err(USAGE.into()),
        }
    }
    if let Some(dir) = std::env::var_os("ONTO_DIR") {
        std::env::set_current_dir(dir).map_err(|_| "cannot open ONTO_DIR")?
    }
    let yaml = fs::read_to_string("ontology.yaml").map_err(|_| "cannot read ontology.yaml")?;
    let mut o = load(&yaml)
        .map_err(|_| "invalid ontology.yaml, check freshness rules and run onto doctor")?;
    let count = o.objects.values().filter(|ob| ob.source.is_some()).count();
    if count == 0 || o.security.is_some() {
        return Err("status requires local sources".into());
    }
    let limits = limits::load()?;
    if count > limits.rows {
        return Err("too many sources".into());
    }
    let mut lock = None;
    let entries = if live {
        let dir = directory(true).map_err(|_| UNSAFE)?.ok_or(UNSAFE)?;
        dir.try_lock()
            .map_err(|_| "cannot lock project, another refresh may be running")?;
        report_file().map_err(|_| UNSAFE)?;
        lock = Some(dir);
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
            let result = tokio::time::timeout_at(deadline, refresh(&mut o))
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
    for (name, ob) in &o.objects {
        if ob.source.is_none() {
            continue;
        }
        let mut row = evaluate(ob, entries.get(name), now);
        unhealthy |= row["reason"] != "ok";
        row["object"] = json!(name);
        rows.push(row);
    }
    let report = json!({"version":1,"evaluated_at":now,"objects":rows});
    let encoded = serde_json::to_string(&report)?;
    if encoded.len() > limits.bytes {
        return Err("status exceeds output limit".into());
    }
    if let Some(dir) = lock {
        let state = Report {
            version: 1,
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
        report_file().map_err(|_| UNSAFE)?;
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
