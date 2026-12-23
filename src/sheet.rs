//! A worksheet is a table of literal values. Row positions never identify records.
use super::*;
use discover::Dataset;
use std::{collections::HashSet, path::Path};

mod excel;
pub use excel::open as open_file;
mod google;

const MAX_BYTES: usize = 16 << 20;
use typed::{Cell, Table, MAX_CELLS};

pub fn matches(s: &str) -> bool {
    s.starts_with("xlsx:") || s.starts_with("sheets:")
}

pub fn source(s: &str) -> Result<(&str, &str)> {
    if let Some((base, title)) = s.split_once('#')
        && let Some(file) = base.strip_prefix("xlsx://./")
        && file.ends_with(".xlsx")
        && plain(title)
        && !file.contains(['?', '%', '\\', ':', '*', '[', ']'])
        && !file.chars().any(char::is_control)
        && file.split('/').all(|p| !matches!(p, "" | "." | "..") && !p.eq_ignore_ascii_case(".onto"))
    {
        return Ok((base, title));
    }
    if let Some((base, id)) = s.rsplit_once('/')
        && base.strip_prefix("sheets://").is_some_and(postgres::valid_alias)
        && id.parse::<u32>().is_ok_and(|n| n <= i32::MAX as u32 && n.to_string() == id)
    {
        return Ok((base, id));
    }
    Err("expected xlsx://./FILE.xlsx#Tab or sheets://alias/tab_id".into())
}

pub fn file(s: &str) -> Option<&str> {
    source(s).ok()?.0.strip_prefix("xlsx://./")
}

struct Tab {
    name: String,
    source: String,
    rows: Result<Vec<Vec<Cell>>>,
}

struct Selection<'a> {
    tabs: Vec<&'a str>,
    discovery: bool,
    guided: bool,
}

impl Selection<'_> {
    fn wants(&self, name: &str, id: &str) -> bool {
        self.tabs.is_empty() || self.tabs.contains(&if self.discovery { name } else { id })
    }
}

async fn read(dir: &Path, base: &str, selection: Selection<'_>) -> Result<Vec<Tab>> {
    if let Some(file) = base.strip_prefix("xlsx://./") {
        excel::read(dir, file, &selection)
    } else {
        google::read(base.strip_prefix("sheets://").ok_or("invalid sheet alias")?, &selection).await
    }
}

fn base(input: &str) -> Result<String> {
    let base = if input.starts_with("sheets:") {
        source(&format!("{input}/0"))?;
        input.to_owned()
    } else {
        let base = format!("xlsx://./{}", input.strip_prefix("./").unwrap_or(input));
        source(&format!("{base}#Tab"))?;
        base
    };
    Ok(base)
}

pub async fn guided(input: &str, gid: Option<&str>) -> Result<BTreeMap<String, (String, Table)>> {
    let base = base(input)?;
    let selection = Selection { tabs: gid.into_iter().collect(), discovery: gid.is_none(), guided: true };
    eprintln!("Hidden rows and columns are included.");
    let mut out = BTreeMap::new();
    for tab in read(Path::new("."), &base, selection).await? {
        if !plain(&tab.name) { return Err("unsupported tab name".into()); }
        let table = Table::parse(tab.rows?, Some(&tab.name))?;
        if out.insert(tab.name, (tab.source,table)).is_some() { return Err("duplicate tab".into()); }
    }
    if out.is_empty() { return Err("missing, hidden or unsupported worksheet".into()); }
    Ok(out)
}

pub async fn discover(input: &str, mut args: &[&str]) -> Result<BTreeMap<String, Dataset>> {
    let base = base(input)?;
    let mut tabs = vec![];
    while let ["--sheet", name, rest @ ..] = args {
        if !plain(name) || tabs.contains(name) {
            return Err("expected a unique plain worksheet name".into());
        }
        tabs.push(*name);
        args = rest;
    }
    let mut overrides = BTreeMap::new();
    for arg in args {
        let (name, key) = arg.split_once('=').ok_or("expected --sheet NAME then Object=key")?;
        if overrides.insert(name, key).is_some() {
            return Err("duplicate key selection".into());
        }
    }
    eprintln!("Hidden rows and columns are included. Confirm permanent keys before enabling corrections.");
    let mut data = BTreeMap::new();
    let selection = Selection { tabs: tabs.clone(), discovery: true, guided: false };
    let worksheets = read(Path::new("."), &base, selection).await?;
    let single = worksheets.len() == 1;
    for tab in worksheets {
        let name = tab.name;
        let key = overrides.remove(name.as_str());
        let result = tab.rows.and_then(|rows| Table::parse(rows, Some(&name))).and_then(|t| t.inspect(&name, tab.source, key));
        match result {
            Ok(d) => {
                if data.insert(name, d).is_some() {
                    return Err("duplicate worksheet".into());
                }
            }
            Err(e) if single || !tabs.is_empty() || key.is_some() => {
                return Err(format!("{name}: {e}").into());
            }
            Err(e) => eprintln!("Skipped {name}: {e}"),
        }
    }
    if !overrides.is_empty() || tabs.iter().any(|n| !data.contains_key(*n)) {
        return Err("missing, hidden or invalid worksheet selection".into());
    }
    Ok(data)
}

// Group by workbook so a join cannot mix two responses from the same spreadsheet.
pub async fn tables<'a>(
    dir: &Path,
    objects: impl Iterator<Item = (&'a str, &'a Object)>,
) -> Result<BTreeMap<String, Table>> {
    let mut books = BTreeMap::<_, Vec<_>>::new();
    for (_, ob) in objects {
        if let Some(s) = ob.source.as_deref().filter(|s| matches(s)) {
            let (base, id) = source(s)?;
            books.entry(base).or_default().push((ob, id));
        }
    }
    let mut out = BTreeMap::new();
    for (base, group) in books {
        let tabs = group.iter().map(|g| g.1).collect();
        let root = group[0].0.snapshot_root.as_deref().unwrap_or(dir);
        for tab in read(root, base, Selection { tabs, discovery: false, guided: false }).await? {
            if out.insert(tab.source, Table::parse(tab.rows?, None)?).is_some() {
                return Err("ambiguous worksheet".into());
            }
        }
    }
    Ok(out)
}

pub async fn batches<'a>(
    dir: &Path,
    objects: impl Iterator<Item = (&'a str, &'a Object)> + Clone,
) -> Result<BTreeMap<String, RecordBatch>> {
    let tables = tables(dir, objects.clone()).await?;
    let mut out = BTreeMap::new();
    for (name, ob) in objects {
        if let Some(path) = ob.source.as_deref().filter(|s| matches(s)) {
            let t = tables.get(path).ok_or_else(|| format!("{name}: worksheet missing or hidden"))?;
            out.insert(name.to_owned(), t.batch(ob).map_err(|e| format!("{name}: {e}"))?);
        }
    }
    Ok(out)
}

pub fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
