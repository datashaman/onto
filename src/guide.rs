use super::*;
use std::{
    io::{self, IsTerminal},
    sync::OnceLock,
};

static DOCUMENT: OnceLock<(String, String)> = OnceLock::new();

pub fn document(alias: &str) -> Option<String> {
    DOCUMENT.get().filter(|(a, _)| a == alias).map(|(_, id)| id.clone())
}

fn link(input: &str) -> Result<(String, Option<String>)> {
    let bad = "expected https://docs.google.com/spreadsheets/d/<id>/edit with an optional numeric gid";
    let url = reqwest::Url::parse(input).map_err(|_| bad)?;
    let path = input.split(['?', '#']).next().unwrap();
    let id = path
        .strip_prefix("https://docs.google.com/spreadsheets/d/")
        .ok_or(bad)?;
    let id = id.strip_suffix("/edit").unwrap_or(id);
    if !sheet::valid_id(id) {
        return Err(bad.into());
    }
    let mut params = url.clone();
    let mut gid = None;
    for part in [url.query(), url.fragment()].into_iter().flatten() {
        let mut seen = false;
        params.set_query(Some(part));
        for (k, v) in params.query_pairs() {
            if k != "gid" {
                continue;
            }
            if seen || !v.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad.into());
            }
            seen = true;
            let n = v.parse::<i32>().map_err(|_| bad)?.to_string();
            if gid.as_ref().is_some_and(|old| old != &n) {
                return Err(bad.into());
            }
            gid = Some(n);
        }
    }
    Ok((id.into(), gid))
}

fn ask(prompt: &str) -> Result<String> {
    print!("{prompt} ");
    io::stdout().flush()?;
    let mut s = String::new();
    if io::stdin().read_line(&mut s)? == 0 || s.trim() == "q" {
        return Err("cancelled".into());
    }
    Ok(s.trim().into())
}

fn yes(prompt: &str) -> Result<bool> {
    loop {
        match ask(&format!("{prompt} [y/N]"))?.to_ascii_lowercase().as_str() {
            "yes" | "y" => return Ok(true),
            "" | "n" | "no" => return Ok(false),
            _ => println!("Enter y or n, or q to cancel."),
        }
    }
}

pub fn sources(title: &str, names: Vec<String>) -> Result<Vec<String>> {
    loop {
        let selected = select(title, names.clone(), false)?;
        println!("Selected {}", selected.join(", "));
        if !yes("Revise source selection?")? {
            return Ok(selected);
        }
    }
}

pub fn select(title: &str, names: Vec<String>, empty: bool) -> Result<Vec<String>> {
    if names.is_empty() && !empty {
        return Err("no eligible choices".into());
    }
    println!("{title}");
    for (i, n) in names.iter().enumerate() {
        println!("  {}  {n}", i + 1)
    }
    loop {
        let answer = ask("Choose numbers separated by commas (q cancels):")?;
        if answer.is_empty() && empty {
            return Ok(vec![]);
        }
        let mut chosen = vec![];
        if answer.split(',').all(|s| {
            let Some(n) = s
                .trim()
                .parse::<usize>()
                .ok()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| names.get(i))
            else {
                return false;
            };
            if chosen.contains(n) {
                return false;
            }
            chosen.push(n.clone());
            true
        }) {
            return Ok(chosen);
        }
        println!("Choose distinct numbers from the list.");
    }
}

pub fn key(name: &str, keys: &[impl std::fmt::Display], worksheet: bool) -> Result<String> {
    println!(
        "{name} · Unique and nonblank today. A permanent key must survive edits and reordering and never be reused."
    );
    for (i, k) in keys.iter().enumerate() {
        println!("  {}  {k}", i + 1)
    }
    let preview = keys.len() + 1;
    if worksheet {
        println!("  {preview}  Preview all worksheets without keys (default)");
    }
    let prompt = if worksheet { format!("Choice [{preview}]") } else { "Permanent key number:".into() };
    loop {
        let answer = ask(&prompt)?;
        if worksheet && (answer.is_empty() || answer == preview.to_string()) {
            return Ok(String::new());
        }
        if let Some(k) = answer
            .parse::<usize>()
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| keys.get(i))
            && yes(&format!("Confirm {name}.{k} as a permanent key?"))?
        {
            return Ok(k.to_string());
        }
        println!("Choose a listed number.");
    }
}

