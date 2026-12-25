//! Operator-only local publications. Normal queries continue to evaluate live SQL.
use super::*;
mod database;
mod s3;
use datafusion::parquet::{
    arrow::{ArrowWriter, arrow_reader::ParquetRecordBatchReaderBuilder},
    file::metadata::KeyValue,
};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::Path,
};

#[derive(Deserialize)]
#[serde(untagged)]
pub enum Publication {
    Local(Target),
    Shared(Box<materialize::Rule>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    target: String,
    #[serde(default)]
    merge: bool,
    #[serde(default, deserialize_with = "security::required_if_present")]
    replace_partitions: Option<String>,
}

pub fn validate(o: &mut Ontology) -> Result<()> {
    let mut targets = BTreeSet::new();
    let sources: Vec<_> = o
        .objects
        .values()
        .filter_map(|ob| ob.source.clone())
        .collect();
    for (name, ob) in &mut o.objects {
        match ob.publication.take() {
            None => (),
            Some(Publication::Shared(r)) => ob.materialize = Some(*r),
            Some(Publication::Local(Target {
                target,
                merge,
                replace_partitions,
            })) => {
                if merge && replace_partitions.is_some()
                    || replace_partitions
                        .as_ref()
                        .is_some_and(|p| !ob.properties.contains_key(p))
                {
                    return Err(format!(
                        "{name}: choose merge or replace_partitions on a declared column"
                    )
                    .into());
                }
                ob.replace_on = if merge {
                    Some(ob.key.clone())
                } else {
                    replace_partitions
                };
                if o.security.is_some()
                    || ob.sql.is_none()
                    || !targets.insert(target.to_ascii_lowercase())
                {
                    return Err(
                        format!("{name}: expected a unique build target on local SQL").into(),
                    );
                }
                if Connector::of(&target).database() {
                    database::Table::parse(&target)?;
                    if sources.iter().any(|src| {
                        src.eq_ignore_ascii_case(&target)
                            || target.starts_with("sqlite:")
                                && src
                                    .split('#')
                                    .next()
                                    .unwrap()
                                    .eq_ignore_ascii_case(target.split('#').next().unwrap())
                    }) {
                        return Err("database target overlaps a source".into());
                    }
                } else if target.starts_with("s3://") {
                    s3::location(&target)?;
                    if sources
                        .iter()
                        .any(|src| src == &target || src.ends_with('/') && target.starts_with(src))
                    {
                        return Err("S3 target overlaps a source".into());
                    }
                } else if !target
                    .strip_suffix(".parquet")
                    .is_some_and(|s| s.split('/').all(plain))
                {
                    return Err("expected project-relative .parquet target".into());
                }
                ob.target = Some(target);
            }
        }
    }
    Ok(())
}

pub(crate) fn order<'a>(objects: &'a BTreeMap<String, Object>, ctx: &SessionContext, root: &'a str) -> Result<Vec<&'a str>> {
    let state = ctx.state();
    let mut todo = vec![(root, false)];
    let mut visiting = BTreeSet::new();
    let mut done = BTreeSet::new();
    let mut result = vec![];
    while let Some((name, exit)) = todo.pop() {
        if done.contains(name) {
            continue;
        }
        if exit {
            visiting.remove(name);
            done.insert(name);
            result.push(name);
            continue;
        }
        if !visiting.insert(name) {
            return Err(format!("dependency cycle at {name}").into());
        }
        todo.push((name, true));
        if let Some(sql) = &objects[name].sql {
            let stmt = state.sql_to_statement(sql, &state.config().options().sql_parser.dialect)?;
            for table in state.resolve_table_references(&stmt)? {
                if state.table_functions().contains_key(table.table())
                    && !objects
                        .keys()
                        .any(|n| n.eq_ignore_ascii_case(table.table()))
                {
                    continue;
                }
                let (dep, _) = objects
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(table.table()))
                    .ok_or_else(|| format!("{name}: unknown input {table}"))?;
                todo.push((dep, false));
            }
        }
    }
    Ok(result)
}

