use super::*;
use roxmltree::{Document, Node, ParsingOptions};
use std::{
    fs::File,
    io::{Cursor, Read},
    os::unix::fs::MetadataExt,
};
use zip::ZipArchive;

pub fn open(dir: &Path, file: &str) -> Result<File> {
    let root = dir.canonicalize()?;
    let path = root.join(file);
    let before = path.metadata()?;
    if !before.is_file() || before.nlink() != 1 || path.canonicalize()? != path || before.len() > MAX_BYTES as u64 {
        return Err("expected a regular project workbook without links, up to 16 MiB".into());
    }
    let f = File::open(&path)?;
    let meta = f.metadata()?;
    if meta.nlink() != 1 || (before.dev(), before.ino()) != (meta.dev(), meta.ino()) || path.canonicalize()? != path {
        return Err("workbook changed".into());
    }
    Ok(f)
}

pub(super) fn read(dir: &Path, file: &str, selection: &Selection) -> Result<Vec<Tab>> {
    let f = open(dir, file)?;
    let before = f.metadata()?;
    serve::limits::reserve(before.len() as usize)?;
    let mut bytes = vec![];
    f.take(before.len() + 1).read_to_end(&mut bytes)?;
    let after = open(dir, file)?.metadata()?;
    if bytes.len() as u64 != before.len()
        || (before.dev(), before.ino(), before.modified()?) != (after.dev(), after.ino(), after.modified()?)
    {
        return Err("workbook changed during read".into());
    }
    workbook(&bytes, file, selection)
        .map_err(|_| "invalid or oversized Excel workbook, use an unencrypted .xlsx without macros".into())
}

fn xml(text: &str) -> Result<Document<'_>> {
    Ok(Document::parse_with_options(text, ParsingOptions { nodes_limit: 500_000, ..Default::default() })?)
}

fn part(zip: &mut ZipArchive<Cursor<&[u8]>>, path: &str) -> Result<String> {
    let entry = zip.by_name(path)?;
    let size = entry.size();
    serve::limits::reserve(size as usize * 8)?;
    let mut text = String::new();
    entry.take(size + 1).read_to_string(&mut text)?;
    if text.len() as u64 != size {
        return Err("invalid part size".into());
    }
    Ok(text)
}

fn named<'a>(node: Node<'a, 'a>, name: &'static str) -> impl Iterator<Item = Node<'a, 'a>> {
    node.descendants().filter(move |n| n.has_tag_name(name))
}

fn text(node: Node) -> String {
    named(node, "t").filter(|n| !n.ancestors().any(|a| a.has_tag_name("rPh"))).filter_map(|n| n.text()).collect()
}

fn workbook(bytes: &[u8], file: &str, selection: &Selection) -> Result<Vec<Tab>> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    if zip.len() > 2048 {
        return Err("too many parts".into());
    }
    let mut left = MAX_BYTES as u64 * 2;
    for i in 0..zip.len() {
        let entry = zip.by_index(i)?;
        left = left.checked_sub(entry.size()).ok_or("expanded workbook too large")?;
        if entry.encrypted()
            || entry.enclosed_name().is_none()
            || entry.name()?.to_ascii_lowercase().ends_with("vbaproject.bin")
        {
            return Err("unsafe part".into());
        }
    }
    let types = part(&mut zip, "[Content_Types].xml")?.to_ascii_lowercase();
    if types.contains("macroenabled") || types.contains("vbaproject") {
        return Err("macros".into());
    }
    let mut strings = vec![];
    if zip.index_for_name("xl/sharedStrings.xml").is_some() {
        let data = part(&mut zip, "xl/sharedStrings.xml")?;
        strings.extend(named(xml(&data)?.root(), "si").map(text));
    }
    let mut dates = vec![];
    if zip.index_for_name("xl/styles.xml").is_some() {
        let data = part(&mut zip, "xl/styles.xml")?;
        let styles = xml(&data)?;
        let mut custom = HashSet::new();
        for fmt in named(styles.root(), "numFmt") {
            let code = fmt.attribute("formatCode").unwrap_or_default().to_ascii_lowercase();
            let mut quoted = false;
            if code.chars().any(|c| {
                if c == '"' {
                    quoted = !quoted;
                }
                !quoted && "ymdhs".contains(c)
            }) {
                custom.insert(fmt.attribute("numFmtId").ok_or("invalid format")?.parse::<u32>()?);
            }
        }
        for xf in named(styles.root(), "cellXfs").flat_map(|n| n.children().filter(|c| c.has_tag_name("xf"))) {
            let id = xf.attribute("numFmtId").unwrap_or("0").parse::<u32>()?;
            dates.push(matches!(id,14..=22|27..=36|45..=47|50..=58) || custom.contains(&id));
        }
    }
    if dates.is_empty() {
        dates.push(false);
    }
    let book = part(&mut zip, "xl/workbook.xml")?;
    let rels = part(&mut zip, "xl/_rels/workbook.xml.rels")?;
    let rels = xml(&rels)?;
    let mut out = vec![];
    let mut targets = HashSet::new();
    let mut remaining = MAX_CELLS;
    let mut string_bytes = MAX_BYTES * 2;
    let mut grids = BTreeMap::new();
    for sheet in named(xml(&book)?.root(), "sheet") {
        let name = sheet.attribute("name").ok_or("missing title")?;
        if !selection.wants(name, name) {
            continue;
        }
        if !plain(name) || sheet.attribute("state").is_some_and(|s| s != "visible") {
            if selection.discovery {
                eprintln!("Skipped hidden or unsupported worksheet. Use a visible tab with a plain name.");
            }
            continue;
        }
        let id = sheet.attributes().find(|a| a.name() == "id").ok_or("missing relationship")?.value();
        let rel =
            named(rels.root(), "Relationship").find(|r| r.attribute("Id") == Some(id)).ok_or("missing relationship")?;
        if !rel.attribute("Type").is_some_and(|t| t.ends_with("/worksheet")) {
            if selection.discovery {
                eprintln!("Skipped non-grid tab {name}");
            }
            continue;
        }
        if rel.attribute("TargetMode") == Some("External") {
            return Err("external worksheet".into());
        }
        let target = rel.attribute("Target").ok_or("missing target")?;
        let path = target.strip_prefix('/').map(str::to_owned).unwrap_or_else(|| format!("xl/{target}"));
        if !path.starts_with("xl/worksheets/") || path.contains("..") {
            return Err("unsafe target".into());
        }
        if !targets.insert(path.clone()) {
            return Err("duplicate worksheet target".into());
        }
        if grids.insert(name.to_owned(), path).is_some() { return Err("duplicate worksheet".into()); }
    }
    if selection.guided {
        let names = guide::sources("Worksheets", grids.keys().cloned().collect())?;
        grids.retain(|n,_| names.contains(n));
    }
    for (name,path) in grids {
        let data = part(&mut zip, &path)?;
        let doc = xml(&data)?;
        let rows = grid(doc.root(), &strings, &dates, &mut remaining, &mut string_bytes);
        out.push(Tab { source: format!("xlsx://./{file}#{name}"), name, rows });
    }
    Ok(out)
}

