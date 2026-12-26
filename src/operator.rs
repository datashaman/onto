use super::*;
use datafusion::arrow::json::reader::{ReaderBuilder, infer_json_schema_from_iterator};

pub fn decision(o: &Ontology, purpose: &str, field: &str) -> Result<&'static str> {
    let (object, property) = field.split_once('.').ok_or("expected Object.property")?;
    if !o.purposes.contains_key(purpose) || !o.objects.get(object).is_some_and(|ob| ob.properties.contains_key(property)) {
        return Err(format!("unknown purpose or property: {purpose} {field}").into());
    }
    let can = |why| allowed(o, None, "operator", "read", uid("Field", field)?, purpose, why);
    Ok(if can("")? {
        "allowed"
    } else if can("check")? {
        "requires_justification"
    } else {
        "denied"
    })
}

pub fn grant<'a>(o: &'a Ontology, purpose: &str, field: &str) -> Option<&'a String> {
    let wildcard = format!("{}.*", field.split_once('.')?.0);
    o.purposes[purpose].reads.iter().find(|g| *g == "*" || *g == field || **g == wildcard)
}

pub fn explain(o: &Ontology, purpose: &str, field: &str) -> Result<()> {
    let result = decision(o, purpose, field)?;
    let (obj, prop) = field.split_once('.').ok_or("expected Object.property")?;
    let grant = grant(o, purpose, field);
    if o.security.is_some() {
        println!("Field decision only. Record visibility depends on the assigned identity.");
        for name in build::order(&o.objects, &new_ctx(), obj)? {
            let ob = &o.objects[name];
            if ob.source.is_none() { continue; }
            let mut controls = vec!["tenant"];
            if ob.source_acl.is_some() { controls.push("source ACL"); }
            if o.purposes[purpose].filters.contains_key(name) { controls.push("subject filter"); }
            println!("{name} row controls: {}", controls.join(", "));
        }
    }
    println!(
        "{purpose} {field}: {}\ngrant: {}\ntags: {:?}",
        result.replace('_', " "),
        grant.map_or("no matching grant", String::as_str),
        o.objects[obj].properties[prop].tags
    );
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Suite {
    #[serde(default)]
    fixtures: BTreeMap<String, Vec<Value>>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Case {
    Row { workspace: Option<String>, purpose: String, subject: String, client_id: String, read: String, key: String, expect: String },
    Read { purpose: String, read: String, expect: String },
    Act { purpose: String, action: String, key: String, set: Map<String, Value>, reason: String, expect: String },
}

async fn check(o: &Ontology, suite: &Suite, case: &Case) -> Result<&'static str> {
    match case {
        Case::Read { purpose, read, .. } => decision(o, purpose, read),
        Case::Row { workspace, purpose, subject, client_id, read, key, .. } => {
            let grant = decision(o, purpose, read)?;
            let name = read.split_once('.').unwrap().0;
            let ob = &o.objects[name];
            let identity = o.security.as_ref().ok_or("row tests require shared mode")?.assignments.iter()
                .find(|a| a.subject == *subject && a.client_id == *client_id && a.purpose == *purpose && a.workspace == *workspace)
                .ok_or("no matching subject, client, workspace and purpose assignment")?;
            let predicates = identity.predicates(ob, o.purposes[purpose].filters.get(name))?;
            let rows = suite.fixtures.get(name).ok_or("missing source fixtures")?;
            let mut tenants = std::collections::BTreeSet::new();
            let mut visible = false;
            for row in rows {
                let matches_key = match row.get(&ob.key) {
                    Some(Value::String(v)) => v == key,
                    Some(Value::Number(v)) => v.to_string() == *key,
                    _ => return Err("expected a string or numeric fixture key".into()),
                };
                if !matches_key { continue; }
                let tenant = row[predicates[0].0].as_str().ok_or("missing fixture tenant")?;
                if !tenants.insert(tenant) { return Err("duplicate fixture key in tenant".into()); }
                let mut matches = true;
                for &(column, expected) in &predicates {
                    matches &= match row.get(column) {
                        Some(Value::Null) => false,
                        Some(Value::String(v)) if Some(column) == ob.source_acl.as_deref() => {
                            security::readers(v).ok_or("invalid fixture ACL")?.iter().any(|id| id == expected)
                        }
                        Some(Value::String(v)) => v == expected,
                        _ => return Err("missing or invalid fixture scope column".into()),
                    };
                }
                visible |= matches;
            }
            if tenants.is_empty() { return Err("no fixture has the requested key".into()); }
            Ok(if visible { grant } else { "denied" })
        }
        Case::Act { purpose, action, key, set, reason, .. } => {
            if !o.purposes.contains_key(purpose) {
                return Err(format!("unknown purpose {purpose}").into());
            }
            let a = o.actions.get(action).ok_or(format!("unknown action {action}"))?;
            let rows = suite.fixtures.get(&a.on).filter(|r| !r.is_empty()).ok_or(format!("missing fixtures for {}", a.on))?;
            let ob = &o.objects[&a.on];
            let private = |k: &String| ob.tenant_key.as_ref() == Some(k) || ob.source_acl.as_ref() == Some(k)
                || o.purposes.values().any(|p| p.filters.get(&a.on).is_some_and(|f| f.contains_key(k)));
            let mut rows = rows.clone();
            for row in &mut rows {
                let fields = row.as_object_mut().ok_or("expected a fixture object")?;
                if !fields.contains_key(&ob.key)
                    || a.set.iter().any(|f| !fields.contains_key(f))
                    || fields.keys().any(|f| !ob.properties.contains_key(f) && !private(f))
                {
                    return Err(format!("invalid fixture for {}: check key, action fields and property names", a.on).into());
                }
                fields.retain(|f, _| ob.properties.contains_key(f));
            }
            let schema = infer_json_schema_from_iterator(rows.iter().map(Ok))?;
            let mut decoder = ReaderBuilder::new(Arc::new(schema)).build_decoder()?;
            decoder.serialize(&rows)?;
            let df = new_ctx().read_batch(decoder.flush()?.ok_or("empty fixture")?)?;
            Ok(match validate(o, Input::Fixture(df), "operator", purpose, action, key, set, reason).await? {
                Validation::Denied => "denied",
                Validation::Rejected(_) => "rule_rejected",
                Validation::Accepted(..) => "allowed",
            })
        }
    }
}

pub async fn test(o: &Ontology, yaml: &str) -> Result<()> {
    let suite: Suite = serde_norway::from_str(yaml)?;
    if suite.cases.is_empty() {
        return Err("no policy cases".into());
    }
    let mut failed = 0;
    for (index, case) in suite.cases.iter().enumerate() {
        let (purpose, target, expect) = match case {
            Case::Row { purpose, read, expect, .. } | Case::Read { purpose, read, expect } => (purpose, read, expect),
            Case::Act { purpose, action, expect, .. } => (purpose, action, expect),
        };
        let result = check(o, &suite, case).await;
        if !matches!(&result, Ok(actual) if actual == expect) {
            failed += 1;
        }
        let actual = result.map(String::from).unwrap_or_else(|e| format!("error: {e}"));
        if matches!(case, Case::Row { .. }) { print!("row case {} ", index + 1); }
        println!("{purpose} {target}: expected {expect}, actual {actual}");
    }
    if failed > 0 {
        return Err(format!("{failed} policy case(s) failed").into());
    }
    Ok(())
}

pub(crate) const LISTINGS: &str = include_str!("../examples/listings/ontology.yaml");

pub async fn demo() -> Result<()> {
    let dir = tempfile::tempdir()?;
    macro_rules! bundle {
        ($($file:literal),*) => {$({
            let path = dir.path().join($file);
            std::fs::create_dir_all(path.parent().unwrap())?;
            std::fs::write(path, include_bytes!(concat!("../examples/listings/", $file)))?;
        })*};
    }
    bundle!(
        "data/agents.json",
        "data/streets.parquet",
        "data/listings/dt=2026-12-19/part-00000.snappy.parquet",
        "data/listings/dt=2026-12-20/20261220_103000_00012_x7k2q_0f3c9a1e"
    );
    let mut o = load(LISTINGS)?;
    for ob in o.objects.values_mut() {
        if let Some(path) = &mut ob.source {
            *path = dir.path().join(&*path).to_str().ok_or("invalid temporary path")?.into();
        }
    }
    let db = storage::local(&dir.path().join("demo.sqlite")).await?;
    let purpose = "listing-maintenance";
    if decision(&o, purpose, "Agent.phone")? != "denied" {
        return Err("maintenance can access phone".into());
    }
    let listing = get(&o, &db, "demo", purpose, "confirm listing", "Listing", "1").await?;
    if listing["price"] != 120000 || !listing["agent"]["name"].is_string() {
        return Err("unexpected listing or agent".into());
    }
    println!("{purpose}   Listing 1 with {}   Price 120000", listing["agent"]["name"]);
    if listing["agent"].get("phone").is_some() {
        return Err("phone was not hidden".into());
    }
    println!("{purpose}   Agent phone             Hidden by policy");
    let total = || get(&o, &db, "demo", "owner", "", "StreetStats", "10");
    if total().await?["total_price"] != 330000 {
        return Err("unexpected initial street total".into());
    }
    let edit = async |price: i64, reason: &str| {
        act(&o, &db, "demo", purpose, "CorrectPrice", "1", json!({"price":price}).as_object().unwrap(), reason).await
    };
    let err = edit(-1, "Check lower bound").await.err().ok_or("negative price was accepted")?;
    if err.to_string() != "rule failed: price > 0" {
        return Err(err);
    }
    println!("{purpose}   Price -1                Rejected by price > 0");
    let reason = "Confirmed against mandate";
    edit(125000, reason).await?;
    println!("{purpose}   Price 125000            Recorded ({reason})");
    if total().await?["total_price"] != 335000 {
        return Err("unexpected corrected total".into());
    }
    println!("owner                 Street total            330000 → 335000");
    let edits = db.history("Listing", "1").await?;
    if edits.len() != 1
        || edits[0]["before"]["price"] != "120000"
        || edits[0]["after"]["price"] != 125000
        || edits[0]["reason"] != reason
    {
        return Err("unexpected edit history".into());
    }
    println!("operator              Listing 1 history       1 edit, 120000 → 125000\n\nTry your files: onto init ./data");
    Ok(())
}
