//! Operator-only local publications. Normal queries continue to evaluate live SQL.
use super::*;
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
}

pub fn validate(o: &mut Ontology) -> Result<()> {
    let mut targets = BTreeSet::new();
    for (name, ob) in &mut o.objects {
        match ob.publication.take() {
            None => (),
            Some(Publication::Shared(r)) => ob.materialize = Some(*r),
            Some(Publication::Local(Target { target })) => {
                if o.security.is_some()
                    || ob.sql.is_none()
                    || !target
                        .strip_suffix(".parquet")
                        .is_some_and(|s| s.split('/').all(plain))
                    || !targets.insert(target.to_ascii_lowercase())
                {
                    return Err(format!(
                        "{name}: expected a unique project-relative .parquet target on local SQL"
                    )
                    .into());
                }
                ob.target = Some(target);
            }
        }
    }
    Ok(())
}

fn order<'a>(o: &'a Ontology, ctx: &SessionContext, root: &'a str) -> Result<Vec<&'a str>> {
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
        if let Some(sql) = &o.objects[name].sql {
            let stmt = state.sql_to_statement(sql, &state.config().options().sql_parser.dialect)?;
            for table in state.resolve_table_references(&stmt)? {
                let (dep, _) = o
                    .objects
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(table.table()))
                    .ok_or_else(|| format!("{name}: unknown input {table}"))?;
                todo.push((dep, false));
            }
        }
    }
    Ok(result)
}

fn destination(o: &Ontology, name: &str, target: &str) -> Result<()> {
    let mut dir = std::path::PathBuf::from(".");
    for part in Path::new(target).parent().unwrap().iter() {
        dir.push(part);
        if !dir.try_exists()? {
            fs::create_dir(&dir)?;
        }
        if !dir.symlink_metadata()?.is_dir() {
            return Err("unsafe build directory".into());
        }
    }
    let path = std::env::current_dir()?.join(target);
    for src in o.objects.values().filter_map(|ob| ob.source.as_deref()) {
        if Connector::of(src) == Connector::File
            && let Ok(input) = fs::canonicalize(src.strip_prefix("file://").unwrap_or(src))
            && path.starts_with(input)
        {
            return Err("build target overlaps a source".into());
        }
    }
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
        Ok(m) if !m.is_file() => return Err("unsafe build target".into()),
        _ => (),
    }
    let reader = ParquetRecordBatchReaderBuilder::try_new(File::open(path)?)?;
    if !reader
        .metadata()
        .file_metadata()
        .key_value_metadata()
        .is_some_and(|items| {
            items
                .iter()
                .any(|k| k.key == "onto.object" && k.value.as_deref() == Some(name))
        })
    {
        return Err(format!("{name}: refusing to overwrite unrelated Parquet file").into());
    }
    Ok(())
}

async fn publish(name: &str, target: &str, df: DataFrame) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(Path::new(target).parent().unwrap())?;
    let mut stream = df.execute_stream().await?;
    let mut writer = ArrowWriter::try_new(tmp.as_file_mut(), stream.schema(), None)?;
    writer.append_key_value_metadata(KeyValue::new("onto.object".into(), name.to_owned()));
    while let Some(batch) = stream.try_next().await? {
        writer.write(&batch)?;
    }
    writer.close()?;
    tmp.as_file().sync_all()?;
    tmp.persist(target)?;
    println!("{name}: built {target}");
    Ok(())
}

pub async fn run(o: &Ontology, args: &[&str]) -> Result<()> {
    let [root] = args else {
        return Err("usage: onto build OBJECT".into());
    };
    if !o.objects.get(*root).is_some_and(|ob| ob.target.is_some()) {
        return Err("expected a derived object with materialize.target".into());
    }
    let lock = File::open(".")?;
    lock.try_lock()
        .map_err(|_| "cannot lock project for build")?;
    let ctx = new_ctx();
    let names = order(o, &ctx, root)?;
    let mut inputs = vec![];
    for &name in &names {
        let ob = &o.objects[name];
        if let Some(target) = &ob.target {
            destination(o, name, target)?;
        }
        if ob.source.is_some() {
            inputs.push(name.to_string());
        }
    }
    let store = storage::open().await?;
    for (name, df) in
        build_selected(o, Some(&store), &mut BTreeMap::new(), Some(&inputs), false).await?
    {
        ctx.register_table(name.to_lowercase(), df.into_view())?;
    }
    for name in names {
        let ob = &o.objects[name];
        let Some(sql) = &ob.sql else { continue };
        let df = project_derived(name, ob, ctx.sql_with_options(sql, read_only()).await?)?;
        if let Some(target) = &ob.target {
            publish(name, target, df).await?;
            ctx.register_parquet(name.to_lowercase(), target, ParquetReadOptions::default())
                .await?;
        } else {
            ctx.register_table(name.to_lowercase(), df.into_view())?;
        }
    }
    Ok(())
}
