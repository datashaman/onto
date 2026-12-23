//! Connected, purpose-scoped scan. Only aggregate evidence crosses into Author.
use super::*;
use serve::limits;
use std::{
    collections::{BTreeSet, HashMap},
    io::{self, IsTerminal},
};
use tokio::time::Instant;

const USAGE: &str = "usage: onto discover --links [purpose]";
const FAILED: &str =
    "Relationship scan incomplete. Check source access, keys and query limits or choose a narrower purpose.";

pub async fn run(args: &[&str]) -> Result<()> {
    let ["--links", rest @ ..] = args else {
        return Err(USAGE.into());
    };
    if rest.len() > 1 {
        return Err(USAGE.into());
    }
    let yaml = std::fs::read_to_string("ontology.yaml").map_err(|_| "cannot read ontology.yaml")?;
    let limits = limits::load()?;
    limits::init(&limits)?;
    let mut o = load(&yaml).map_err(|_| "invalid local project, run onto doctor")?;
    if o.security.is_some() {
        return Err("relationship discovery requires a local project".into());
    }
    let purpose = match rest {
        [p] if o.purposes.contains_key(*p) => p.to_string(),
        [] if o.purposes.len() == 1 => o.purposes.keys().next().unwrap().clone(),
        _ => return Err("choose a declared purpose with onto discover --links <purpose>".into()),
    };
    eprintln!("Reading configured sources and current corrections. Only scan trusted projects.");
    let deadline = Instant::now() + limits.timeout;
    let report = limits::scoped(&limits, async {
        limits::start(deadline);
        let result = tokio::time::timeout_at(deadline, scan(&mut o, &purpose, deadline)).await;
        let report = result.map_err(|_| FAILED)?.map_err(|_| FAILED)?;
        if report["items"].as_array().unwrap().len() + report["notes"].as_array().unwrap().len() > limits.rows
            || limits::encode(&report).is_empty()
            || Instant::now() > deadline
        {
            return Err(FAILED);
        }
        Ok(report)
    })
    .await?;
    drop(o);
    println!("Purpose {purpose} · {}", report["observed"].as_str().unwrap());
    for note in report["notes"].as_array().unwrap() {
        println!("{}", note.as_str().unwrap());
    }
    let items = report["items"].as_array().unwrap();
    if items.is_empty() {
        println!("No relationship suggestions.");
        return Ok(());
    }
    println!("Unmatched references have no visible target in this scan. Verify the business meaning before accepting.");
    for item in items {
        println!(
            "{}\n  {}\n  {}",
            item["title"].as_str().unwrap(),
            item["evidence"].as_str().unwrap(),
            item["reason"].as_str().unwrap()
        );
    }
    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        print!("Review suggestions in Author? [y/N] ");
        io::stdout().flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            serve::run(serve::Mode::Author(Some((&yaml, &report)))).await?;
        }
    }
    Ok(())
}

// Remove inaccessible objects before connector batching, including derived SQL dependencies.
fn restrict(o: &mut Ontology, purpose: &str) -> Result<()> {
    let user = std::env::var("USER").unwrap_or_else(|_| "unknown".into());
    let mut visible = BTreeMap::new();
    for (name, mut ob) in std::mem::take(&mut o.objects) {
        if ob.sql.is_some() {
            continue;
        }
        let mut props = BTreeMap::new();
        for (f, p) in ob.properties {
            if allowed(
                o,
                None,
                &user,
                "read",
                uid("Field", &format!("{name}.{f}"))?,
                purpose,
                "",
            )? {
                props.insert(f, p);
            }
        }
        ob.discovery_scan = true;
        ob.properties = props;
        if ob.properties.contains_key(&ob.key) {
            visible.insert(name, ob);
        }
    }
    o.objects = visible;
    Ok(())
}

#[derive(Default)]
struct Counts {
    values: HashMap<String, usize>,
    rows: usize,
    nulls: usize,
}

impl Counts {
    fn valid_key(&self) -> bool {
        self.rows == self.values.len() && self.values.keys().all(|s| !s.trim().is_empty())
    }
}

fn kind(t: &DataType) -> Option<&'static str> {
    if t.is_integer() {
        Some("integer")
    } else if t.is_string() {
        Some("text")
    } else {
        None
    }
}

