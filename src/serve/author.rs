use super::*;

pub(super) struct Editor {
    yaml: String,
    model: Value,
    original: Ontology,
    scan: Option<Value>,
    provider: Option<assist::Provider>,
}

// Assisted drafts also allow numeric approval expiry in shared projects.
fn document(yaml: &str, assisted: bool) -> Result<Value> {
    fn supported(v: &Value) -> bool {
        match v {
            Value::Object(m) => m.values().all(supported),
            Value::Array(a) => a.iter().all(supported),
            Value::String(_) => true,
            _ => false,
        }
    }
    let Unique(model) = serde_norway::from_str(yaml)?;
    let mut check = model.clone();
    if let Some(objects) = check["objects"].as_object_mut() {
        for obj in objects.values_mut() {
            if let Some(fields) = obj.as_object_mut() { fields.remove("quality"); }
            for path in ["/http/cache_seconds", "/http/offset/size"] {
                if let Some(v) = obj.pointer_mut(path) && v.is_u64() { *v = json!(""); }
            }
        }
    }
    if assisted && let Some(actions) = check["actions"].as_object_mut() {
        for a in actions.values_mut() {
            if let Some(v) = a.pointer_mut("/approval/expires_in_seconds") && v.is_u64() { *v = json!(""); }
        }
    }
    if !supported(&check) {
        return Err("quote non-string scalars before authoring".into());
    }
    Ok(model)
}

impl Editor {
    pub fn assisted(new: bool) -> Result<Self> {
        let provider = assist::Provider::setup(new)?;
        let yaml = if new {
            assist::absent()?;
            "objects: {}\npurposes: {}\nactions: {}\n".to_owned()
        } else {
            std::fs::read_to_string("ontology.yaml").map_err(|_| "cannot read ontology.yaml")?
        };
        let original = load(&yaml).map_err(|_| "invalid ontology.yaml, run onto doctor")?;
        let model = document(&yaml,true)?;
        Ok(Self {yaml, original, model, scan:None, provider:Some(provider)})
    }
    pub fn open(yaml: String, original: Ontology, scan: Option<Value>) -> Result<Self> {
        let model =
            document(&yaml, false).map_err(|_| "unsupported ontology.yaml, check duplicate keys and quote scalar values")?;
        Ok(Self { yaml, model, original, scan, provider: None })
    }

    // A forged request must not silently drop settings the editor cannot display.
    fn editable(&self, candidate: &Ontology) -> bool {
        let old = &self.original;
        old.objects.iter().all(|(name, obj)| {
            candidate.objects.get(name).is_some_and(|next| {
                obj.properties.keys().all(|key| next.properties.contains_key(key)) && next.tenant_key == obj.tenant_key && next.source_acl == obj.source_acl && next.freshness == obj.freshness && next.quality == obj.quality && next.metrics == obj.metrics
            })
        }) && candidate.objects.iter().all(|(name, obj)| {
            let previous = old.objects.get(name);
            obj.sql.as_ref() == previous.and_then(|o| o.sql.as_ref()) && (previous.is_some() || (obj.tenant_key.is_none() && obj.source_acl.is_none() && obj.metrics.is_empty()))
        }) && old.purposes.keys().all(|p| candidate.purposes.contains_key(p))
            && candidate.purposes.iter().all(|(p, purpose)| {
                old.purposes.get(p).map_or_else(|| purpose.filters.is_empty() && purpose.require_quality.is_none(), |a| purpose.filters == a.filters && purpose.require_quality == a.require_quality)
            })
    }

    // Scope a portable draft to the exact YAML and SQL inputs seen at open.
    // The digest identifies the base, not the author or their authority.
    fn proposal_base(&self) -> Result<String> {
        if std::fs::read("ontology.yaml").ok().as_deref() != Some(self.yaml.as_bytes()) {
            return Err("Project changed or missing. Reopen and reconcile before exporting.".into());
        }
        let mut files = BTreeMap::new();
        for object in self.original.objects.values() {
            if let Some(path) = &object.sql_file {
                let sql = read_sql(std::path::Path::new("."), path)?;
                if Some(&sql) != object.sql.as_ref() {
                    return Err("Project SQL changed. Reopen Author.".into());
                }
                files.insert(path, temporal::hash(sql.as_bytes()));
            }
        }
        Ok(temporal::hash(&serde_json::to_vec(&(&self.yaml, files))?))
    }

