//! A worksheet is a table of literal values. Row positions never identify records.
use super::*;
use discover::Dataset;
use std::{collections::HashSet, path::Path};

mod excel;
pub use excel::open as open_file;
mod google;

const MAX_BYTES: usize = 16 << 20;
const MAX_CELLS: usize = 500_000;
const MAX_INTEGER: f64 = 9_007_199_254_740_991.;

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

pub fn label(t: &DataType) -> &'static str {
    match t {
        DataType::Int64 => "integer",
        DataType::Float64 => "real",
        DataType::Boolean => "boolean",
        _ => "text",
    }
}

pub fn schema(ob: &Object) -> Result<Arc<Schema>> {
    let mut fields = vec![];
    let mut names = HashSet::new();
    for (name, p) in &ob.properties {
        let t = match p.r#type.as_deref() {
            Some("text") => DataType::Utf8,
            Some("integer") => DataType::Int64,
            Some("real") => DataType::Float64,
            Some("boolean") => DataType::Boolean,
            _ => return Err(format!("set {name} type to text, integer, real or boolean").into()),
        };
        if name == &ob.key && !matches!(t, DataType::Int64 | DataType::Utf8) {
            return Err("spreadsheet key must be text or integer".into());
        }
        if !names.insert(name.to_lowercase()) {
            return Err("duplicate spreadsheet column".into());
        }
        fields.push(Field::new(name, t, true));
    }
    Ok(Arc::new(Schema::new(fields)))
}

#[derive(Default)]
enum Cell {
    #[default]
    Blank,
    Invalid(&'static str),
    Literal(DataType, String),
}
impl Cell {
    fn number(n: f64) -> Self {
        if !n.is_finite() || n.abs() > MAX_INTEGER {
            Self::Invalid("unsafe number")
        } else if n.fract() == 0. {
            Self::Literal(DataType::Int64, (n as i64).to_string())
        } else {
            Self::Literal(DataType::Float64, n.to_string())
        }
    }
}

struct Tab {
    name: String,
    source: String,
    rows: Result<Vec<Vec<Cell>>>,
}

struct Selection<'a> {
    tabs: Vec<&'a str>,
    discovery: bool,
}

impl Selection<'_> {
    fn wants(&self, name: &str, id: &str) -> bool {
        self.tabs.is_empty() || self.tabs.contains(&if self.discovery { name } else { id })
    }
}

struct Table {
    columns: BTreeMap<String, usize>,
    rows: Vec<Vec<Cell>>,
}

impl Table {
    fn parse(rows: Vec<Vec<Cell>>) -> Result<Self> {
        let mut iter = rows.into_iter();
        let mut header = iter.next().ok_or("missing header")?;
        while matches!(header.last(), Some(Cell::Blank)) {
            header.pop();
        }
        if header.is_empty() {
            return Err("expected a header at A1".into());
        }
        let mut columns = BTreeMap::new();
        let mut names = HashSet::new();
        for (i, h) in header.into_iter().enumerate() {
            let Cell::Literal(DataType::Utf8, name) = h else {
                return Err("expected contiguous literal text headers".into());
            };
            if !plain(&name) || !names.insert(name.to_lowercase()) {
                return Err("rename headers to unique plain names".into());
            }
            columns.insert(name, i);
        }
        let mut rows = vec![];
        for row in iter {
            if let Some(last) = row.iter().rposition(|v| !matches!(v, Cell::Blank)) {
                if last >= columns.len() {
                    return Err("populated column without header".into());
                }
                rows.push(row);
            }
        }
        if rows.len().saturating_mul(columns.len()) > MAX_CELLS {
            return Err("worksheet too large".into());
        }
        Ok(Self { columns, rows })
    }

    fn column(&self, i: usize) -> impl Iterator<Item = &Cell> {
        self.rows.iter().map(move |r| r.get(i).unwrap_or(&Cell::Blank))
    }

