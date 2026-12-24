use super::*;
use std::{collections::HashSet, path::Path};

const IGNORED: &str = ".onto/\n";

pub fn csv_schema(path: &str, batch_size: usize) -> Result<Schema> {
    use std::io::{BufRead, BufReader, Read, Seek};

    let mut file = BufReader::new(std::fs::File::open(path)?);
    let limited = serve::limits::active();
    let mut peak = 0;
    let mut account = |bytes: usize| -> Result<()> {
        if limited && bytes > peak {
            serve::limits::reserve(bytes - peak)?;
            peak = bytes;
        }
        Ok(())
    };
    // Both CSV parsers tolerate unclosed quotes. Validate even rows skipped by LIMIT.
    let mut quoted = false;
    let mut row = 1;
    let mut line = Vec::new();
    let mut record_bytes = 0usize;
    loop {
        // Check before growing an unterminated line or a multiline field beyond the budget.
        loop {
            let added = file.by_ref().take(8192).read_until(b'\n', &mut line)?;
            record_bytes += added;
            account(record_bytes.saturating_mul(2))?;
            if added == 0 || line.last() == Some(&b'\n') { break; }
        }
        if line.is_empty() { break; }
        let data = if row == 1 && !quoted { line.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&line) } else { &line };
        let mut i = 0;
        while i < data.len() {
            if limited && !quoted && data[i] == b',' {
                record_bytes += 16;
            }
            if data[i] == b'"' {
                if quoted && data.get(i + 1) == Some(&b'"') {
                    i += 2;
                    continue;
                }
                let separator = |c: &u8| matches!(c, b',' | b'\r' | b'\n');
                let valid = if quoted { data.get(i + 1).is_none_or(separator) } else { i == 0 || separator(&data[i - 1]) };
                if !valid {
                    return Err(format!("{path}: row {row}: malformed quote").into());
                }
                quoted = !quoted;
            }
            i += 1;
        }
        account(record_bytes.saturating_mul(2))?;
        if !quoted {
            row += 1;
            record_bytes = 0;
        }
        line.clear();
    }
    if quoted {
        return Err(format!("{path}: row {row}: unclosed quote").into());
    }
    drop(line);
    file.rewind()?;
    let mut reader = csv::Reader::from_reader(file);
    let headers = reader.headers().map_err(|_| format!("{path}: row 1: invalid UTF-8 header"))?.clone();
    let mut seen = HashSet::new();
    if headers.is_empty() || headers.iter().any(|h| h.trim().is_empty() || !seen.insert(h)) {
        return Err(format!("{path}: row 1: duplicate or empty header").into());
    }
    // Snapshot schemas from v1.6 mark only columns with empty fields as nullable.
    let mut nullable = vec![false; headers.len()];
    let mut record = csv::StringRecord::new();
    let mut row = 2usize;
    let mut batch_bytes = 0;
    while reader.read_record(&mut record).map_err(|_| format!("{path}: row {row}: malformed CSV or invalid UTF-8"))? {
        if limited {
            // Allow for both decoded strings and Arrow buffers, including offsets.
            batch_bytes += record.as_slice().len() + 8 * record.len();
            account(batch_bytes * 2)?;
            if (row - 1).is_multiple_of(batch_size) { batch_bytes = 0; }
        }
        for (flag, value) in nullable.iter_mut().zip(&record) {
            *flag |= value.is_empty();
        }
        row += 1;
    }
    Ok(Schema::new(headers.iter().zip(nullable).map(|(h, nulls)| Field::new(h, DataType::Utf8, nulls)).collect::<Vec<_>>()))
}

#[derive(Default)]
pub(super) struct Dataset {
    pub http: Option<Value>,
    pub source: String,
    pub json: bool,
    pub nullable: BTreeMap<String, bool>,
    pub fields: BTreeMap<String, DataType>,
    pub links: Map<String, Value>,
    pub key: String,
}