    fn transfer(&self, request: &Value, rows: usize) -> Result<Value> {
        if self.provider.is_some() || self.scan.is_some() || self.original.security.is_some() {
            return Err("Open a local project with onto author to exchange proposals.".into());
        }
        let base = self.proposal_base()?;
        if request["operation"] == "proposal" {
            let note = request["note"].as_str().ok_or("Expected proposal note")?;
            if note.trim().is_empty() || note.len() > 2048 {
                return Err("Describe the change in 1–2048 bytes.".into());
            }
            let model = &request["model"];
            if model == &self.model {
                return Err("Make a change before saving a proposal.".into());
            }
            self.evaluate(json!({"operation":"validate","model":model}), rows)?;
            let file = json!({"format":"onto-proposal-v1","base":base,"model":model,"note":note});
            if file.to_string().len() > 400_000 {
                return Err("Proposal too large for import.".into());
            }
            return Ok(file);
        }
        let Unique(file) = serde_json::from_str(request["document"].as_str().ok_or("Missing document")?)
            .map_err(|_| "Invalid proposal JSON or duplicate key.")?;
        if file["format"] != "onto-proposal-v1"
            || file.as_object().is_none_or(|m| m.len() != 4)
            || file["note"]
                .as_str()
                .is_none_or(|n| n.trim().is_empty() || n.len() > 2048)
        {
            return Err("Invalid proposal format.".into());
        }
        if file["base"] != base {
            return Err("Different project revision. Ask for a fresh proposal.".into());
        }
        let model = &file["model"];
        // Never trust a submitted impact report or an approval from another tab.
        let review = self.evaluate(json!({"operation":"validate","model":model}), rows)?;
        Ok(json!({"model":model,"note":file["note"],"review":review}))
    }

    fn evaluate(&self, request: Value, rows: usize) -> Result<Value> {
        // Bound the purpose × capability matrix before evaluating or allocating it.
        let check_size = |o: &Ontology| -> Result<()> {
            let fields = o.objects.values().map(|obj| obj.properties.len() + 3 * obj.links.len()).sum::<usize>();
            if (fields + o.actions.len()).saturating_mul(o.purposes.len()) > rows {
                return Err("Access preview exceeds ONTO_MAX_RESULT_ROWS".into());
            }
            Ok(())
        };
        check_size(&self.original)?;
        let export = match request["operation"].as_str() {
            Some("open") => {
                let mut data = json!({"yaml":self.yaml,"model":self.model,"access":diff::access(&self.original)?});
                if let Some(scan) = &self.scan {
                    data["scan"] = scan.clone();
                    data["scan"].as_object_mut().unwrap().remove("private");
                }
                if let Some(p) = &self.provider { data["assist"] = p.open(); }
                return Ok(data);
            }
            Some("proposal" | "inspect_proposal") => return self.transfer(&request, rows),
            Some("validate") => false,
            Some("export") => true,
            _ => return Err("unknown author operation".into()),
        };
        let model = &request["model"];
        let yaml = if model == &self.model { self.yaml.clone() } else { serde_norway::to_string(model)? };
        let proposed = if self.provider.is_none() {
            // A local draft may only refer to SQL files in the opening model.
            load_with(&yaml, |path| self.original.objects.values()
                .find(|o| o.sql_file.as_deref()==Some(path))
                .and_then(|o|o.sql.clone()).ok_or_else(||"unavailable SQL file".into()))?
        } else { load(&yaml)? };
        if proposed.reconciliation!=self.original.reconciliation{return Err("Edit reconciliation in ontology.yaml and reopen Author".into())}
        if let Some(p) = &self.provider {
            check_size(&proposed)?;
            if document(&yaml,true)? != *model || (!p.new && proposed.security.is_some()!=self.original.security.is_some()) {
                return Err("Cannot change project mode or lose settings".into());
            }
            if export {
                if p.new { assist::absent()?; }
                else if std::fs::read("ontology.yaml").ok().as_deref()!=Some(self.yaml.as_bytes()) {
                    return Err("Project changed. Reopen before exporting.".into());
                }
                p.export(&request)?;
                return Ok(json!({"yaml":yaml}));
            }
            let mut report = diff::review(&self.original,&proposed)?;
            report["yaml"]=json!(yaml);
            if !p.new || proposed.objects.values().any(|o|o.source.is_some()) {
                report["review"]=p.review(&request)?;
            }
            return Ok(report)
        }
        let editable = if let Some(scan) = self.scan.as_ref().filter(|s| s.get("private").is_some()) {
            if !drift::approved(&self.model, model, scan, &request["approvals"]) {
                return Err("Approve the rename and each grant before export. Other changes require manual review.".into());
            }
            true
        } else { self.editable(&proposed) };
        if proposed.security.is_some()
            || !editable
            || model["actions"] != self.model["actions"]
            || self
                .original
                .objects
                .iter()
                .any(|(name, obj)| obj.sql.is_some() && self.model["objects"][name] != model["objects"][name])
        {
            return Err("Existing names, actions, derived objects and shared settings cannot be changed here.".into());
        }
        check_size(&proposed)?;
        if document(&yaml, false)? != *model {
            return Err("cannot round-trip this local configuration".into());
        }
        if export {
            self.proposal_base()?;
            return Ok(json!({"yaml":yaml}));
        }
        let mut report = diff::review(&self.original, &proposed)?;
        report["impact"]=impact(&self.model,model,&proposed,&report);
        report["yaml"] = json!(yaml);
        Ok(report)
    }

