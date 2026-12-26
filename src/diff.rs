//! Compare policy capabilities without resolving sources or evaluating SQL.
use super::*;
use std::{collections::BTreeSet, path::Path, process::Command};

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err("Git read failed".into());
    }
    Ok(String::from_utf8(out.stdout)?)
}

fn base(dir: &Path, revision: &str, file:&str) -> Result<String> {
    let commit = git(dir, &["rev-parse", "--verify", "--end-of-options", &format!("{revision}^{{commit}}")])?;
    let prefix = git(dir, &["rev-parse", "--show-prefix"])?;
    let path = format!("{}{file}", prefix.strip_suffix('\n').ok_or("missing prefix")?);
    let entry = git(dir, &["ls-tree", commit.trim(), "--", file])?;
    if !entry.starts_with("100644 blob ") && !entry.starts_with("100755 blob ") {
        return Err("not a regular file".into());
    }
    git(dir, &["cat-file", "blob", &format!("{}:{path}", commit.trim())])
}

fn read(path: &Path) -> Result<String> {
    if !path.symlink_metadata()?.is_file() {
        return Err("expected regular file".into());
    }
    Ok(std::fs::read_to_string(path)?)
}

fn parse(text: &str, side: &str, read: impl Fn(&str)->Result<String>) -> Result<Ontology> {
    load_with(text,read).map_err(|err| {
        let loc = err
            .downcast_ref::<serde_norway::Error>()
            .and_then(|e| e.location())
            .map(|p| format!(" at line {}, column {}", p.line(), p.column()))
            .unwrap_or_default();
        format!("{side}: invalid ontology{loc}. Check YAML and policy references.").into()
    })
}

pub fn run(args: &[&str]) -> Result<bool> {
    let dir = std::path::PathBuf::from(std::env::var_os("ONTO_DIR").unwrap_or_else(|| ".".into()));
    let usage = "usage: onto diff <revision | --from FILE> [--json] [--check] [--details]";
    let mut details = false;
    let (mut json, mut check) = (false, false);
    let mut inputs = vec![];
    for &arg in args {
        match arg {
            "--details" if !details => details = true,
            "--json" if !json => json = true,
            "--check" if !check => check = true,
            "--from" => inputs.push(arg),
            _ if arg.starts_with('-') || arg.is_empty() => return Err(usage.into()),
            _ => inputs.push(arg),
        }
    }
    let old = match inputs.as_slice() {
        ["--from", path] if *path != "--from" => {
            read(Path::new(path)).map_err(|_| "base: cannot read regular policy file")?
        }
        [rev] if *rev != "--from" => {
            base(&dir, rev,"ontology.yaml").map_err(|_| "base: check Git revision, checkout depth and ontology.yaml")?
        }
        _ => return Err(usage.into()),
    };
    let new = read(&dir.join("ontology.yaml")).map_err(|_| "candidate: cannot read regular ontology.yaml")?;
    let a = parse(&old, "base", |p|match inputs.as_slice(){
        ["--from",file]=>read_sql(Path::new(file).parent().filter(|d|!d.as_os_str().is_empty()).unwrap_or(Path::new(".")),p),
        [rev]=>base(&dir,rev,p),
        _=>unreachable!()
    })?;

    if old == new && a.objects.values().all(|ob|ob.sql_file.is_none()) {
        return Ok(Report::default().print(json) && check);
    }
    let b = parse(&new, "candidate",|p|read_sql(&dir,p))?;
    let mut report = compare(&a, &b, details).map_err(|_| "policy evaluation failed")?;
    if a.security.is_some() || b.security.is_some() {
        report.notices.insert("pending_reviews_invalidated_on_activation".into());
    }
    Ok(report.print(json) && check)
}