async fn profile(path: &Path, name: &str) -> Result<(Dataset, Vec<String>)> {
    let mut source = path.to_str().ok_or("non-UTF-8 path")?.to_owned();
    let mut json = uncompressed_name(&source).ends_with(".json");
    // Leave the process runtime free for Explorer to install its memory limit after discovery.
    let runtime = datafusion::execution::runtime_env::RuntimeEnvBuilder::new()
        .with_memory_limit(128 * 1024 * 1024, 1.0).build_arc()?;
    let ctx = SessionContext::new_with_config_rt(SessionConfig::new().with_target_partitions(1), runtime);
    if path.is_dir() {
        source.push('/');
        let files = part_files(&ctx, &source).await?;
        json = files.iter().all(|(f, _)| uncompressed_name(f.location.as_ref()).ends_with(".json"));
    } else if !json && !source.ends_with(".csv") && !source.ends_with(".parquet") {
        return Err("unsupported file".into());
    }
    let csv = source.ends_with(".csv");
    register_source(&ctx, "src", &source, json)
        .await
        .map_err(|e| if csv { e.to_string() } else { "cannot read schema".into() })?;
    let df = ctx.table("src").await?;
    let fields: BTreeMap<_, _> = df.schema().fields().iter().map(|f| (f.name().clone(), f.data_type().clone())).collect();
    if fields.keys().any(|f| !plain(f)) || !plain(name) {
        return Err("rename invalid object or property names".into());
    }
    let (count, candidates) = candidate_keys(df, &fields, 16 * 1024 * 1024).await?;
    println!("{name}: {count} rows, unique nonblank columns {candidates:?}");
    Ok((Dataset { source, json, fields, ..Default::default() }, candidates))
}