async fn scan(o: &mut Ontology, purpose: &str, deadline: Instant) -> Result<Value> {
    restrict(o, purpose)?;
    let mut notes = Vec::new();
    let mut items = Vec::new();
    if o.objects.len() >= 2 {
        let store = storage::open_with_location(false).await?;
        let frames = build_objects(o, Some(&store), &mut BTreeMap::new()).await?;
        let mut types = BTreeMap::new();
        for (name, df) in &frames {
            let fields: BTreeMap<_, _> = df
                .schema()
                .fields()
                .iter()
                .filter_map(|f| Some((f.name().as_str(), kind(f.data_type())?)))
                .collect();
            if fields.contains_key(o.objects[*name].key.as_str()) {
                types.insert(name.as_str(), fields);
            } else {
                notes.push(format!("Skipped {name}: expected a text or integer key."));
            }
        }
        let mut pairs = vec![];
        let mut needed = BTreeMap::<&str, BTreeSet<&str>>::new();
        for (&from, fields) in &types {
            let ob = &o.objects[from];
            for (&via, &ty) in fields {
                if via == ob.key {
                    continue;
                }
                for (&to, target) in &types {
                    let key = o.objects[to].key.as_str();
                    if from == to || target[key] != ty || ob.links.values().any(|l| l.via == via && l.to == to) {
                        continue;
                    }
                    if pairs.len() == 1000 || Instant::now() > deadline {
                        return Err(FAILED.into());
                    }
                    pairs.push((from, via, to, key, ty));
                    needed.entry(from).or_default().extend([via, ob.key.as_str()]);
                    needed.entry(to).or_default().insert(key);
                }
            }
        }
        let mut index = BTreeMap::new();
        for (name, df) in &frames {
            let Some(columns) = needed.get(name.as_str()) else {
                continue;
            };
            let projection = columns
                .iter()
                .map(|&f| cast(Expr::Column(Column::from_name(f)), DataType::Utf8).alias(f));
            let batches = limits::collect(df.clone().select(projection)?, false).await?;
            let mut fields = BTreeMap::new();
            for (i, &field) in columns.iter().enumerate() {
                let mut counts = Counts::default();
                for b in &batches {
                    let col = b.column(i).as_string::<i32>();
                    counts.rows += col.len();
                    counts.nulls += col.null_count();
                    for s in col.iter().flatten() {
                        if let Some(n) = counts.values.get_mut(s) {
                            *n += 1
                        } else {
                            limits::reserve(96 + s.len())?;
                            counts.values.insert(s.to_owned(), 1);
                        }
                    }
                }
                fields.insert(field, counts);
                if Instant::now() > deadline {
                    return Err(FAILED.into());
                }
            }
            if fields[o.objects[*name].key.as_str()].valid_key() {
                index.insert(name.as_str(), fields);
            } else {
                notes.push(format!("Skipped {name}: blank or duplicate visible key."));
            }
        }
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for (from, via, to, key, ty) in pairs {
            if Instant::now() > deadline {
                return Err(FAILED.into());
            }
            let (Some(src), Some(dst)) = (index.get(from), index.get(to)) else {
                continue;
            };
            if let Some(score) = score(&src[via], &dst[key], name_rule(via, to, key)) {
                groups.entry((from, via)).or_default().push((to, key, ty, score));
            }
        }
        let mut ordered = vec![];
        for ((from, via), mut group) in groups {
            let existing: Vec<_> = o.objects[from]
                .links
                .values()
                .filter(|l| l.via == via && types.contains_key(l.to.as_str()))
                .map(|l| l.to.as_str())
                .collect();
            let competing = group.len() > 1 || !existing.is_empty();
            // All destinations in this group share a coverage denominator.
            group.sort_by_key(|(to, _, _, s)| (s.priority(competing), std::cmp::Reverse(s.matched), *to));
            ordered.push((group[0].3.priority(competing), from, via, existing, competing, group));
        }
        ordered.sort_by_key(|(rank, from, via, ..)| (*rank, *from, *via));
        for (_, from, via, existing, competing, group) in ordered {
            for (to, key, ty, s) in group {
                let title = format!("{from}.{via} → {to}.{key}");
                let evidence = format!(
                    "{ty} → {ty} · {} of {} references matched ({:.1}%) · {} unmatched · {} null · distinct references {} · distinct target keys {}",
                    s.matched,
                    s.total,
                    100.0 * s.matched as f64 / s.total as f64,
                    s.total - s.matched,
                    s.nulls,
                    s.distinct,
                    s.keys
                );
                let mut reason = s.reason(competing);
                if !existing.is_empty() {
                    reason += &format!(" · already linked to {}", existing.join(", "));
                }
                items.push(json!({ "from":from,"via":via,"to":to,"title":title,"evidence":evidence,"reason":reason }));
            }
        }
    }
    Ok(json!({"purpose":purpose,"observed":chrono::Utc::now().to_rfc3339(),"items":items,"notes":notes}))
}