#[derive(Default)]
struct Report {
    changes: Vec<Value>,
    notices: BTreeSet<String>,
}
impl Report {
    fn add(&mut self, kind: &str, severity: &str, p: &str, target: &str, before: Value, after: Value) {
        self.changes.push(json!({"kind":kind,"severity":severity,"purpose":(!p.is_empty()).then_some(p),
            "target":(!target.is_empty()).then_some(target),"before":before,"after":after}));
    }
    fn control(&mut self, kind: &str, severity: &str, p: &str, target: &str) {
        self.add(kind, severity, p, target, Value::Null, Value::Null)
    }
    fn print(mut self, json: bool) -> bool {
        self.changes.sort_by_cached_key(|v| {
            ["severity", "purpose", "target", "kind"].map(|k| v[k].as_str().unwrap_or_default().to_owned())
        });
        let count = |s: &str| self.changes.iter().filter(|v| v["severity"] == s).count();
        let (e, r, u) = (count("expand"), count("reduce"), count("uncertain"));
        if json {
            println!(
                "{}",
                json!({"version":1,"changes":self.changes,"notices":self.notices,"summary":{"expand":e,"reduce":r,"uncertain":u}})
            );
        } else {
            for v in self.changes {
                let field = |k: &str| v[k].as_str().unwrap_or("-");
                let detail = if v["before"].is_object() || v["after"].is_object() {
                    format!("  {} -> {}", v["before"], v["after"])
                } else if v["before"].is_null() {
                    String::new()
                } else {
                    format!("  {} -> {}", field("before"), field("after"))
                };
                println!(
                    "{}  {}  {}  {}{detail}",
                    field("severity").to_uppercase(),
                    field("purpose"),
                    field("target"),
                    field("kind")
                );
            }
            println!("{e} expansions, {r} reductions, {u} uncertain changes");
            for n in self.notices {
                if n == "pending_reviews_invalidated_on_activation" {
                    println!("NOTICE  Shared policy bytes changed. Activation invalidates pending reviews.");
                } else {
                    println!("NOTICE  {n}");
                }
            }
        }
        e + u > 0
    }
}

fn direction(expands: bool) -> &'static str {
    if expands { "expand" } else { "reduce" }
}
fn keys<'a, T>(a: &'a BTreeMap<String, T>, b: &'a BTreeMap<String, T>) -> BTreeSet<&'a String> {
    a.keys().chain(b.keys()).collect()
}
fn set(values: &[String]) -> BTreeSet<&String> {
    values.iter().collect()
}
fn conjunction<T: Ord>(a: BTreeSet<T>, b: BTreeSet<T>) -> Option<&'static str> {
    if a == b {
        None
    } else if a.is_subset(&b) {
        Some("reduce")
    } else if b.is_subset(&a) {
        Some("expand")
    } else {
        Some("uncertain")
    }
}