enum Sink {
    File,
    S3(s3::Upload),
    Database(Box<database::Writer>),
    Staged,
    Missing,
}

async fn prepare(
    o: &Ontology,
    name: &str,
    target: &str,
    check: bool,
    df: &DataFrame,
    writers: &mut BTreeMap<String, Box<database::Writer>>,
) -> Result<(Sink, Option<String>)> {
    if Connector::of(target).database() {
        let (writer, saved) = database::prepare(target, name, &o.objects[name], df, check, writers.remove(database::group(target))).await?;
        return Ok((
            writer.map_or(Sink::Missing, |w| Sink::Database(Box::new(w))),
            saved,
        ));
    }
    if target.starts_with("s3://") {
        let (upload, saved) = s3::prepare(name, target).await?;
        Ok((Sink::S3(upload), saved))
    } else {
        Ok((Sink::File, destination(o, name, target, check)?))
    }
}

fn destination(o: &Ontology, name: &str, target: &str, check: bool) -> Result<Option<String>> {
    let mut dir = std::path::PathBuf::from(".");
    for part in Path::new(target).parent().unwrap().iter() {
        dir.push(part);
        if !dir.try_exists()? {
            if check {
                return Ok(None);
            }
            fs::create_dir(&dir)?;
        }
        if !dir.symlink_metadata()?.is_dir() {
            return Err("unsafe build directory".into());
        }
    }
    let path = std::env::current_dir()?.join(target);
    for src in o.objects.values().filter_map(|ob| ob.source.as_deref()) {
        if Connector::of(src) != Connector::File {
            continue;
        }
        let src = src.strip_prefix("file://").unwrap_or(src);
        if Path::new(target) == Path::new(src)
            || fs::canonicalize(src).is_ok_and(|input| path.starts_with(input))
        {
            return Err("build target overlaps a source".into());
        }
    }
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(m) if !m.is_file() => return Err("unsafe build target".into()),
        _ => (),
    }
    let reader = ParquetRecordBatchReaderBuilder::try_new(File::open(path)?)?;
    let metadata = reader.metadata().file_metadata().key_value_metadata();
    let value = |key: &str| metadata?.iter().find(|k| k.key == key)?.value.as_deref();
    if value("onto.object") != Some(name) {
        return Err(format!("{name}: refusing to overwrite unrelated Parquet file").into());
    }
    Ok(value("onto.inputs").map(str::to_owned))
}

// A remote scan has no reliable local change token. Never assume it is unchanged.
async fn signature(o: &Ontology, store: &Store, deps: &[&str]) -> Result<Option<String>> {
    let mut parts = vec![env!("CARGO_PKG_VERSION").to_owned()];
    for &name in deps {
        let ob = &o.objects[name];
        parts.push(serde_json::to_string(&(
            name,
            &ob.sql,
            &ob.sql_file,
            &ob.replace_on,
            &ob.target,
            &ob.source,
            &ob.format,
            &ob.key,
            ob.properties.keys().collect::<Vec<_>>(),
        ))?);
        if let Some(src) = &ob.source {
            if Connector::of(src) != Connector::File || src.contains("://") {
                return Ok(None);
            }
            parts.push(status::local_input(src).await?);
            parts.push(temporal::hash(&serde_json::to_vec(
                &store.latest(name).await?,
            )?));
        }
    }
    Ok(Some(temporal::hash(&serde_json::to_vec(&parts)?)))
}

async fn write_file(
    name: &str,
    target: &str,
    df: DataFrame,
    signature: Option<&str>,
) -> Result<tempfile::NamedTempFile> {
    let mut tmp = if target.contains("://") {
        tempfile::NamedTempFile::new()?
    } else {
        tempfile::NamedTempFile::new_in(Path::new(target).parent().unwrap())?
    };
    let mut stream = df.execute_stream().await?;
    let mut writer = ArrowWriter::try_new(tmp.as_file_mut(), stream.schema(), None)?;
    writer.append_key_value_metadata(KeyValue::new("onto.object".into(), name.to_owned()));
    if let Some(sig) = signature {
        writer.append_key_value_metadata(KeyValue::new("onto.inputs".into(), sig.to_owned()));
    }
    while let Some(batch) = stream.try_next().await? {
        writer.write(&batch)?;
    }
    writer.close()?;
    tmp.as_file().sync_all()?;
    Ok(tmp)
}