async fn candidate_keys(df: DataFrame, fields: &BTreeMap<String, DataType>, mut budget: usize) -> Result<(usize, Vec<String>)> {
    let mut keys = BTreeMap::new();
    for (field, ty) in fields {
        if ty.is_integer() || matches!(ty, DataType::Utf8 | DataType::Utf8View | DataType::LargeUtf8) {
            keys.insert(field.clone(), HashSet::new());
        }
    }
    let mut count = 0;
    let mut overflow = Vec::new();
    let mut stream = df.clone().execute_stream().await.map_err(|_| "cannot read all rows")?;
    while let Some(batch) = stream.try_next().await.map_err(|_| "cannot read all rows")? {
        count += batch.num_rows();
        for (field, seen) in &mut keys {
            let col = batch.column_by_name(field).ok_or("missing column")?;
            for i in 0..batch.num_rows() {
                if col.is_null(i) { break; }
                let value = ScalarValue::try_from_array(col, i)?.to_string();
                if value.trim().is_empty() { break; }
                let bytes = value.len() + 64;
                if bytes > budget {
                    overflow.push(field.clone());
                    break;
                }
                if !seen.insert(value) { break; }
                budget -= bytes;
            }
        }
        keys.retain(|_, seen| seen.len() == count);
    }
    if count == 0 {
        return Err("empty dataset".into());
    }
    let mut candidates: Vec<_> = keys.into_keys().collect();
    // Recheck high-cardinality columns one at a time with DataFusion's spillable sort.
    for field in overflow {
        let column = col(Column::from_name(&field));
        let sorted = df.clone().select(vec![column.clone()])?.sort(vec![column.sort(true, true)])?;
        let mut rows = sorted.execute_stream().await.map_err(|_| "cannot read all rows")?;
        let mut previous = None;
        let mut unique = 0;
        'scan: while let Some(batch) = rows.try_next().await.map_err(|_| "cannot read all rows")? {
            let col = batch.column(0);
            for i in 0..batch.num_rows() {
                if col.is_null(i) { break 'scan; }
                let value = ScalarValue::try_from_array(col, i)?.to_string();
                if value.trim().is_empty() || previous.as_ref() == Some(&value) { break 'scan; }
                previous = Some(value);
                unique += 1;
            }
        }
        if unique == count { candidates.push(field); }
    }
    candidates.sort();
    Ok((count, candidates))
}

#[tokio::test]
async fn sorted_keys_match_in_memory_keys_across_batches() -> Result<()> {
    let ctx = SessionContext::new_with_config(SessionConfig::new().with_batch_size(2));
    let df = ctx.sql("SELECT * FROM (VALUES ('01',1,'a',1),('1',2,'b',2),('2',1,' ',NULL)) t(id,dup,blank,missing)").await?;
    let fields = df.schema().fields().iter().map(|f| (f.name().clone(), f.data_type().clone())).collect();
    for budget in [0, 100, 4096] {
        assert_eq!(candidate_keys(df.clone(), &fields, budget).await?, (3, vec!["id".to_owned()]));
    }
    Ok(())
}

async fn inspect(path: &Path, name: &str, selection: Option<&str>) -> Result<Dataset> {
    let (mut data, candidates) = profile(path, name).await?;
    let is_id = |c: &str| c.eq_ignore_ascii_case("id") || c.to_lowercase().ends_with("_id");
    let ids: Vec<_> = candidates.iter().filter(|c| is_id(c)).collect();
    data.key = match selection {
        Some(k) if candidates.iter().any(|c| c == k) => k.to_owned(),
        None if ids.len() == 1 => ids[0].clone(),
        None if candidates.len() == 1 && !data.fields.keys().any(|f| is_id(f)) => candidates[0].clone(),
        _ if candidates.is_empty() => return Err("add a stable, unique text or integer key".into()),
        _ => {
            let choices = candidates.iter().map(|c| format!("{name}={c}")).collect::<Vec<_>>().join(" or ");
            return Err(format!("need one verified key; choose a permanent key with {choices}").into());
        }
    };
    Ok(data)
}

fn object_name(file: &str, directory: bool) -> &str {
    if directory { file } else { uncompressed_name(file).rsplit_once('.').map_or(file, |p| p.0) }
}

pub async fn guided(dir: &str) -> Result<BTreeMap<String, Dataset>> {
    let mut entries = BTreeMap::new();
    for entry in std::fs::read_dir(dir).map_err(|_| "cannot list directory, check the path and permissions")? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let Some(file) = entry.file_name().into_string().ok() else { continue };
        if file.starts_with('.') || !(ty.is_dir() || ty.is_file() && (file.ends_with(".csv")
            || file.ends_with(".parquet") || uncompressed_name(&file).ends_with(".json"))) {
            continue;
        }
        let name = object_name(&file, ty.is_dir());
        entries.insert(file.escape_debug().to_string(), (entry.path(), name.to_owned()));
    }
    if entries.is_empty() {
        return Err("no datasets found, choose a directory containing CSV, JSON or Parquet data".into());
    }
    'select: loop {
        let selected = guide::sources("Local datasets", entries.keys().cloned().collect())?;
        let mut datasets = BTreeMap::new();
        let mut names = BTreeMap::new();
        for file in &selected {
            let name = &entries[file].1;
            if let Some(other) = names.insert(name.to_lowercase(), file) {
                println!("{other} and {file} have the same object name. Select only one.");
                continue 'select;
            }
        }
        for file in selected {
            let (path, name) = &entries[&file];
            let Ok((mut data, keys)) = profile(path, name).await else {
                println!("Cannot inspect {file}. Check the format, names and rows or select another dataset.");
                continue 'select;
            };
            if keys.is_empty() {
                println!("{file} needs a stable text or integer key. Select another dataset or add a key and retry.");
                continue 'select;
            }
            data.key = guide::key(name, &keys, false)?;
            datasets.insert(name.clone(), data);
        }
        return Ok(datasets);
    }
}