fn compare(a: &Ontology, b: &Ontology, details: bool) -> Result<Report> {
    let mut out = Report::default();
    let purposes = keys(&a.purposes, &b.purposes);
    for p in &purposes {
        let reads =
            |o: &Ontology| o.purposes.get(*p).map(|v| v.reads.iter().cloned().collect::<BTreeSet<_>>()).unwrap_or_default();
        for grant in reads(b).difference(&reads(a)).filter(|g| g.ends_with('*')) {
            out.notices.insert(format!("future_fields {p} {grant}"));
        }
        let gates = |o: &Ontology| o.purposes.get(*p).and_then(|v| v.require_quality.clone()).unwrap_or_default();
        if gates(a) != gates(b) {
            out.control("require_quality", "uncertain", p, "*");
        }
        if !b.purposes.contains_key(*p) {
            out.notices.insert(format!("removed_purpose {p}"));
        }
    }
    for name in keys(&a.reconciliation,&b.reconciliation){
        let (old,new)=(a.reconciliation.get(name),b.reconciliation.get(name));
        if old!=new{out.control("reconciliation","uncertain","",name)}
        for &p in &purposes{
            let was=old.is_some_and(|v|v.reviewers.contains(p));
            let now=new.is_some_and(|v|v.reviewers.contains(p));
            if was!=now{out.control("identity_review",direction(now),p,name)}
        }
    }
    for name in keys(&a.objects, &b.objects) {
        let (old, new) = (a.objects.get(name), b.objects.get(name));
        if let (Some(x), Some(y)) = (old, new) {
            for (kind, changed) in [
                ("freshness", x.freshness != y.freshness),
                ("quality", x.quality != y.quality),
                ("metric_reference", x.materialize.as_ref().and_then(|r| r.metric_reference.as_ref())
                    != y.materialize.as_ref().and_then(|r| r.metric_reference.as_ref())),
                ("source", x.source != y.source),
                ("http", x.http != y.http),
                ("sql", x.sql != y.sql),
                ("publication_target", x.target != y.target || x.replace_on != y.replace_on),
                ("format", x.format != y.format),
                ("key", x.key != y.key),
                ("tenant_key", x.tenant_key != y.tenant_key),
            ] {
                if changed {
                    out.control(kind, "uncertain", "", name)
                }
            }
            if x.source_acl != y.source_acl {
                let change = match (&x.source_acl, &y.source_acl) {
                    (Some(_), Some(_)) => "uncertain",
                    _ => direction(y.source_acl.is_none()),
                };
                out.control("source_acl", change, "", name)
            }
            match (&x.materialize, &y.materialize) {
                (Some(a), Some(b)) => {
                    for (kind, changed) in [
                        ("publication_input", a.input != b.input),
                        ("publication_grain", a.date != b.date || a.dimensions != b.dimensions),
                        ("publication_max_age", a.max_age != b.max_age),
                        ("publication_incremental", a.incremental != b.incremental),
                    ] {
                        if changed {
                            out.control(kind, "uncertain", "", name);
                        }
                    }
                }
                (None, None) => {}
                _ => out.control("materialize", "uncertain", "", name),
            }
            for field in keys(&x.metrics, &y.metrics) {
                if x.metrics.get(field) != y.metrics.get(field) {
                    let definition = |ob: &Object| if details { json!(ob.metrics.get(field)) } else { Value::Null };
                    out.add("metric", "uncertain", "", &format!("{name}.{field}"), definition(x), definition(y))
                }
            }
            for l in keys(&x.links, &y.links) {
                if x.links.get(l) != y.links.get(l) {
                    out.control("link", "uncertain", "", &format!("{name}.{l}"))
                }
            }
        } else if new.is_none() {
            out.notices.insert(format!("removed_object {name}"));
        }
        let fields: BTreeSet<_> = old.into_iter().chain(new).flat_map(|obj| obj.properties.keys()).collect();
        for f in fields {
            let target = format!("{name}.{f}");
            if let (Some(x),Some(y)) = (old.and_then(|o| o.properties.get(f)),new.and_then(|o| o.properties.get(f)))
                && x.r#type != y.r#type {
                out.control("type", "uncertain", "", &target);
            }
            if new.is_none_or(|o| !o.properties.contains_key(f)) {
                out.notices.insert(format!("removed_field {target}"));
            }
            for &p in &purposes {
                let decision = |o: &Ontology, obj: Option<&Object>| {
                    if obj.is_some_and(|ob| ob.properties.contains_key(f)) && o.purposes.contains_key(p) {
                        operator::decision(o, p, &target)
                    } else {
                        Ok("denied")
                    }
                };
                let (x, y) = (decision(a, old)?, decision(b, new)?);
                if x != y {
                    out.add("read", direction(x == "denied" || y == "allowed"), p, &target, json!(x), json!(y))
                }
            }
        }
        for &p in &purposes {
            let visible = |o: &Ontology, obj: Option<&Object>| -> Result<bool> {
                let Some(ob) = obj else { return Ok(false) };
                let Some(rule) = &ob.freshness else { return Ok(false) };
                Ok(o.purposes.contains_key(p)
                    && operator::decision(o,p,&format!("{name}.{}",ob.key))? == "allowed"
                    && operator::decision(o,p,&format!("{name}.{}",rule.field))? == "allowed")
            };
            let (was, now) = (visible(a, old)?,visible(b, new)?);
            if was != now { out.control("status", direction(now), p, name); }
            let quality_visible = |o: &Ontology, obj: Option<&Object>| -> Result<bool> {
                let Some(q) = obj.and_then(|ob|ob.quality.as_ref()) else {return Ok(false)};
                let Some(user) = o.purposes.get(p) else {return Ok(false)};
                for (target, fields) in q.dependencies(o,name)? {
                    if user.filters.contains_key(&target) {return Ok(false)}
                    for field in fields {
                        if operator::decision(o,p,&format!("{target}.{field}"))? != "allowed" {return Ok(false)}
                    }
                }
                Ok(true)
            };
            let (was, now) = (quality_visible(a,old)?,quality_visible(b,new)?);
            if was != now { out.control("quality_status", direction(now), p, name); }
            if old.is_none() || new.is_none() || !a.purposes.contains_key(p) || !b.purposes.contains_key(p) {
                continue;
            }
            let filters =
                |o: &Ontology| o.purposes[p].filters.get(name).into_iter().flat_map(|f| f.keys().cloned()).collect();
            if let Some(s) = conjunction(filters(a), filters(b)) {
                out.control("row_filter", s, p, name)
            }
        }
    }
    for name in keys(&a.actions, &b.actions) {
        let (old, new) = (a.actions.get(name), b.actions.get(name));
        if new.is_none() {
            out.notices.insert(format!("removed_action {name}"));
        }
        for &p in &purposes {
            let can = |o: &Ontology, act: Option<&Action>| match act {
                Some(act) if o.purposes.contains_key(p) => {
                    allowed(o, None, "operator", &format!("act:{name}"), uid("Object", &act.on)?, p, "any reason")
                }
                _ => Ok(false),
            };
            let (x, y) = (can(a, old)?, can(b, new)?);
            if x != y {
                out.add(
                    "action",
                    direction(y),
                    p,
                    name,
                    json!(if x { "allowed" } else { "denied" }),
                    json!(if y { "allowed" } else { "denied" }),
                )
            }
            let reviewer = |act: Option<&Action>| act.and_then(|v| v.approval.as_ref()).is_some_and(|r| r.purpose == *p);
            if reviewer(old) != reviewer(new) {
                out.control("reviewer", direction(reviewer(new)), p, name)
            }
            let preview = |act: Option<&Action>| act.is_some_and(|v| v.approval.is_some());
            if (x && preview(old)) != (y && preview(new)) {
                out.notices.insert(format!("preview_interface_changed {p} {name}"));
            }
        }
        if let (Some(x), Some(y)) = (old, new) {
            if x.on != y.on {
                out.control("target", "uncertain", "", name)
            }
            if set(&x.set) != set(&y.set) {
                out.control("required_fields", "uncertain", "", name)
            }
            if x.execute.is_some() != y.execute.is_some() {
                out.control("provider", "uncertain", "", name)
            }
            if let Some(s) = conjunction(set(&x.rules), set(&y.rules)) {
                out.control("rules", s, "", name)
            }
            approval(&mut out, name, x, y);
        }
    }
    for &p in &purposes {
        let status = |o: &Ontology| o.actions.values().any(|v| v.approval.is_some() && v.purposes.contains(p));
        if status(a) != status(b) {
            out.notices.insert(format!("approval_status_changed {p}"));
        }
    }
    match (&a.security, &b.security) {
        (Some(x), Some(y)) => {
            for (kind, changed) in [
                ("dataset", x.dataset != y.dataset),
                ("issuer", x.issuer != y.issuer),
                ("resource", x.resource != y.resource),
                ("introspection_endpoint", x.introspection_endpoint != y.introspection_endpoint),
            ] {
                if changed {
                    out.control(kind, "uncertain", "", "")
                }
            }
            assignments(&mut out, x, y);
        }
        (None, None) => (),
        _ => out.control("shared_mode", "uncertain", "", ""),
    }
    Ok(out)
}