fn name_rule(via: &str, to: &str, key: &str) -> Option<String> {
    let norm = |s: &str| s.to_ascii_lowercase().replace('-', "_");
    let (via, to, key) = (norm(via), norm(to), norm(key));
    if via == key && key != "id" {
        return Some(format!("same field name {key}"));
    }
    for stem in std::iter::once(to.as_str()).chain(to.strip_suffix('s')) {
        for suffix in [key.as_str(), "id"] {
            if via == format!("{stem}_{suffix}") {
                return Some(format!("name matches {stem} + {suffix}"));
            }
        }
    }
    None
}

struct Score {
    rule: Option<String>,
    matched: usize,
    total: usize,
    nulls: usize,
    distinct: usize,
    hits: usize,
    keys: usize,
}
fn score(src: &Counts, target: &Counts, rule: Option<String>) -> Option<Score> {
    let mut matched = 0;
    let mut hits = 0;
    for (v, n) in &src.values {
        if target.values.contains_key(v) {
            matched += n;
            hits += 1
        }
    }
    let total = src.rows - src.nulls;
    if matched == 0 || (rule.is_none() && (hits < 10 || matched != total)) {
        return None;
    }
    Some(Score {
        rule,
        matched,
        total,
        nulls: src.nulls,
        distinct: src.values.len(),
        hits,
        keys: target.values.len(),
    })
}
impl Score {
    fn priority(&self, competing: bool) -> u8 {
        if self.rule.is_none() {
            2
        } else if !competing && self.hits >= 10 && self.matched * 100 >= self.total * 99 {
            0
        } else {
            1
        }
    }
    fn reason(&self, competing: bool) -> String {
        let mut label = ["High", "Review", "Review · values only"][self.priority(competing) as usize].to_string();
        if let Some(rule) = &self.rule {
            label += &format!(" · {rule}")
        }
        if self.hits < 10 {
            label += &format!(
                " · only {} distinct matching reference{}",
                self.hits,
                if self.hits == 1 { "" } else { "s" }
            );
        }
        if self.matched * 100 < self.total * 99 {
            label += " · below 99% coverage"
        }
        if competing {
            label += " · competing destinations"
        }
        label
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confidence_needs_distinct_matches_and_no_competition() {
        let keys = Counts {
            values: (0..10).map(|i| (i.to_string(), 1)).collect(),
            rows: 10,
            nulls: 0,
        };
        assert!(keys.valid_key());
        assert_eq!(score(&keys, &keys, None).unwrap().priority(false), 2);
        let rule = name_rule("Buyer-ID", "Buyers", "code");
        assert!(rule.is_some());
        assert!(name_rule("id", "Other", "id").is_none());
        assert!(name_rule("buyer_CODE", "buyers", "code").is_some());
        assert!(name_rule("ref", "Other", "REF").is_some());
        let mut src = Counts {
            values: keys.values.clone(),
            rows: 103,
            nulls: 3,
        };
        src.values.insert("0".into(), 90);
        src.values.insert("00".into(), 1);
        let s = score(&src, &keys, rule.clone()).unwrap();
        assert_eq!((s.total, s.matched, s.nulls, s.hits), (100, 99, 3, 10));
        assert_eq!(s.priority(false), 0);
        assert_eq!(s.priority(true), 1);
        assert!(score(&src, &keys, None).is_none());
        src.rows += 1;
        src.values.insert(" ".into(), 1);
        assert_eq!(score(&src, &keys, rule.clone()).unwrap().priority(false), 1);
        assert!(!src.valid_key());
        assert!(
            score(
                &Counts {
                    rows: 3,
                    nulls: 3,
                    ..Counts::default()
                },
                &keys,
                rule
            )
            .is_none()
        );
    }
}
