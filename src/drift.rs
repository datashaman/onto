//! Operator-only source contracts. Never use a baseline as a connection target.
use super::*;
use serde::Serialize;
use serve::{Unique, limits};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, IsTerminal, Read},
    path::Path,
};
use tokio::time::Instant;

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct FieldInfo {
    kind: String,
    nullable: Option<bool>,
    published: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    binding: String,
    key: String,
    inferred: bool,
    sparse: bool,
    columns: BTreeMap<String, FieldInfo>,
    #[serde(skip)]
    empty: BTreeSet<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SchemaFile {
    version: u8,
    objects: BTreeMap<String, Source>,
}

fn baseline(path: &Path, max: usize) -> Result<(SchemaFile, String)> {
    if !path.symlink_metadata()?.is_file() {
        return Err("expected regular file".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(max as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err("baseline too large".into());
    }
    let Unique(v) = serde_json::from_slice(&bytes)?;
    let s: SchemaFile = serde_json::from_value(v)?;
    if s.version != 1
        || s.objects.is_empty()
        || s.objects.iter().any(|(name, t)| {
            !plain(name)
                || t.binding.len() != 64
                || !t.binding.bytes().all(|b| b.is_ascii_hexdigit())
                || !t
                    .columns
                    .get(&t.key)
                    .is_some_and(|c| c.published && c.kind != "unknown")
                || t.columns.iter().any(|(n, c)| {
                    !plain(n)
                        || !matches!(
                            c.kind.as_str(),
                            "text" | "integer" | "real" | "boolean" | "unknown" | "date" | "unsigned"
                        ) && !c.kind.strip_prefix("decimal:").is_some_and(|d| {
                            d.split_once(',')
                                .is_some_and(|(p, s)| p.parse::<u8>().is_ok() && s.parse::<i8>().is_ok())
                        })
                })
        })
    {
        return Err("invalid baseline".into());
    }
    Ok((s, temporal::hash(&bytes)))
}

fn kind(t: &DataType) -> String {
    match t {
        DataType::Decimal128(p, s) => format!("decimal:{p},{s}"),
        DataType::Date32 | DataType::Date64 => "date".into(),
        _ if t.is_string() => "text".into(),
        _ if t.is_signed_integer() => "integer".into(),
        _ if t.is_integer() => "unsigned".into(),
        _ if t.is_floating() => "real".into(),
        DataType::Boolean => "boolean".into(),
        _ => "unknown".into(),
    }
}

async fn inspect(
    ob: &mut Object,
    tables: &BTreeMap<String, typed::Table>,
    previous: Option<&Source>,
    mut latest: Option<&mut status::Latest>,
) -> Result<(Source, bool)> {
    let path = ob.source.as_deref().unwrap();
    let db = relational::matches(path) || path.starts_with("postgres:");
    let sparse = ob.json() || ob.http.is_some();
    let inferred = sparse || sheet::matches(path) || path.ends_with(".csv");
    let mut data = discover::Dataset::default();
    let valid;
    let mut empty = BTreeSet::new();
    if sheet::matches(path) || ob.http.is_some() {
        let t = tables.get(path);
        valid = t
            .as_ref()
            .is_some_and(|t| t.columns.get(&ob.key).is_some_and(|&i| t.unique(i)));
        if let Some(t) = t {
            for (n, &i) in &t.columns {
                data.fields.insert(n.clone(), t.infer(i).unwrap_or(DataType::Null));
            }
        }
    } else {
        if db {
            data = if relational::matches(path) {
                relational::metadata(path).await?
            } else {
                postgres::metadata(path).await?
            }
            .unwrap_or_default();
        }
        if db && (data.key != ob.key || !data.fields.contains_key(&ob.key)) {
            valid = false
        } else {
            let ctx = new_ctx();
            if db {
                // Inspect remaining fields even when the configured projection no longer opens.
                ob.discovery_scan = true;
                ob.properties.retain(|n, _| data.fields.contains_key(n));
            }
            // Check new candidate columns for non-null evidence without publishing them.
            let mut candidates = vec![];
            if db
                && let Some(prev) = previous
                && prev
                    .columns
                    .iter()
                    .any(|(f, c)| c.published && !data.fields.contains_key(f))
            {
                for f in data
                    .fields
                    .keys()
                    .filter(|f| plain(f) && !prev.columns.contains_key(*f))
                {
                    if !ob.properties.contains_key(f) {
                        candidates.push(f);
                        ob.properties.insert(
                            f.clone(),
                            Property {
                                tags: vec![],
                                r#type: None,
                            },
                        );
                    }
                }
            }
            ob.register(&ctx, false, &[]).await?;
            for f in candidates {
                ob.properties.remove(f);
            }
            let df = ctx.table("src").await?;
            if !db {
                for f in df.schema().fields() {
                    if !plain(f.name()) {
                        return Err("unsupported column".into());
                    }
                    if !inferred {
                        data.nullable.insert(f.name().clone(), f.is_nullable());
                    }
                    data.fields.insert(f.name().clone(), f.data_type().clone());
                }
            }
            let mut observed = BTreeSet::new();
            let mut seen = BTreeSet::new();
            let mut ok = data.fields.contains_key(&ob.key);
            let mut stream = df.execute_stream().await?;
            while let Some(batch) = stream.try_next().await? {
                {
                    for (field, col) in batch.schema().fields().iter().zip(batch.columns()) {
                        if col.null_count() < col.len() {
                            observed.insert(field.name().clone());
                        }
                    }
                }
                if let (Some(scan), Some(rule)) = (latest.as_deref_mut(), &ob.freshness)
                    && let Some(col) = batch.column_by_name(&rule.field) {
                    scan.observe(col)?;
                }
                if let Some(scan) = latest.as_deref_mut() { scan.capture(&batch)?; }
                if let Some(col) = batch.column_by_name(&ob.key) {
                    for i in 0..col.len() {
                        let k = ScalarValue::try_from_array(col, i)?.to_string();
                        limits::reserve(k.len() + 64)?;
                        ok &= !col.is_null(i) && !k.trim().is_empty() && seen.insert(k);
                    }
                }
            }
            if db {
                empty.extend(data.fields.keys().filter(|f| !observed.contains(*f)).cloned());
            } else {
                for (field, ty) in &mut data.fields {
                    if !observed.contains(field) {
                        *ty = DataType::Null
                    }
                }
            }
            valid = ok;
        }
    }
    if data.fields.keys().any(|n| !plain(n)) {
        return Err("unsupported column name".into());
    }
    let columns = data
        .fields
        .into_iter()
        .map(|(n, t)| {
            let info = FieldInfo {
                kind: kind(&t),
                nullable: data.nullable.get(&n).copied(),
                published: ob.properties.contains_key(&n),
            };
            (n, info)
        })
        .collect();
    Ok((
        Source {
            binding: {
                let locator = if let Some(alias) = path.strip_prefix("sheets://") {
                    std::env::var(format!(
                        "{}_SPREADSHEET_ID",
                        alias.split('/').next().unwrap().to_uppercase()
                    ))?
                } else if let Some(alias) = path.strip_prefix("rest://") {
                    std::env::var(format!("{}_HTTP_URL", alias.to_uppercase()))?
                } else {
                    data.source
                };
                temporal::hash(&serde_json::to_vec(&(path, locator, &ob.format, &ob.http))?)
            },
            key: ob.key.clone(),
            inferred,
            sparse,
            columns,
            empty,
        },
        valid,
    ))
}

pub async fn check_source(ob: &mut Object, latest: &mut status::Latest) -> Result<bool> {
    let declared = ob.properties.len();
    let (source, valid) = inspect(ob, &BTreeMap::new(), None, Some(latest)).await?;
    Ok(valid && ob.properties.len() == declared && ob.properties.keys().all(|f| source.columns.contains_key(f)))
}

async fn snapshot(yaml: &str, base: Option<&SchemaFile>) -> Result<(SchemaFile, BTreeSet<String>)> {
    let mut o = load(yaml)?;
    let mut invalid = BTreeSet::new();
    let mut objects = BTreeMap::new();
    let mut tables = sheet::tables(Path::new("."), o.objects.iter().map(|(n, ob)| (n.as_str(), ob))).await?;
    let mut budget = rest::Budget::default();
    for ob in o.objects.values().filter(|ob| ob.http.is_some()) {
        let path = ob.source.as_ref().unwrap();
        if !tables.contains_key(path) {
            tables.insert(path.clone(), rest::metadata(ob, &mut budget).await?);
        }
    }
    for (name, ob) in &mut o.objects {
        if ob.source.is_none() {
            continue;
        }
        let (s, valid) = inspect(ob, &tables, base.and_then(|b| b.objects.get(name)), None).await?;
        if !valid {
            invalid.insert(name.clone());
        }
        objects.insert(name.clone(), s);
    }
    Ok((SchemaFile { version: 1, objects }, invalid))
}

async fn corrected(name: &str, field: &str) -> Result<bool> {
    use sqlx::Connection;
    use std::os::unix::fs::MetadataExt;
    if let Some(url) = std::env::var_os("DATABASE_URL") {
        let mut db = sqlx::PgConnection::connect(url.to_str().ok_or("invalid URL")?).await?;
        return Ok(
            sqlx::query_scalar("SELECT EXISTS(SELECT FROM edits WHERE object=$1 AND after ? $2)")
                .bind(name)
                .bind(field)
                .fetch_one(&mut db)
                .await?,
        );
    }
    let p = Path::new(".onto/edits.sqlite");
    if p.is_symlink() || p.parent().unwrap().is_symlink() {
        return Err("linked store".into());
    }
    if !p.try_exists()? {
        return Ok(false);
    }
    if p.metadata()?.nlink() != 1 {
        return Err("linked store".into());
    }
    let mut db = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(p)
            .read_only(true)
            .pragma("trusted_schema", "OFF"),
    )
    .await?;
    Ok(
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM edits e,json_each(e.after) j WHERE e.object=? AND j.key=?)")
            .bind(name)
            .bind(field)
            .fetch_one(&mut db)
            .await?,
    )
}

fn impact(
    o: &Ontology,
    name: &str,
    field: Option<&str>,
    derived: &BTreeMap<String, Vec<String>>,
    unresolved: bool,
) -> Vec<Value> {
    let mut refs = vec![];
    let mut add = |reference: String, possible: bool| {
        refs.push(json!({"reference":reference,"certainty":if possible{"possible"}else{"direct"}}))
    };
    let Some(ob) = o.objects.get(name) else {
        return refs;
    };
    let key = field.is_none_or(|f| f == ob.key);
    if key {
        add(format!("key {name}.{}", ob.key), false)
    }
    if let Some(rule) = &ob.freshness && field.is_none_or(|f| f == rule.field) {
        add(format!("freshness {name}.{}", rule.field), false);
    }
    for (measure, metric) in &ob.metrics {
        if field.is_none_or(|f| f == measure || metric.grain.iter().any(|g| g == f)) {
            add(format!("metric {name}.{measure}"), false);
        }
    }
    for (view,v) in &o.reconciliation{
        if v.sources.iter().any(|s|s==name) && (key||field.is_some_and(|f|v.uses(f))){
            add(format!("reconciliation {view}"),false);
        }
    }
    for (owner, obj) in &o.objects {
        if let Some(q) = &obj.quality && let Ok(deps) = q.dependencies(o,owner)
            && deps.get(name).is_some_and(|fields|field.is_none_or(|f|fields.contains(f))) {
            add(format!("quality {owner}"), false);
        }
    }
    for (p, user) in &o.purposes {
        for r in &user.reads {
            if r == "*"
                || r.strip_prefix(&format!("{name}."))
                    .is_some_and(|f| f == "*" || field.is_none_or(|x| x == f))
            {
                add(format!("{p} reads {r}"), false)
            }
        }
    }
    for (n, obj) in &o.objects {
        for (link, l) in &obj.links {
            if n == name && (key || field == Some(&l.via)) || l.to == name && key {
                add(format!("{n}.{link} via {} to {}", l.via, l.to), false)
            }
        }
        if obj.sql.is_some()
            && (unresolved
                || lineage::derivations(&[n.to_lowercase()], derived)
                    .iter()
                    .any(|(_, inputs)| inputs.contains(&name.to_lowercase())))
        {
            add(format!("SQL {n}"), true);
        }
    }
    for (n, a) in &o.actions {
        if a.on == name {
            add(format!("action {n} on {name}"), !key);
            for f in &a.set {
                if field.is_none_or(|v| v == f) {
                    add(format!("{n} sets {f}"), false)
                }
            }
            if !a.rules.is_empty() {
                add(format!("{n} rules"), true)
            }
        }
    }
    refs.sort_by(|a, b| a["reference"].as_str().cmp(&b["reference"].as_str()));
    refs
}

async fn compare(
    o: &Ontology,
    base: Option<&SchemaFile>,
    now: &SchemaFile,
    invalid: &BTreeSet<String>,
    limit: usize,
) -> Result<Value> {
    let mut findings = vec![];
    let mut suggestions = vec![];
    let mut derived = BTreeMap::new();
    let unresolved =
        o.objects.values().any(|ob| ob.sql.is_some()) && build_objects(o, None, &mut derived).await.is_err();
    let names: BTreeSet<_> = now
        .objects
        .keys()
        .chain(base.into_iter().flat_map(|s| s.objects.keys()))
        .collect();
    for n in names {
        let prev = base.and_then(|s| s.objects.get(n));
        let current = now.objects.get(n);
        let mut emit = |column: Option<&str>,
                        event: &str,
                        severity: &str,
                        a: Option<&FieldInfo>,
                        b: Option<&FieldInfo>|
         -> Result<()> {
            let affected = if severity == "info" {
                vec![]
            } else {
                impact(o, n, column, &derived, unresolved)
            };
            let v = json!({
                "object":n, "column":column, "kind":event, "severity":severity,
                "before":a.map(|c|&c.kind), "after":b.map(|c|&c.kind),
                "before_nullable":a.and_then(|c|c.nullable), "after_nullable":b.and_then(|c|c.nullable),
                "inferred":current.is_some_and(|s|s.inferred), "affected":affected
            });
            limits::reserve(serde_json::to_vec(&v)?.len() * 4)?;
            findings.push(v);
            if findings.len() > limit {
                return Err("too many findings".into());
            }
            Ok(())
        };
        let Some(s) = current else {
            emit(None, "removed_source", "review", None, None)?;
            continue;
        };
        let ob = &o.objects[n];
        let changed = prev.is_some_and(|p| p.binding != s.binding || p.key != s.key);
        if changed || base.is_some() && prev.is_none() {
            emit(None, "binding", "review", None, None)?
        }
        if invalid.contains(n) {
            emit(
                None,
                if s.columns.is_empty() && !s.sparse {
                    "missing_source"
                } else {
                    "invalid_key"
                },
                if s.sparse && s.columns.is_empty() {
                    "review"
                } else {
                    "breaking"
                },
                None,
                None,
            )?
        }
        if unresolved {
            emit(None, "unresolved_sql", "review", None, None)?
        }
        let fields: BTreeSet<_> = s
            .columns
            .keys()
            .chain(ob.properties.keys())
            .chain(prev.into_iter().flat_map(|p| p.columns.keys()))
            .collect();
        let mut lost = vec![];
        let mut added = vec![];
        for f in fields {
            let a = prev.and_then(|p| p.columns.get(f));
            let b = s.columns.get(f);
            let declared = ob.properties.get(f);
            let published = declared.is_some() || a.is_some_and(|c| c.published);
            let Some(c) = b else {
                emit(
                    Some(f),
                    if s.sparse { "unobserved" } else { "removed" },
                    if !published {
                        "info"
                    } else if s.sparse {
                        "review"
                    } else {
                        "breaking"
                    },
                    a,
                    None,
                )?;
                if let Some(old) = a {
                    lost.push((f, old))
                }
                continue;
            };
            if c.kind == "unknown" && published {
                emit(Some(f), "unknown_type", "review", a, b)?;
            } else if declared
                .and_then(|p| p.r#type.as_ref())
                .is_some_and(|t| t != &c.kind && !(t == "real" && c.kind == "integer"))
            {
                emit(Some(f), "incompatible", "breaking", a, b)?;
            } else if let Some(old) = a {
                if old.kind != c.kind || old.nullable != c.nullable {
                    emit(
                        Some(f),
                        if old.kind != c.kind { "type" } else { "nullability" },
                        if published { "review" } else { "info" },
                        a,
                        b,
                    )?;
                }
            } else if base.is_some() || !published {
                emit(
                    Some(f),
                    if base.is_some() { "added" } else { "unmapped" },
                    "info",
                    None,
                    b,
                )?;
                added.push((f, c));
            }
        }
        if changed || s.sparse || invalid.contains(n) || prev.is_some_and(|p| p.sparse || p.inferred != s.inferred) {
            continue;
        }
        for &(old, c) in &lost {
            if !c.published
                || !ob.properties.contains_key(old)
                || c.kind == "unknown"
                || lost.iter().filter(|(_, k)| k.kind == c.kind).count() != 1
            {
                continue;
            }
            let same: Vec<_> = added.iter().filter(|(_, k)| k.kind == c.kind).collect();
            let &[&(new, d)] = same.as_slice() else {
                continue;
            };
            if d.published || d.nullable != c.nullable || s.empty.contains(new) {
                continue;
            }
            let refs = impact(o, n, Some(old), &derived, unresolved);
            let blocker = if refs.iter().any(|r|r["reference"].as_str().is_some_and(|s|s.starts_with("reconciliation "))) {
                "Review identity matching manually"
            } else if refs.iter().any(|r|r["reference"].as_str().is_some_and(|s|s.starts_with("quality "))) {
                "Review quality checks manually"
            } else if refs.iter().any(|r|r["reference"].as_str().is_some_and(|s|s.starts_with("metric "))) {
                "Review metric definitions manually"
            } else if ob.freshness.as_ref().is_some_and(|r| &r.field == old) {
                "Review the freshness rule manually"
            } else if old == &ob.key
                || ob.links.contains_key(new)
                || ob.properties.keys().any(|k| k.eq_ignore_ascii_case(new))
            {
                "Key or name collision"
            } else if unresolved || refs.iter().any(|r| r["certainty"] == "possible") {
                "Review SQL or action dependencies manually"
            } else if corrected(n, old).await.unwrap_or(true) || corrected(n, new).await.unwrap_or(true) {
                "Stored corrections or unverifiable history"
            } else {
                ""
            };
            let grants: Vec<_> = o
                .purposes
                .iter()
                .filter(|(_, p)| {
                    p.reads
                        .iter()
                        .any(|r| r == "*" || r == &format!("{n}.*") || r == &format!("{n}.{old}"))
                })
                .map(|(p, _)| format!("{p} reads {n}.{new}"))
                .collect();
            suggestions.push(json!({"object":n,"old":old,"new":new,"grants":grants,"blocker":blocker,"evidence":format!("Only removed and added columns of type {} with matching nullability",c.kind)}));
        }
    }
    findings.sort_by(|a, b| {
        let keys = ["object", "column", "kind"];
        keys.iter()
            .map(|k| a[*k].as_str())
            .cmp(keys.iter().map(|k| b[*k].as_str()))
    });
    Ok(
        json!({"version":1,"basis":if base.is_some(){"baseline"}else{"ontology"},"findings":findings,"suggestions":suggestions}),
    )
}

fn blocked(report: &Value) -> bool {
    report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["severity"] != "info")
}

fn print_report(report: &Value) {
    if report["basis"] == "ontology" {
        println!("Compared with declared properties. Use --from for historical changes.")
    }
    for f in report["findings"].as_array().unwrap() {
        println!(
            "{} {}{} {} ({} → {}){}",
            f["severity"].as_str().unwrap(),
            f["object"].as_str().unwrap(),
            f["column"].as_str().map(|c| format!(".{c}")).unwrap_or_default(),
            f["kind"].as_str().unwrap(),
            f["before"].as_str().unwrap_or("–"),
            f["after"].as_str().unwrap_or("–"),
            if f["inferred"] == true { " inferred" } else { "" }
        );
        if f["kind"] == "nullability" {
            println!("  nullable {} → {}", f["before_nullable"], f["after_nullable"]);
        }
        for r in f["affected"].as_array().unwrap() {
            println!(
                "  {} {}",
                r["certainty"].as_str().unwrap(),
                r["reference"].as_str().unwrap()
            )
        }
    }
    for s in report["suggestions"].as_array().unwrap() {
        println!(
            "Possible rename {}.{} → {} · {} {}",
            s["object"].as_str().unwrap(),
            s["old"].as_str().unwrap(),
            s["new"].as_str().unwrap(),
            s["evidence"].as_str().unwrap(),
            s["blocker"].as_str().unwrap()
        )
    }
    if !blocked(report) {
        println!("No breaking changes or pending reviews.")
    }
}

pub fn approved(opening: &Value, model: &Value, scan: &Value, approvals: &Value) -> bool {
    let mut expected = opening.clone();
    let mut required = vec![];
    for s in scan["suggestions"].as_array().unwrap() {
        let (n, old, new) = (
            s["object"].as_str().unwrap(),
            s["old"].as_str().unwrap(),
            s["new"].as_str().unwrap(),
        );
        if !model["objects"][n]["properties"][old].is_null() {
            continue;
        }
        if s["blocker"] != "" {
            return false;
        }
        required.push(json!(format!("{n}.{old} → {new}")));
        required.extend_from_slice(s["grants"].as_array().unwrap());
        let obj = &mut expected["objects"][n];
        let props = obj["properties"].as_object_mut().unwrap();
        let prop = props.remove(old).unwrap();
        props.insert(new.into(), prop);
        if let Some(links) = obj.get_mut("links").and_then(Value::as_object_mut) {
            for l in links.values_mut() {
                if l["via"] == old {
                    l["via"] = json!(new)
                }
            }
        }
        for p in expected["purposes"].as_object_mut().unwrap().values_mut() {
            for r in p["reads"].as_array_mut().unwrap() {
                if *r == format!("{n}.{old}") {
                    *r = json!(format!("{n}.{new}"))
                }
            }
        }
    }
    !required.is_empty() && model == &expected && approvals == &json!(required)
}

pub async fn recheck(yaml: &str, scan: &Value, max: usize) -> Result<()> {
    let state = &scan["private"];
    let path = Path::new(state["path"].as_str().unwrap());
    let (now, invalid) = snapshot(yaml, None).await?;
    let o = load(yaml)?;
    let report = compare(&o, None, &now, &invalid, usize::MAX).await?;
    if blocked(&report) {
        return Err("invalid draft".into());
    }
    build_objects(&o, None, &mut BTreeMap::new()).await?;
    for s in scan["suggestions"].as_array().unwrap() {
        let n = s["object"].as_str().unwrap();
        let old = s["old"].as_str().unwrap();
        let new = s["new"].as_str().unwrap();
        if !o.objects[n].properties.contains_key(old)
            && (now.objects[n].empty.contains(new) || corrected(n, old).await? || corrected(n, new).await?)
        {
            return Err("corrections".into());
        }
    }
    let mut live = serde_json::to_value(now)?;
    for (n, t) in live["objects"].as_object_mut().unwrap() {
        for (f, c) in t["columns"].as_object_mut().unwrap().iter_mut() {
            c["published"] = state["schema"]["objects"][n]["columns"][f]["published"].clone();
        }
    }
    if live != state["schema"] || state["digest"] != baseline(path, max)?.1 {
        return Err("stale".into());
    }
    Ok(())
}

const USAGE: &str = "usage: onto drift --baseline FILE | [--from FILE] [--json] [--check] | --from FILE --review";
pub async fn run(mut args: &[&str]) -> Result<bool> {
    let cwd = std::env::current_dir()?;
    let (mut from, mut save, mut check, mut json_out, mut review) = (None, None, false, false, false);
    while !args.is_empty() {
        match args {
            ["--baseline", p] if !p.starts_with('-') => {
                save = Some(cwd.join(p));
                break;
            }
            ["--from", p, rest @ ..] if !p.starts_with('-') && from.is_none() => {
                from = Some(cwd.join(p));
                args = rest
            }
            ["--json", rest @ ..] if !json_out => {
                json_out = true;
                args = rest
            }
            ["--check", rest @ ..] if !check => {
                check = true;
                args = rest
            }
            ["--review", rest @ ..] if !review => {
                review = true;
                args = rest
            }
            _ => return Err(USAGE.into()),
        }
    }
    if save.is_some() && (from.is_some() || json_out || check || review)
        || review && (from.is_none() || json_out || check || !io::stdin().is_terminal() || !io::stdout().is_terminal())
    {
        return Err(USAGE.into());
    }
    if let Some(dir) = std::env::var_os("ONTO_DIR") {
        std::env::set_current_dir(dir).map_err(|_| "cannot open ONTO_DIR")?
    }
    let limits = limits::load()?;
    limits::init(&limits)?;
    let yaml = fs::read_to_string("ontology.yaml").map_err(|_| "cannot read ontology.yaml")?;
    let o = load(&yaml).map_err(|_| "invalid ontology.yaml")?;
    if o.security.is_some() {
        return Err("drift requires a local project".into());
    }
    let base = from
        .as_ref()
        .map(|p| baseline(p, limits.bytes))
        .transpose()
        .map_err(|_| "invalid or unreadable baseline")?;
    if review {
        print!("Read configured sources now and again at export in Author? [y/N] ");
        io::stdout().flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            return Ok(false);
        }
    }
    let deadline = Instant::now() + limits.timeout;
    let work = async {
        limits::start(deadline);
        let (now, invalid) = snapshot(&yaml, base.as_ref().map(|v| &v.0)).await?;
        let report = compare(&o, base.as_ref().map(|v| &v.0), &now, &invalid, limits.rows).await?;
        if save.is_some() && !blocked(&report) {
            build_objects(&o, None, &mut BTreeMap::new()).await?;
        }
        if limits::finish().is_some() || Instant::now() > deadline {
            return Err("limit".into());
        }
        Result::Ok((now, report))
    };
    let (now, mut report) = limits::scoped(&limits, tokio::time::timeout_at(deadline, work))
        .await
        .map_err(|_| "drift timed out")?
        .map_err(|_| "incomplete drift scan, check source access, types and limits")?;
    let bytes = serde_json::to_vec_pretty(&now)?;
    if bytes.len() > limits.bytes || serde_json::to_vec(&report)?.len() > limits.bytes {
        return Err("drift output exceeds limits".into());
    }
    if let Some(path) = save {
        if blocked(&report) || now.objects.is_empty() {
            return Err("resolve drift before capture".into());
        }
        let mut tmp =
            tempfile::NamedTempFile::new_in(path.parent().ok_or(USAGE)?).map_err(|_| "cannot create baseline")?;
        tmp.write_all(&bytes)?;
        if fs::read("ontology.yaml").ok().as_deref() != Some(yaml.as_bytes()) {
            return Err("project changed during capture".into());
        }
        tmp.persist_noclobber(path)
            .map_err(|_| "cannot create baseline, choose a new file")?;
        return Ok(false);
    }
    if json_out {
        println!("{report}")
    } else {
        print_report(&report)
    }
    if review {
        let path = from.unwrap();
        report["private"] = json!({"path":path.to_str().ok_or(USAGE)?,"schema":now,"digest":base.unwrap().1});
        serve::run(serve::Mode::Author(Some((&yaml, &report)))).await?;
    }
    Ok(check && blocked(&report))
}