fn assignments(out: &mut Report, a: &security::Security, b: &security::Security) {
    let index = |s: &security::Security| {
        s.assignments
            .iter()
            .map(|v| ((v.subject.clone(), v.client_id.clone(), v.workspace.clone()), (v.tenant.clone(), v.purpose.clone())))
            .collect::<BTreeMap<_, _>>()
    };
    let (old, new) = (index(a), index(b));
    for id in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
        match (old.get(id), new.get(id)) {
            (Some(x), Some(y)) if x != y => out.add("reassignment", "uncertain", &y.1, "", json!(x.1), json!(y.1)),
            (None, Some(y)) => out.control("assignment", "expand", &y.1, ""),
            (Some(x), None) => out.control("assignment", "reduce", &x.1, ""),
            _ => (),
        }
    }
}

fn threshold(expr: &str) -> Option<(&str, i64)> {
    let (field, n) = expr.split_once('>')?;
    let (field, n) = (field.trim(), n.trim());
    if !field.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        || !field.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        || !n.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    Some((field, n.parse().ok()?))
}

fn approval(out: &mut Report, name: &str, a: &Action, b: &Action) {
    let (Some(x), Some(y)) = (&a.approval, &b.approval) else {
        if a.approval != b.approval {
            out.control("approval", direction(b.approval.is_none()), "", name)
        }
        return;
    };
    if x.expires_in_seconds != y.expires_in_seconds {
        out.control("expiry", "uncertain", "", name)
    }
    if x.purpose != y.purpose {
        out.control("review_purpose", "uncertain", "", name)
    }
    if x.when == y.when {
        return;
    }
    if x.purpose == y.purpose
        && set(&a.rules) == set(&b.rules)
        && set(&a.set) == set(&b.set)
        && a.on == b.on
        && a.execute.is_some() == b.execute.is_some()
        && let (Some((field, mut old)), Some((other, mut new))) = (threshold(&x.when), threshold(&y.when))
        && field == other
        && (a.execute.is_none() || field == "amount")
    {
        if a.execute.is_some() {
            out.notices.insert(format!("mandatory_finance_above {} {name}", refunds::REVIEW_LIMIT));
            old = old.min(refunds::REVIEW_LIMIT);
            new = new.min(refunds::REVIEW_LIMIT);
        }
        if old != new {
            let common = set(&a.purposes).intersection(&set(&b.purposes)).copied().collect::<Vec<_>>();
            let purpose = if let [p] = common.as_slice() { p.as_str() } else { "" };
            out.add(
                "approval_threshold",
                direction(new > old),
                purpose,
                name,
                json!(format!("{field} > {old}")),
                json!(format!("{field} > {new}")),
            );
        }
    } else {
        out.control("approval_predicate", "uncertain", "", name)
    }
}