async fn files(dir: &str, keys: &[&str]) -> Result<BTreeMap<String, Dataset>> {
    if dir.contains("://") {
        return Err("init needs a local directory".into());
    }
    let mut selections = BTreeMap::new();
    for pair in keys {
        let (object, key) = pair.split_once('=').ok_or("expected Object=key")?;
        if selections.insert(object, key).is_some() {
            return Err("duplicate key selection".into());
        }
    }
    let mut datasets = BTreeMap::new();
    let mut entries = std::fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let file = entry.file_name();
        let Some(file) = file.to_str() else {
            eprintln!("Skipped non-UTF-8 filename");
            continue;
        };
        let ty = entry.file_type()?;
        if file.starts_with('.') || !(ty.is_file() || ty.is_dir()) {
            eprintln!("Skipped {file}");
            continue;
        }
        let name = object_name(file, ty.is_dir());
        match inspect(&path, name, selections.remove(name)).await {
            Ok(data) => {
                if datasets.contains_key(name) {
                    return Err(format!("duplicate object {name}").into());
                }
                println!("{name}: selected key {}", data.key);
                datasets.insert(name.to_owned(), data);
            }
            Err(e) => eprintln!("Skipped {file}: {e}"),
        }
    }
    if !selections.is_empty() {
        return Err("unknown object in key selection".into());
    }
    Ok(datasets)
}

pub fn tables(rest: &[&str]) -> Result<Vec<String>> {
    let mut tables = vec![];
    for pair in rest.chunks(2) {
        let ["--table", name] = pair else {
            return Err("expected --table NAME".into());
        };
        if !plain(name) {
            return Err("invalid table name".into());
        }
        tables.push(name.to_string());
    }
    Ok(tables)
}

pub fn link(datasets: &mut BTreeMap<String, Dataset>, links: Vec<(String, String, String, String)>) {
    for (name, via, to, key) in links {
        if datasets.get(&to).is_none_or(|target| target.key != key) {
            if datasets.contains_key(&name) && plain(&via) { eprintln!("Skipped unresolved relationship {name}.{via}"); }
            continue;
        }
        let Some(data) = datasets.get_mut(&name) else {
            continue;
        };
        if !data.fields.contains_key(&via) {
            continue;
        }
        let mut link = via.strip_suffix("_id").unwrap_or(&to).to_string();
        if link.is_empty() || data.fields.contains_key(&link) || data.links.contains_key(&link) {
            link = format!("{via}_ref");
        }
        if data.fields.contains_key(&link) || data.links.contains_key(&link) {
            eprintln!("Skipped duplicate link {name}.{via}");
            continue;
        }
        println!("Foreign key: {name}.{via} → {to}.{key}");
        data.links.insert(link, json!({"to":to,"via":via}));
    }
}

pub async fn init(dir: &str, keys: &[&str], draft: Option<&str>) -> Result<()> {
    if draft.is_none() && Path::new("ontology.yaml").try_exists()? {
        return Err("ontology.yaml already exists. Retry safely with onto init --draft retry SOURCE [options]".into());
    }
    let alias = dir.strip_prefix("postgres://");
    let datasets = match alias {
        Some(alias) => postgres::discover(alias, keys).await?,
        None if dir.starts_with("https:") => rest::discover(dir, keys).await?,
        None if dir.starts_with("sheets:") || (dir.ends_with(".xlsx") && !Path::new(dir).is_dir()) => sheet::discover(dir, keys).await?,
        None if relational::matches(dir) => relational::discover(dir, keys).await?,
        None => files(dir, keys).await?,
    };
    let (yaml, tests) = generate(&datasets, None)?;
    if let Some(name) = draft {
        guide::save(&yaml, &tests, draft)?;
        println!("Created ontology.{name}.yaml and onto.tests.{name}.yaml with no grants. Review and merge selected objects and tests manually. The active project is unchanged.");
        return Ok(());
    }
    std::fs::File::create_new("ontology.yaml")?.write_all(yaml.as_bytes())?;
    match std::fs::File::create_new("onto.tests.yaml") {
        Ok(mut file) => file.write_all(tests.as_bytes())?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => println!("Kept existing onto.tests.yaml"),
        Err(e) => return Err(e.into()),
    }
    ignore_files()?;
    println!(
        "Created ontology.yaml with no grants. Identifier detection is incomplete. Review tags, links and grants, update onto.tests.yaml and run onto test. To retry skipped sources, insert --draft retry after onto init and append any key selections."
    );
    Ok(())
}

