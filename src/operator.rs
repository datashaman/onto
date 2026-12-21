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
    Read { purpose: String, read: String, expect: String },
    Act { purpose: String, action: String, key: String, set: Map<String, Value>, reason: String, expect: String },
}

async fn check(o: &Ontology, suite: &Suite, case: &Case) -> Result<&'static str> {
    match case {
        Case::Read { purpose, read, .. } => decision(o, purpose, read),
        Case::Act { purpose, action, key, set, reason, .. } => {
            if !o.purposes.contains_key(purpose) {
                return Err(format!("unknown purpose {purpose}").into());
            }
            let a = o.actions.get(action).ok_or(format!("unknown action {action}"))?;
            let rows = suite.fixtures.get(&a.on).filter(|r| !r.is_empty()).ok_or(format!("missing fixtures for {}", a.on))?;
            let ob = &o.objects[&a.on];
            for row in rows {
                let fields = row.as_object().ok_or("expected a fixture object")?;
                if !fields.contains_key(&ob.key)
                    || a.set.iter().any(|f| !fields.contains_key(f))
                    || fields.keys().any(|f| !ob.properties.contains_key(f))
                {
                    return Err(format!("invalid fixture for {}: check key, action fields and property names", a.on).into());
                }
            }
            let schema = infer_json_schema_from_iterator(rows.iter().map(Ok))?;
            let mut decoder = ReaderBuilder::new(Arc::new(schema)).build_decoder()?;
            decoder.serialize(rows)?;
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
    for case in &suite.cases {
        let (purpose, target, expect) = match case {
            Case::Read { purpose, read, expect } => (purpose, read, expect),
            Case::Act { purpose, action, expect, .. } => (purpose, action, expect),
        };
        let result = check(o, &suite, case).await;
        if !matches!(&result, Ok(actual) if actual == expect) {
            failed += 1;
        }
        let actual = result.map(String::from).unwrap_or_else(|e| format!("error: {e}"));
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