    pub async fn respond(self: &Arc<Self>, request: Value, limits: &limits::Limits) -> std::result::Result<Reply, Status> {
        if let Some(p) = &self.provider && !matches!(request["operation"].as_str(),Some("open"|"validate"|"export")) {
            let result = p.handle(request,limits).await.unwrap_or_else(|e|json!({"error":e.to_string()}));
            if result.to_string().len()>limits.bytes {return Err(Status::PAYLOAD_TOO_LARGE)}
            return Ok(reply(Status::OK,result));
        }
        let export = request["operation"] == "export";
        let editor = self.clone();
        let rows = limits.rows;
        let work = tokio::task::spawn_blocking(move || {
            editor.evaluate(request, rows).unwrap_or_else(|e| json!({"error":e.to_string()}))
        });
        let mut data = tokio::time::timeout(limits.timeout, work)
            .await
            .map_err(|_| Status::REQUEST_TIMEOUT)?
            .map_err(|_| Status::INTERNAL_SERVER_ERROR)?;
        let deadline = tokio::time::Instant::now() + limits.timeout;
        limits::start(deadline);
        if let Some(scan) = self.scan.as_ref().filter(|s| s.get("private").is_some())
            && export
            && let Some(yaml) = data["yaml"].as_str()
            && (!matches!(tokio::time::timeout_at(deadline, drift::recheck(yaml, scan, limits.bytes)).await, Ok(Ok(())))
                || std::fs::read("ontology.yaml").ok().as_deref() != Some(self.yaml.as_bytes()))
        {
            data = json!({"error":"Sources, baseline or corrections changed or could not be verified. Rerun onto drift --review."});
        }
        let response = reply(Status::OK, data);
        if limits::finish().is_some() {
            return Err(Status::PAYLOAD_TOO_LARGE);
        }
        Ok(response)
    }
}

/// Model-level dependencies only. Never open a source or execute the draft SQL.
fn impact(original: &Value, model: &Value, proposed: &Ontology, report: &Value) -> Value {
    use std::collections::BTreeSet;
    let changed = |section: &str| {
        let mut names = BTreeSet::new();
        for doc in [original, model] {
            if let Some(map) = doc[section].as_object() {
                for name in map.keys() {
                    if original[section][name] != model[section][name] {
                        names.insert(name.clone());
                    }
                }
            }
        }
        names
    };
    let objects = changed("objects");
    let mut purposes = changed("purposes");
    let mut derived = BTreeSet::new();
    let mut unknown = BTreeSet::new();
    if !objects.is_empty() {
        let ctx = new_ctx();
        for (name, obj) in &proposed.objects {
            if obj.sql.is_some() {
                match build::order(&proposed.objects, &ctx, name) {
                    Ok(deps) if deps.iter().any(|d| objects.contains(*d)) => {
                        derived.insert(name.clone());
                    }
                    Err(_) => {
                        unknown.insert(name.clone());
                    }
                    _ => (),
                }
            }
        }
    }
    let affected = |name: &str| objects.contains(name) || derived.contains(name);
    let mut links = BTreeSet::new();
    let mut metrics = BTreeSet::new();
    let mut outputs = BTreeSet::new();
    for (name, obj) in &proposed.objects {
        for (link, to) in &obj.links {
            if affected(name) || affected(&to.to) {
                links.insert(format!("{name}.{link} → {}", to.to));
            }
        }
        if affected(name) {
            for field in obj.metrics.keys() {
                metrics.insert(format!("{name}.{field}"));
            }
            if obj.target.is_some() || obj.materialize.is_some() {
                outputs.insert(name);
            }
        }
    }
    let mut actions = BTreeSet::new();
    for (name, action) in &proposed.actions {
        if affected(&action.on) {
            actions.insert(name);
        }
    }
    let mut counts = [0usize; 3];
    for change in report["changes"].as_array().into_iter().flatten() {
        if let Some(p) = change["purpose"].as_str() {
            purposes.insert(p.to_owned());
        }
        counts[match change["severity"].as_str() {
            Some("expand") => 0,
            Some("reduce") => 1,
            _ => 2,
        }] += 1;
    }
    json!({"objects":objects,"purposes":purposes,"derived":derived,"unresolved":unknown,
        "links":links,"actions":actions,"metrics":metrics,"outputs":outputs,
        "expand":counts[0],"reduce":counts[1],"uncertain":counts[2]})
}