// Compare configured grants only. Never open a source or initialize the edit store.
pub fn purposes(args: &[&str]) -> Result<bool> {
    let (left, right) = match args {
        [a, b] | [a, b, "--json"] => (*a, *b),
        _ => return Err("usage: onto compare <left-purpose> <right-purpose> [--json]".into()),
    };
    let dir = std::path::PathBuf::from(std::env::var_os("ONTO_DIR").unwrap_or_else(|| ".".into()));
    let o = parse(
        &read(&dir.join("ontology.yaml")).map_err(|_| "cannot read ontology.yaml")?,
        "local", |p|read_sql(&dir,p),
    )?;
    if o.security.is_some() || ![left, right].iter().all(|p| o.purposes.contains_key(*p)) {
        return Err("compare requires two declared purposes in a local project".into());
    }
    let rows = capabilities(&o, &[("left", left), ("right", right)])?;
    if args.len() == 3 {
        println!(
            "{}",
            json!({"left":left,"right":right,"rows":rows.into_values().collect::<Vec<_>>()})
        );
    } else {
        println!("Capability\t{left}\t{right}");
        for ((object, kind, name), row) in rows {
            let label = |v: &Value| match v {
                Value::Bool(true) => "yes".to_owned(),
                Value::Bool(false) => "no".to_owned(),
                _ => v.as_str().unwrap_or_default().replace('_', " "),
            };
            let mark = if row["left"] == row["right"] { " " } else { "*" };
            let fields = if kind == "action" {
                format!(" ({})", o.actions[&name].set.join(", "))
            } else {
                String::new()
            };
            println!(
                "{mark} {kind} {object}.{name}{fields}\t{}\t{}",
                label(&row["left"]),
                label(&row["right"])
            );
        }
    }
    Ok(false)
}

type Rows<'a> = BTreeMap<(&'a String, &'static str, String), Value>;

fn capabilities<'a>(o: &'a Ontology, sides: &[(&str, &str)]) -> Result<Rows<'a>> {
    let mut rows = BTreeMap::new();
    for &(side, p) in sides {
        for (object, ob) in &o.objects {
            let mut add = |kind: &'static str, name: &String, value: Value| {
                let row = rows
                    .entry((object, kind, name.clone()))
                    .or_insert_with(|| json!({"object":object,"kind":kind,"name":name}));
                row[side] = value;
            };
            let read = |obj: &str, field: &str| operator::decision(o, p, &format!("{obj}.{field}"));
            for field in ob.properties.keys() {
                add("field", field, json!(read(object, field)?));
            }
            for (name, link) in &ob.links {
                let via = read(object, &link.via)?;
                let target = read(&link.to, &o.objects[&link.to].key)?;
                let forward = via == "allowed" && target == "allowed";
                add("link_visible", name, json!(via != "denied" && target != "denied"));
                add("forward", name, json!(forward));
                add("incoming", name, json!(forward && read(object, &ob.key)? == "allowed"));
            }
            for (name, _) in o.actions.iter().filter(|(_, a)| a.on == *object) {
                add(
                    "action",
                    name,
                    json!(allowed(
                        o,
                        None,
                        "operator",
                        &format!("act:{name}"),
                        uid("Object", object)?,
                        p,
                        "any reason"
                    )?),
                );
            }
        }
    }
    for ((_, kind, name), row) in &mut rows {
        if *kind == "action" {
            row["set"] = json!(o.actions[name].set);
        }
    }
    Ok(rows)
}

pub fn access(o: &Ontology) -> Result<Value> {
    let mut access = json!({});
    for p in o.purposes.keys() {
        access[p] = Value::Array(capabilities(o, &[("decision", p)])?.into_values().collect());
    }
    Ok(access)
}

pub fn review(a: &Ontology, b: &Ontology) -> Result<Value> {
    let report = compare(a, b, false)?;
    Ok(json!({"changes":report.changes, "notices":report.notices, "access":access(b)?}))
}