    fn infer(&self, i: usize) -> std::result::Result<DataType, &'static str> {
        let mut ty = None;
        for v in self.column(i) {
            match v {
                Cell::Blank => (),
                Cell::Invalid(reason) => return Err(reason),
                Cell::Literal(t, _) => match &ty {
                    None => ty = Some(t.clone()),
                    Some(old) if t == old => (),
                    Some(old) if t.is_numeric() && old.is_numeric() => ty = Some(DataType::Float64),
                    _ => return Err("mixed types"),
                },
            }
        }
        ty.ok_or("empty column")
    }

    fn unique(&self, i: usize) -> bool {
        let mut seen = HashSet::new();
        self.column(i).all(
            |v| matches!(v,Cell::Literal(DataType::Utf8|DataType::Int64,s) if !s.trim().is_empty() && seen.insert(s)),
        )
    }

    fn inspect(self, name: &str, source: String, key: Option<&str>) -> Result<Dataset> {
        if self.rows.is_empty() {
            return Err("no data to verify a key".into());
        }
        let mut data = Dataset { source, ..Default::default() };
        let mut candidates = vec![];
        for (field, &i) in &self.columns {
            match self.infer(i) {
                Ok(t) => {
                    if self.unique(i) {
                        candidates.push(field.as_str());
                    }
                    data.fields.insert(field.clone(), t);
                }
                Err(reason) => eprintln!("Skipped {name}.{field}: {reason}"),
            }
        }
        println!("{name}: verified candidates {candidates:?}");
        let mut ids = candidates.iter().copied().filter(|f| f.to_lowercase().ends_with("_id"));
        let selected = key
            .or_else(|| candidates.iter().copied().find(|f| f.eq_ignore_ascii_case("id")))
            .or_else(|| ids.next().filter(|_| ids.next().is_none()));
        data.key = selected
            .filter(|f| candidates.contains(f))
            .ok_or_else(|| format!("retry with {name}=<verified key>"))?
            .into();
        println!("{name}: selected key {}", data.key);
        Ok(data)
    }

    fn batch(&self, ob: &Object) -> Result<RecordBatch> {
        let schema = schema(ob)?;
        let mut cols = vec![];
        for field in schema.fields() {
            let name = field.name();
            let &i = self.columns.get(name).ok_or_else(|| format!("missing column {name}"))?;
            if name == &ob.key && !self.unique(i) {
                return Err(format!("blank, ambiguous or invalid key {name}").into());
            }
            let mut values = vec![];
            for v in self.column(i) {
                values.push(match v {
                    Cell::Blank => None,
                    Cell::Literal(t, s)
                        if t == field.data_type()
                            || (*t == DataType::Int64 && field.data_type() == &DataType::Float64) =>
                    {
                        serve::limits::reserve(64 + 2 * s.len())?;
                        Some(s.clone())
                    }
                    _ => {
                        return Err(
                            format!("incompatible cell in {name}, check literal values and declared type").into()
                        );
                    }
                });
            }
            cols.push(values);
        }
        postgres::cast(cols, schema)
    }
}

async fn read(dir: &Path, base: &str, selection: Selection<'_>) -> Result<Vec<Tab>> {
    if let Some(file) = base.strip_prefix("xlsx://./") {
        excel::read(dir, file, &selection)
    } else {
        google::read(base.strip_prefix("sheets://").ok_or("invalid sheet alias")?, &selection).await
    }
}

pub async fn discover(input: &str, mut args: &[&str]) -> Result<BTreeMap<String, Dataset>> {
    let base = if input.starts_with("sheets:") {
        source(&format!("{input}/0"))?;
        input.to_owned()
    } else {
        let base = format!("xlsx://./{}", input.strip_prefix("./").unwrap_or(input));
        source(&format!("{base}#Tab"))?;
        base
    };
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
    let selection = Selection { tabs: tabs.clone(), discovery: true };
    for tab in read(Path::new("."), &base, selection).await? {
        let name = tab.name;
        let key = overrides.remove(name.as_str());
        let result = tab.rows.and_then(Table::parse).and_then(|t| t.inspect(&name, tab.source, key));
        match result {
            Ok(d) => {
                if data.insert(name, d).is_some() {
                    return Err("duplicate worksheet".into());
                }
            }
            Err(e) if !tabs.is_empty() || key.is_some() => {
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
pub async fn batches<'a>(
    dir: &Path,
    objects: impl Iterator<Item = (&'a str, &'a Object)>,
) -> Result<BTreeMap<String, RecordBatch>> {
    let mut books = BTreeMap::<_, Vec<_>>::new();
    for (name, ob) in objects {
        if let Some(s) = ob.source.as_deref().filter(|s| matches(s)) {
            let (base, id) = source(s)?;
            books.entry(base).or_default().push((name, ob, id));
        }
    }
    let mut out = BTreeMap::new();
    for (base, group) in books {
        let tabs = group.iter().map(|g| g.2).collect();
        let root = group[0].1.snapshot_root.as_deref().unwrap_or(dir);
        let mut tables = BTreeMap::new();
        for tab in read(root, base, Selection { tabs, discovery: false }).await? {
            if tables.insert(tab.source, Table::parse(tab.rows?)?).is_some() {
                return Err("ambiguous worksheet".into());
            }
        }
        for (name, ob, _) in group {
            let t = tables
                .get(ob.source.as_ref().unwrap())
                .ok_or_else(|| format!("{name}: worksheet missing or hidden"))?;
            out.insert(name.to_owned(), t.batch(ob).map_err(|e| format!("{name}: {e}"))?);
        }
    }
    Ok(out)
}
