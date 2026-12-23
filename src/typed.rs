//! Shared literal column contract for spreadsheets and HTTP collections.
use super::*;
use discover::Dataset;
use std::collections::HashSet;

pub const MAX_CELLS: usize = 500_000;
const MAX_INTEGER: f64 = 9_007_199_254_740_991.;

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
            return Err("record key must be text or integer".into());
        }
        if !names.insert(name.to_lowercase()) {
            return Err("duplicate column".into());
        }
        fields.push(Field::new(name, t, true));
    }
    Ok(Arc::new(Schema::new(fields)))
}

#[derive(Default)]
pub enum Cell {
    #[default]
    Blank,
    Invalid(&'static str),
    Literal(DataType, String),
}
impl Cell {
    pub fn number(n: f64) -> Self {
        if !n.is_finite() || n.abs() > MAX_INTEGER {
            Self::Invalid("unsafe number")
        } else if n.fract() == 0. {
            Self::Literal(DataType::Int64, (n as i64).to_string())
        } else {
            Self::Literal(DataType::Float64, n.to_string())
        }
    }
}

pub struct Table {
    pub columns: BTreeMap<String, usize>,
    pub rows: Vec<Vec<Cell>>,
}

impl Table {
    pub fn parse(rows: Vec<Vec<Cell>>, discovery: Option<&str>) -> Result<Self> {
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
            let name = if plain(&name) {
                name
            } else {
                let field = name.split_whitespace().collect::<Vec<_>>().join("_");
                if !plain(&field) {
                    return Err(format!(
                        "column {} needs a text header using letters, digits, spaces, _ or -",
                        i + 1
                    )
                    .into());
                }
                if let Some(sheet) = discovery {
                    println!("{sheet}: column {} maps to {field}", i + 1);
                }
                field
            };
            if !names.insert(name.to_ascii_lowercase()) {
                return Err(format!(
                    "column {} duplicates another header after normalization. Rename one of them",
                    i + 1
                )
                .into());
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

    pub fn infer(&self, i: usize) -> std::result::Result<DataType, &'static str> {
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

    pub fn unique(&self, i: usize) -> bool {
        let mut seen = HashSet::new();
        self.column(i).all(
            |v| matches!(v,Cell::Literal(DataType::Utf8|DataType::Int64,s) if !s.trim().is_empty() && seen.insert(s)),
        )
    }

    pub fn profile(&self, name: &str, source: String) -> Result<(Dataset, Vec<&str>)> {
        if self.rows.is_empty() {
            return Err("no data to verify a key".into());
        }
        let mut data = Dataset {
            source,
            ..Default::default()
        };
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
        Ok((data, candidates))
    }

    pub fn inspect(self, name: &str, source: String, key: Option<&str>) -> Result<Dataset> {
        let (mut data, candidates) = self.profile(name, source)?;
        if candidates.is_empty() {
            return Err(
                "no unique, nonblank text or integer column. Add a permanent id column with a distinct value per row"
                    .into(),
            );
        }
        let mut ids = candidates.iter().copied().filter(|f| f.to_lowercase().ends_with("_id"));
        let selected = key
            .or_else(|| candidates.iter().copied().find(|f| f.eq_ignore_ascii_case("id")))
            .or_else(|| ids.next().filter(|_| ids.next().is_none()));
        data.key = selected
            .filter(|f| candidates.contains(f))
            .ok_or_else(|| {
                let choices = candidates.iter().map(|f| format!("{name}={f}")).collect::<Vec<_>>().join(" or ");
                format!("choose a permanent key. Retry with {choices}. These columns are unique now. If their values can change, add a stable id column")
            })?
            .into();
        println!("{name}: verified candidates {candidates:?}");
        println!("{name}: selected key {}", data.key);
        Ok(data)
    }

    pub fn batch(&self, ob: &Object) -> Result<RecordBatch> {
        let schema = schema(ob)?;
        let mut cols = vec![];
        for field in schema.fields() {
            let name = field.name();
            let &i = self.columns.get(name).ok_or_else(|| format!("missing column {name}"))?;
            if name == &ob.key && !ob.discovery_scan && !self.unique(i) {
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
                            format!("incompatible cell in {name}, check literal values and declared type").into(),
                        );
                    }
                });
            }
            cols.push(values);
        }
        postgres::cast(cols, schema)
    }
}