pub fn sensitive(f: &str) -> bool {
    ["email", "phone", "mobile", "ssn", "passport"].iter().any(|token| f.to_lowercase().contains(token))
}

pub fn generate(datasets: &BTreeMap<String, Dataset>, reads: Option<&[String]>) -> Result<(String, String)> {
    let mut names = HashSet::new();
    if datasets.keys().any(|name| !names.insert(name.to_lowercase())) {
        return Err("object names must be unique ignoring case".into());
    }
    if datasets.is_empty() {
        return Err("no datasets with verified keys".into());
    }
    let mut yaml = "objects:\n".to_owned();
    let mut cases = vec![];
    for (name, data) in datasets {
        let mut props = Map::new();
        for f in data.fields.keys() {
            let sensitive = sensitive(f);
            if let Some(grants) = reads {
                let read = format!("{name}.{f}");
                let expect = if !grants.contains(&read) {
                    "denied"
                } else if sensitive {
                    "requires_justification"
                } else {
                    "allowed"
                };
                cases.push(json!({"purpose":"local","read":read,"expect":expect}));
            }
            if sensitive {
                println!("Possible identifier: {name}.{f}");
            }
            let mut prop = if sensitive { json!({"tags":["identifier"]}) } else { json!({}) };
            if Connector::of(&data.source).typed() {
                prop["type"] = json!(typed::label(&data.fields[f]));
            }
            props.insert(f.clone(), prop);
        }
        let mut object = json!({"source":data.source, "key":data.key, "properties":props});
        if let Some(http) = &data.http { object["http"] = http.clone(); }
        if !data.links.is_empty() {
            object["links"] = json!(data.links);
        }
        if data.json && data.source.ends_with('/') {
            object["format"] = json!("json");
        }
        for line in serde_norway::to_string(&json!({(name):object}))?.lines() {
            yaml += &format!("  {line}\n");
        }
        if reads.is_none() {
            cases.push(json!({"purpose":"local", "read":format!("{name}.{}",data.key), "expect":"denied"}));
        }
        if !matches!(Connector::of(&data.source), Connector::File | Connector::S3) {
            continue;
        }
        let mut links = false;
        for (other, target) in datasets {
            if name == other {
                continue;
            }
            let via = if target.key == "id" { format!("{}_id", other.to_lowercase()) } else { target.key.clone() };
            let Some(ty) = data.fields.get(&via) else {
                continue;
            };
            let target_type = &target.fields[&target.key];
            let compatible =
                ty == target_type || (ty.is_integer() && target_type.is_integer()) || (ty.is_string() && target_type.is_string());
            if compatible && !data.fields.contains_key(other) {
                println!("Suggested link: {name}.{via} → {other}.{} (matching name and type)", target.key);
                if !links {
                    yaml += "    # links:\n";
                    links = true;
                }
                yaml += &format!("    #   {other}: {{ to: {other}, via: {via} }}\n");
            }
        }
    }
    yaml += &format!("purposes:\n  local:\n    reads: {}\nactions: {{}}\n", serde_json::to_string(reads.unwrap_or_default())?);
    load(&yaml)?;
    Ok((yaml, serde_norway::to_string(&json!({"cases":cases}))?))
}