pub fn save(yaml: &str, tests: &str, draft: Option<&str>) -> Result<()> {
    let suffix = draft.map(|name| format!(".{name}")).unwrap_or_default();
    let mut created = vec![];
    let result = (|| {
        for (path, body) in [
            (format!("ontology{suffix}.yaml"), yaml),
            (format!("onto.tests{suffix}.yaml"), tests),
        ] {
            let mut f = std::fs::File::create_new(&path)?;
            created.push(path);
            f.write_all(body.as_bytes())?;
        }
        if draft.is_some() {
            Ok(())
        } else {
            discover::ignore_files()
        }
    })();
    if result.is_err() {
        for path in created {
            let _ = std::fs::remove_file(path);
        }
    }
    result
}

pub async fn run(input: &str, args: &[&str]) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("guided init requires a terminal. For scripts use onto init ./data, onto init sheets://alias, onto init ./file.xlsx or onto init <database> [--schema NAME]".into());
    }
    let mut tables = BTreeMap::new();
    let mut preview = false;
    let mut data = BTreeMap::new();
    if input.starts_with("https:") || input.starts_with("sheets:") || (input.ends_with(".xlsx") && !std::path::Path::new(input).is_dir()) {
        if !args.is_empty() {
            return Err("use onto init --guided ./file.xlsx or a Sheets alias without extra arguments".into());
        }
        let (source, gid) = if input.starts_with("https:") {
            let (id, gid) = link(input)?;
            let mut alias = "sheets".to_owned();
            loop {
                if postgres::valid_alias(&alias)
                    && std::env::var_os(format!("{}_SPREADSHEET_ID", alias.to_ascii_uppercase()))
                        .is_none_or(|s| s == id.as_str())
                {
                    break;
                }
                alias = ask("Alias invalid or already bound. Enter a fresh alias:")?;
            }
            DOCUMENT
                .set((alias.clone(), id))
                .map_err(|_| "document already selected")?;
            (format!("sheets://{alias}"), gid)
        } else {
            (input.to_string(), None)
        };
        if let Some(a) = source.strip_prefix("sheets://").filter(|a| postgres::valid_alias(a)) {
            let var = format!("{}_ACCESS_TOKEN", a.to_ascii_uppercase());
            if std::env::var_os(&var).is_some() {
                println!("{var} overrides saved Google login.")
            } else {
                println!("Using saved Google login. If needed, run onto auth login google.")
            }
        }
        tables = sheet::guided(&source, gid.as_deref()).await?;
        for (name, (source, t)) in &tables {
            let (mut d, keys) = t.profile(name, source.clone())?;
            println!("{name} · {} rows", t.rows.len());
            if !preview {
                d.key = key(name, &keys, true)?;
                preview = d.key.is_empty();
            }
            data.insert(name.clone(), d);
        }
    } else if !input.contains("://") {
        if !args.is_empty() {
            return Err("use onto init --guided <directory> without key overrides".into());
        }
        data = discover::guided(input).await?;
    } else {
        if !matches!(args, [] | ["--schema", _]) || (input.starts_with("sqlite:") && !args.is_empty()) {
            return Err("use onto init --guided <database> with --schema NAME only for server databases".into());
        }
        data = if let Some(a) = input.strip_prefix("postgres://") {
            postgres::discover(a, args).await?
        } else if relational::matches(input) {
            relational::discover(input, args).await?
        } else {
            return Err("unsupported guided source, see onto init --help".into());
        };
        let names = sources("Tables", data.keys().cloned().collect())?;
        data.retain(|n, _| names.contains(n));
        for d in data.values_mut() {
            d.links.retain(|_, v| names.iter().any(|n| v["to"] == *n));
        }
    }
    let reads = loop {
        let mut reads = vec![];
        for (name, d) in &data {
            println!("{name} · {:?}", d.source);
            if !preview {
                println!("Key {} · links {}", d.key, json!(d.links));
            }
            let mut fields = vec![];
            for (f, t) in &d.fields {
                let protected = discover::sensitive(f);
                println!(
                    "{f} · {t}{}",
                    if protected {
                        " · possible identifier, requires justification"
                    } else {
                        ""
                    }
                );
                if !preview || !protected {
                    fields.push(f.clone())
                }
            }
            let chosen = select("Fields to show (none selected)", fields, !preview)?;
            if !preview && (!chosen.contains(&d.key) || discover::sensitive(&d.key)) {
                println!("Key hidden or protected. Record navigation unavailable.")
            }
            for f in d.fields.keys() {
                let field = format!("{name}.{f}");
                if chosen.contains(f) {
                    println!("Read {field}");
                    reads.push(field)
                } else {
                    println!("Deny {field}")
                }
            }
        }
        if !yes("Revise field selection?")? {
            break reads;
        }
    };
    if preview {
        let limits = serve::limits::load()?;
        let mut objects = Map::new();
        let mut count = 0;
        for (name, (_, t)) in tables {
            count += t.rows.len();
            if count > limits.rows {
                return Err("preview exceeds ONTO_MAX_RESULT_ROWS".into());
            }
            let mut fields = Map::new();
            let mut values = Map::new();
            let mut numeric = vec![];
            for (f, i) in t.columns {
                if !reads.contains(&format!("{name}.{f}")) {
                    continue;
                }
                if data[&name].fields[&f].is_numeric() {
                    numeric.push(f.clone());
                }
                fields.insert(f.clone(), json!("readable"));
                let column: Vec<_> = t
                    .rows
                    .iter()
                    .map(|r| match r.get(i) {
                        Some(typed::Cell::Literal(_, s)) => Some(s),
                        _ => None,
                    })
                    .collect();
                values.insert(f, json!(column));
            }
            objects.insert(
                name.clone(),
                json!({"fields":fields,"table":name,"values":values,"numeric":numeric}),
            );
        }
        let bytes = serde_json::to_vec(&objects)?;
        if bytes.len() > limits.bytes {
            return Err("preview exceeds ONTO_MAX_RESULT_BYTES".into());
        }
        println!("Temporary preview only. No project files or edits. Rerun to refresh.");
        drop(objects);
        return launch(serve::Mode::Preview(bytes.into())).await;
    }
    drop(tables);
    let (yaml, tests) = discover::generate(&data, Some(&reads))?;
    load(&yaml)?;
    println!("Project {:?}", std::env::current_dir()?);
    if !yes("Save local reads with no actions in ontology.yaml and onto.tests.yaml and update .gitignore?")? {
        return Ok(());
    }
    if std::path::Path::new(".gitignore").is_symlink() {
        return Err("refusing a symlink at .gitignore".into());
    }
    save(&yaml, &tests, None)?;
    if let Some((alias, _)) = DOCUMENT.get() {
        println!(
            "For a new shell copy the ID between /d/ and /edit into: export {}_SPREADSHEET_ID='<document-id>'",
            alias.to_ascii_uppercase()
        );
    }
    let saved = load(&std::fs::read_to_string("ontology.yaml")?)?;
    operator::test(&saved, &std::fs::read_to_string("onto.tests.yaml")?).await?;
    println!("Reopen with onto serve --local local");
    if reads.is_empty() {
        println!("No fields granted. Review reads with onto author and run onto test.");
    }
    launch(serve::Mode::Local(Some("local"))).await
}

async fn launch(mode: serve::Mode<'_>) -> Result<()> {
    loop {
        match ask("Open local Explorer? [y/N/manual]")?.to_ascii_lowercase().as_str() {
            "yes" | "y" => return serve::launch(mode).await,
            "manual" => return serve::run(mode).await,
            "" | "n" | "no" => return Ok(()),
            _ => println!("Enter y, n or manual to print the link without opening a browser."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn links() {
        let base = "https://docs.google.com/spreadsheets/d/a-B_1/edit";
        assert_eq!(
            link(&format!("{base}?gid=0#gid=0")).unwrap(),
            ("a-B_1".into(), Some("0".into()))
        );
        assert_eq!(link(base).unwrap().1, None);
        for suffix in [
            "?gid=1#gid=0",
            "?gid=1&gid=1",
            "#gid=-1",
            "#gid=2147483648",
            "/extra",
            "?gid=",
        ] {
            assert!(link(&format!("{base}{suffix}")).is_err())
        }
        for host in ["docs.google.com.evil", "user@docs.google.com", "docs.google.com:444"] {
            assert!(link(&base.replace("docs.google.com", host)).is_err())
        }
    }
}