async fn ensure_unchanged(o: &Ontology, store: &Store, name: &str, deps: &[&str], before: &Option<String>) -> Result<()> {
    for dep in deps {
        let input = &o.objects[*dep];
        if let Some(file) = &input.sql_file
            && Some(&read_sql(Path::new("."), file)?) != input.sql.as_ref()
        {
            return Err(format!("{dep}: SQL changed during build").into());
        }
    }
    if &signature(o, store, deps).await? != before
        || temporal::hash(&fs::read("ontology.yaml")?) != o.revision
    {
        return Err(format!("{name}: inputs changed during build").into());
    }
    Ok(())
}

pub async fn run(mut ontology: Ontology, args: &[&str], user: &str) -> Result<()> {
    let mut writers = BTreeMap::new();
    let result = execute(&mut ontology, args, user, &mut writers).await;
    for writer in writers.values_mut() {
        writer.discard().await;
    }
    result
}

async fn execute(o: &mut Ontology, args: &[&str], user: &str, writers: &mut BTreeMap<String, Box<database::Writer>>) -> Result<()> {
    let (root, mode) = match args {
        ["--plan"] => ("--all", "--plan"),
        [name] => (*name, ""),
        [name, flag @ ("--check" | "--full" | "--plan" | "--verify")] => (*name, *flag),
        ["--plan", name] => (*name, "--plan"),
        _ => return Err("usage: onto build OBJECT|--all [--plan|--check|--full|--verify]".into()),
    };
    let plan = mode == "--plan";
    let check = plan || mode == "--check";
    let full = mode == "--full";
    let verify = mode == "--verify";
    let mut pending = vec![];
    let roots = o
        .objects
        .iter()
        .filter(|(n, ob)| ob.target.is_some() && (root == "--all" || n.as_str() == root));
    let lock = File::open(".")?;
    lock.try_lock()
        .map_err(|_| "cannot lock project for build")?;
    let ctx = new_ctx();
    let mut seen = BTreeSet::new();
    let mut names = vec![];
    for (n, _) in roots {
        names.extend(
            order(&o.objects, &ctx, n)?
                .into_iter()
                .filter(|dep| seen.insert(*dep)),
        );
    }
    if names.is_empty() {
        return Err("expected a derived object with materialize.target".into());
    }
    let mut inputs = vec![];
    let mut targets = BTreeMap::new();
    let store = storage::open().await?;
    for &name in &names {
        let ob = &o.objects[name];
        if ob.target.is_some() {
            let deps = order(&o.objects, &ctx, name)?;
            let before = signature(o, &store, &deps).await?;
            targets.insert(name, (deps, before));
        }
        if ob.source.is_some() {
            inputs.push(name.to_string());
        }
    }
    let mut staged = vec![];
    let mut stale = BTreeSet::new();
    for (name, df) in
        build_selected(o, Some(&store), &mut BTreeMap::new(), Some(&inputs), false).await?
    {
        ctx.register_table(name.to_lowercase(), df.into_view())?;
    }
    for name in names {
        let ob = &o.objects[name];
        if plan && ob.target.is_none() {
            println!(
                "{name}: {}",
                if ob.sql.is_none() {
                    "source"
                } else {
                    "virtual"
                }
            );
        }
        let Some(sql) = &ob.sql else { continue };
        let df = project_derived(name, ob, ctx.sql_with_options(sql, read_only()).await?)?;
        if let Some(target) = &ob.target {
            let (deps, before) = targets.remove(name).unwrap();
            let downstream = targets.values().any(|(deps, _)| deps.contains(&name));
            let (mut sink, saved) = prepare(o, name, target, check, &df, writers).await?;
            let deterministic = temporal::deterministic(df.logical_plan()).is_ok();
            let reusable =
                deterministic && before.is_some() && !deps.iter().any(|d| stale.contains(d));
            if !verify && !full && reusable && saved == before {
                println!("{name}: fresh {target}");
                if !matches!(sink, Sink::File) {
                    if ob.replace_on.is_some() && !check && downstream {
                        let prior = previous(&mut sink, target, df.schema().inner().clone())
                            .await?
                            .ok_or("missing incremental target")?;
                        let saved = read_staged(prior.path()).await?;
                        ctx.register_table(name.to_lowercase(), saved.into_view())?;
                        staged.push(prior);
                    } else {
                        ctx.register_table(name.to_lowercase(), df.into_view())?;
                    }
                    continue;
                }
            } else {
                stale.insert(name);
                if check {
                    println!("{name}: stale {target}");
                    ctx.register_table(name.to_lowercase(), df.into_view())?;
                    continue;
                }
                let stamp = if deterministic {
                    before.as_deref()
                } else {
                    None
                };
                let schema = df.schema().inner().clone();
                let mut tmp = write_file(name, target, df, stamp).await?;
                if let Some(field) = &ob.replace_on {
                    let incoming = read_staged(tmp.path()).await?;
                    let schema = incoming.schema().inner().clone();
                    if !full
                        && !matches!(sink, Sink::Database(_))
                        && let Some(old) = previous(&mut sink, target, schema.clone()).await?
                    {
                        let prior = read_staged(old.path()).await?;
                        if !schema
                            .fields()
                            .iter()
                            .map(|f| (f.name(), f.data_type()))
                            .eq(prior
                                .schema()
                                .fields()
                                .iter()
                                .map(|f| (f.name(), f.data_type())))
                        {
                            return Err(
                                "incremental schema changed, rebuild from complete inputs".into()
                            );
                        }
                        let session = new_ctx();
                        session.register_table("prior", prior.into_view())?;
                        session.register_table("incoming", incoming.into_view())?;
                        let combined=session.sql(&format!(r#"SELECT p.* FROM prior p LEFT ANTI JOIN incoming i ON p."{field}" = i."{field}" UNION ALL SELECT * FROM incoming"#)).await?;
                        tmp = write_file(name, target, combined, stamp).await?;
                    }
                    if !valid_keys(read_staged(tmp.path()).await?, &ob.key, field).await? {
                        return Err(format!("{name}: duplicate key or null key/partition").into());
                    }
                }
                if verify {
                    if let Sink::Database(writer) = sink {
                        let writer = writers.entry(database::group(target).to_owned()).or_insert(writer);
                        writer.stage(tmp.path(), stamp, ob.replace_on.as_deref()).await?;
                        tmp = tempfile::NamedTempFile::new()?;
                        writer.export(tmp.as_file_mut(), schema).await?;
                        sink = Sink::Staged;
                    }
                    let candidate = read_staged(tmp.path()).await?;
                    ctx.register_table(name.to_lowercase(), candidate.clone().into_view())?;
                    o.candidates.insert(name.to_owned(), candidate);
                    pending.push((name, sink, tmp, stamp.map(str::to_owned), deps, before));
                    continue;
                }
                ensure_unchanged(o, &store, name, &deps, &before).await?;
                let local = matches!(sink, Sink::File);
                match sink {
                    Sink::File => {}
                    Sink::Database(mut writer) => {
                        let field = ob.replace_on.as_deref().filter(|_| !full);
                        writer.publish(tmp.path(), stamp, field).await?;
                        if downstream && field.is_some() {
                            tmp = tempfile::NamedTempFile::new()?;
                            writer.export(tmp.as_file_mut(), schema).await?;
                        }
                    }
                    Sink::S3(upload) => upload.publish(name, tmp.path(), stamp).await?,
                    Sink::Missing | Sink::Staged => return Err("missing build writer".into()),
                }
                if local {
                    tmp.persist(target)?;
                } else {
                    if downstream {
                        ctx.register_parquet(
                            name.to_lowercase(),
                            tmp.path().to_str().ok_or("invalid staging path")?,
                            ParquetReadOptions::default().file_extension(""),
                        )
                        .await?;
                        staged.push(tmp);
                    }
                    println!("{name}: built {target}");
                    continue;
                }
                println!("{name}: built {target}");
            }
            ctx.register_parquet(name.to_lowercase(), target, ParquetReadOptions::default())
                .await?;
        } else {
            ctx.register_table(name.to_lowercase(), df.into_view())?;
        }
    }
    if verify {
        test(o, user).await?;
        if Path::new("onto.metrics.yaml").try_exists()? {
            metrics::suite(o, user, "onto.metrics.yaml", false).await?;
        }
        for (name, _, _, _, deps, before) in &pending {
            ensure_unchanged(o, &store, name, deps, before).await?;
        }
        let mut committed = BTreeSet::new();
        for (name, sink, tmp, stamp, _, _) in pending {
            let target = o.objects[name].target.as_deref().unwrap();
            match sink {
                Sink::File => { tmp.persist(target)?; }
                Sink::S3(upload) => upload.publish(name, tmp.path(), stamp.as_deref()).await?,
                Sink::Staged => {
                    let group = database::group(target);
                    if committed.insert(group) {
                        writers.get_mut(group).ok_or("missing staged database writer")?.commit().await?;
                    }
                }
                Sink::Missing | Sink::Database(_) => unreachable!(),
            }
            println!("{name}: verified and built {target}");
        }
    }
    if check && !plan && !stale.is_empty() {
        return Err("build required".into());
    }
    Ok(())
}

pub async fn test(o: &Ontology, user: &str) -> Result<()> {
    let db = storage::open().await?;
    let mut failed = false;
    let mut checked = false;
    for (name, df) in build_objects(o, Some(&db), &mut BTreeMap::new()).await? {
        let ob = &o.objects[name];
        if ob.sql.is_none() {
            continue;
        }
        checked = true;
        let valid = valid_keys(df, &ob.key, ob.replace_on.as_deref().unwrap_or(&ob.key)).await?;
        println!("{name} key {}", if valid { "pass" } else { "fail" });
        failed |= !valid;
    }
    if !checked {
        return Err("no SQL transforms".into());
    }
    if Path::new("onto.transforms.yaml").try_exists()? {
        metrics::suite(o, user, "onto.transforms.yaml", false).await?;
    }
    if failed {
        return Err("transform key checks failed".into());
    }
    Ok(())
}

async fn valid_keys(df: DataFrame, key: &str, partition: &str) -> Result<bool> {
    let ctx = new_ctx();
    ctx.register_table("output", df.into_view())?;
    let sql = format!(
        r#"SELECT 1 FROM output GROUP BY "{key}" HAVING "{key}" IS NULL OR count(*)>1 OR count("{partition}")=0 LIMIT 1"#
    );
    Ok(ctx
        .sql(&sql)
        .await?
        .collect()
        .await?
        .iter()
        .all(|b| b.num_rows() == 0))
}

async fn read_staged(path: &Path) -> Result<DataFrame> {
    Ok(new_ctx()
        .read_parquet(
            path.to_str().ok_or("invalid staging path")?,
            ParquetReadOptions::default().file_extension(""),
        )
        .await?)
}

async fn previous(
    sink: &mut Sink,
    target: &str,
    schema: Arc<Schema>,
) -> Result<Option<tempfile::NamedTempFile>> {
    let mut tmp = tempfile::NamedTempFile::new()?;
    let exists = match sink {
        Sink::File if Path::new(target).try_exists()? => {
            std::io::copy(&mut File::open(target)?, tmp.as_file_mut())?;
            true
        }
        Sink::S3(upload) => upload.download(tmp.as_file_mut()).await?,
        Sink::Database(writer) => writer.export(tmp.as_file_mut(), schema).await?,
        _ => false,
    };
    Ok(exists.then_some(tmp))
}