pub fn ignore_files() -> Result<()> {
    let ignore = Path::new(".gitignore");
    let existing = match std::fs::read_to_string(ignore) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let missing: Vec<_> =
        IGNORED.lines().filter(|pattern| !existing.lines().any(|line| line == *pattern)).collect();
    if !missing.is_empty() && !ignore.is_symlink() {
        let mut file = OpenOptions::new().create(true).append(true).open(ignore)?;
        if !existing.is_empty() && !existing.ends_with('\n') {
            writeln!(file)?;
        }
        writeln!(file, "{}", missing.join("\n"))?;
    }
    Ok(())
}

pub fn starter(playground: bool) -> Result<()> {
    use std::fs;
    if std::env::var_os("DATABASE_URL").is_some() {
        return Err("unset DATABASE_URL before running onto init and onto serve --local".into());
    }
    if fs::read_dir(".")?.next().is_some() {
        return Err("onto init needs an empty directory. To discover existing files use onto init ./data".into());
    }
    let mut listings = String::from("listing_id,price,agent_id\n1,120000,7\n2,150000,7\n");
    let mut agents = String::from("agent_id,name,phone\n7,Ana Pop,private-555-0101\n");
    if playground {
        println!("Playground: clients with the token can edit listing prices.");
        agents.push_str("8,Kim Park,private-555-0102\n9,Sam Roy,private-555-0103\n");
        for i in 3..=12 {
            listings.push_str(&format!("{i},{},{}\n", 150000 + 5000*i, 7 + i%3));
        }
    }
    let files = [
        ("data/Listing.csv", listings.as_str()),
        ("data/Agent.csv", agents.as_str()),
        ("ontology.yaml", "objects:
  Listing:
    source: data/Listing.csv
    key: listing_id
    properties: {listing_id: {}, price: {}, agent_id: {}}
    links: {agent: {to: Agent, via: agent_id}}
  Agent:
    source: data/Agent.csv
    key: agent_id
    properties: {agent_id: {}, name: {}, phone: {tags: [identifier]}}
purposes:
  local:
    reads: [Listing.listing_id, Listing.price, Listing.agent_id, Agent.agent_id, Agent.name]
"),
        ("onto.tests.yaml", "cases:
  - {purpose: local, read: Listing.listing_id, expect: allowed}
  - {purpose: local, read: Agent.name, expect: allowed}
  - {purpose: local, read: Agent.phone, expect: denied}
"),
        (".gitignore", IGNORED),
    ];
    println!("Creating synthetic listings in {}", std::env::current_dir()?.display());
    fs::create_dir("data")?;
    let mut created = Vec::new();
    for (path, contents) in files {
        if let Err(err) = fs::File::create_new(path).and_then(|mut file| {
            created.push(path);
            file.write_all(contents.as_bytes())?;
            let extra = match (path, playground) {
                ("ontology.yaml", false) => "actions: {}\n",
                ("ontology.yaml", true) => r#"actions:
  CorrectPrice:
    on: Listing
    set: [price]
    purposes: [local]
    rules: ["regexp_like(price, '^[0-9]+$') AND try_cast(price AS BIGINT) > 0", "try_cast(price AS BIGINT) < 100000000"]
"#,
                ("onto.tests.yaml", true) => r#"  - {purpose: local, action: CorrectPrice, key: "1", set: {price: "0"}, reason: lower, expect: rule_rejected}
  - {purpose: local, action: CorrectPrice, key: "1", set: {price: "100000000"}, reason: upper, expect: rule_rejected}
  - {purpose: local, action: CorrectPrice, key: "1", set: {price: "125000"}, reason: correction, expect: allowed}
fixtures:
  Listing: [{listing_id: "1", price: "120000", agent_id: "7"}]
"#,
                _ => "",
            };
            file.write_all(extra.as_bytes())
        }) {
            for name in created { let _ = fs::remove_file(name); }
            let _ = fs::remove_dir("data");
            return Err(err.into());
        }
        println!("  {path}");
    }
    println!("Next: onto serve --local\nTry: SELECT listing_id, price FROM listing ORDER BY listing_id LIMIT 2");
    Ok(())
}