fn address(s: &str) -> Result<(usize, usize)> {
    let (letters, row) = s.split_at(s.find(|c: char| c.is_ascii_digit()).ok_or("missing row")?);
    if letters.is_empty() || letters.len() > 3 || !letters.bytes().all(|b| b.is_ascii_uppercase()) {
        return Err("invalid address".into());
    }
    let col = letters.bytes().fold(0usize, |n, b| n * 26 + (b - b'A' + 1) as usize);
    let row = row.parse::<usize>()?;
    if col > 16384 || !(1..=1048576).contains(&row) {
        return Err("invalid coordinate".into());
    }
    Ok((col, row))
}

fn grid(
    root: Node,
    strings: &[String],
    dates: &[bool],
    remaining: &mut usize,
    string_bytes: &mut usize,
) -> Result<Vec<Vec<Cell>>> {
    let mut rows = vec![];
    let mut last = 0;

    let mut width = 0;
    let mut height = 0;
    for r in named(root, "row") {
        let n = r.attribute("r").map(str::parse::<usize>).transpose()?.unwrap_or(last + 1);
        if n <= last || n > 1048576 || (last == 0 && n != 1) {
            return Err("expected rows starting at A1".into());
        }
        last = n;
        let mut row = vec![];
        for c in r.children().filter(|n| n.has_tag_name("c")) {
            let (col, num) = c.attribute("r").map(address).transpose()?.unwrap_or((row.len() + 1, n));
            if num != n || col <= row.len() || col > 16384 {
                return Err("invalid cell position".into());
            }
            *remaining = remaining.checked_sub(col - row.len()).ok_or("workbook exceeds cell limit")?;
            serve::limits::reserve((col - row.len()) * 64)?;
            row.resize_with(col - 1, Cell::default);
            let v = c.children().find(|v| v.has_tag_name("v")).and_then(|v| v.text());
            let cell = if c.children().any(|v| v.has_tag_name("f")) {
                Cell::Invalid("formula")
            } else {
                match (c.attribute("t").unwrap_or("n"), v) {
                    ("inlineStr", _) => Cell::Literal(DataType::Utf8, text(c)),
                    ("s", Some(s)) => {
                        let value = strings.get(s.parse::<usize>()?).ok_or("invalid string index")?;
                        *string_bytes = string_bytes.checked_sub(value.len()).ok_or("workbook exceeds text limit")?;
                        serve::limits::reserve(value.len())?;
                        Cell::Literal(DataType::Utf8, value.clone())
                    }
                    ("b", Some("1" | "true")) => Cell::Literal(DataType::Boolean, "true".into()),
                    ("b", Some("0" | "false")) => Cell::Literal(DataType::Boolean, "false".into()),
                    ("n", Some(s)) => {
                        let style = c.attribute("s").unwrap_or("0").parse::<usize>()?;
                        if *dates.get(style).ok_or("invalid style")? {
                            Cell::Invalid("date or time")
                        } else {
                            Cell::number(s.parse().map_err(|_| "invalid number")?)
                        }
                    }
                    ("n", None) => Cell::Blank,
                    _ => Cell::Invalid("unsupported cell"),
                }
            };
            if !matches!(cell, Cell::Blank) {
                width = width.max(col);
                height = n;
            }
            row.push(cell);
        }
        if n == 1 || row.iter().any(|v| !matches!(v, Cell::Blank)) {
            rows.push(row);
        }
    }
    for merged in named(root, "mergeCell") {
        let (x, y) = address(merged.attribute("ref").ok_or("invalid merge")?.split(':').next().unwrap())?;
        if x <= width && y <= height {
            return Err("merged cells intersect the table".into());
        }
    }
    Ok(rows)
}
