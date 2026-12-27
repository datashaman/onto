//! MCP server over stdio. The purpose is fixed when the server is launched (by the human who
//! configures the client), so the agent cannot choose its own purpose. It sees `describe`,
//! `query`, and one `act_<Action>` tool per action its purpose allows; all go through the same
//! Cedar checks, masking, rules and edit log as the CLI.

use super::*;
mod playground;
pub(crate) use playground::Proposal;
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, InitializeResult,
        Implementation, ListToolsResult, PaginatedRequestParams, ServerCapabilities, Tool, ToolAnnotations,
    },
    service::RequestContext,
};

pub struct OntoMcp {
    o: Arc<Ontology>,
    pool: Store,
    user: String,
    purpose: String,
    pub(crate) local_http: bool,
}

fn schema(v: Value) -> Arc<Map<String, Value>> {
    Arc::new(v.as_object().expect("schema literals are objects").clone())
}

/// JSON Schema type for a field, read from its source: the same types `act` casts values to.
async fn json_type(ob: &Object, field: &str) -> Result<Option<&'static str>> {
    let ctx = new_ctx();
    ob.register(&ctx, true, &[]).await?;
    let df = ctx.table("src").await?;
    let ty = df.schema().field_with_unqualified_name(field)?.data_type();
    Ok(match ty {
        t if t.is_integer() => Some("integer"),
        t if t.is_numeric() => Some("number"),
        DataType::Boolean => Some("boolean"),
        DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => Some("string"),
        _ => None, // dates, lists...: no hint, the cast in `act` still validates
    })
}

impl OntoMcp {
    pub fn new(o: Ontology, pool: Store, user: &str, purpose: &str) -> Self {
        // Every agent edit and identifier read is attributed to the human and marked as agent-made.
        Self { local_http: false, o: Arc::new(o), pool, user: format!("{user} via mcp"), purpose: purpose.into() }
    }

    pub fn shared(o: Arc<Ontology>, scope: Arc<security::Scope>) -> Self {
        Self { local_http: false, o, user: scope.identity.subject.clone(), purpose: scope.identity.purpose.clone(), pool: Store::Shared(scope) }
    }

    fn can(&self, action: &str, resource: EntityUid, justification: &str) -> Result<bool> {
        allowed(&self.o, Some(&self.pool), &self.user, action, resource, &self.purpose, justification)
    }

    fn allowed_actions(&self) -> Result<Vec<(&String, &Action)>> {
        let mut out = Vec::new();
        for (name, a) in &self.o.actions {
            if self.can(&format!("act:{name}"), uid("Object", &a.on)?, "any reason")? {
                out.push((name, a));
            }
        }
        Ok(out)
    }

    fn readable_summary(&self, name: &str, reason: &str) -> Result<bool> {
        if let Store::Shared(_) = &self.pool
            && let Some(ob) = self.o.objects.get(name)
            && ob.materialize.is_some() {
            for field in ob.properties.keys() {
                if self.can("read", uid("Field", &format!("{name}.{field}"))?, reason)? { return Ok(true); }
            }
        }
        Ok(false)
    }

    pub async fn tools(&self) -> Result<Vec<Tool>> {
        // Hints for clients deciding what needs approval; enforcement stays in Cedar and the rules.
        let read_only = ToolAnnotations::new().read_only(true).open_world(false);
        let mut tools = vec![
            Tool::new(
                "describe",
                "List the objects, fields, metrics and actions available under this server's purpose. Call this first.",
                schema(json!({ "type": "object", "properties": {} })),
            )
            .annotate(read_only.clone()),
            Tool::new(
                "query",
                "Run read-only SQL (DataFusion dialect) over the ontology. Tables are lowercase object names; \
                 join along the links `describe` lists. Fields outside this purpose come back NULL. Identifier fields need a justification, which is audited.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "sql": { "type": "string" },
                        "format": { "type": "string", "enum": ["table", "json"], "description": "Default table. JSON returns an array of rows with null fields omitted." },
                        "justification": { "type": "string", "description": "Why identifier fields are needed. Leave out unless required." }
                    },
                    "required": ["sql"]
                })),
            )
            .annotate(read_only.clone()),
            Tool::new(
                "get",
                "Fetch one object by its key, with each link followed one step (a Listing comes with its agent and \
                 street). Fields hidden from this purpose are left out. Identifier fields need a justification, which is audited.",
                schema(json!({
                    "type": "object",
                    "properties": {
                        "object": { "type": "string", "description": "Object name as `describe` lists it, e.g. Listing" },
                        "key": { "type": "string" },
                        "justification": { "type": "string", "description": "Why identifier fields are needed. Leave out unless required." }
                    },
                    "required": ["object", "key"]
                })),
            )
            .annotate(read_only.clone()),
        ];
        for name in self.o.objects.keys() {
            if self.readable_summary(name, "any reason")? {
                tools.push(Tool::new("query_fresh", "Query one fresh published summary over an inclusive range of calendar months.", schema(json!({
                    "type":"object", "additionalProperties":false,
                    "properties":{
                        "object":{"type":"string"}, "sql":{"type":"string"},
                        "from_month":{"type":"string"}, "through_month":{"type":"string"},
                        "format":{"type":"string","enum":["table","json"]}, "justification":{"type":"string"}
                    },
                    "required":["object","sql","from_month","through_month"]
                }))).annotate(read_only.clone()));
                break;
            }
        }
        if self.local_http {
            tools.push(Tool::new("incoming", "List records linking to a target key through a declared source link. Pass next as offset for another page.",
                schema(json!({"type":"object","additionalProperties":false,"properties":{
                    "source":{"type":"string"},"link":{"type":"string"},"key":{"type":"string"},
                    "offset":{"type":"integer","minimum":0},"version":{"type":"string"}},
                    "required":["source","link","key"]}))).annotate(read_only.clone()));
        }
        if self.local_http && temporal::tracked(&self.pool).await? {
            tools.push(Tool::new("reconcile_confirm", "Confirm one reviewed source decision. Check operator history after a lost reply.",
                schema(json!({"type":"object","properties":{"preview_id":{"type":"string"}},"required":["preview_id"]})))
                .annotate(ToolAnnotations::new().read_only(false).destructive(true).open_world(false)));
            for (name, description, required, optional) in [
                (
                    "conflicts",
                    "Review visible source changes. Supply object and key together. Offset is a decimal string.",
                    &[][..],
                    &["object", "key", "offset"][..],
                ),
                (
                    "reconcile_preview",
                    "Preview keep, accept or replace. Use the snapshot from conflicts. For replace only, supply exact text in value.",
                    &["object", "key", "field", "snapshot", "action", "decision", "reason"],
                    &["value"],
                ),
                ("cancel_preview", "Discard the current preview.", &[], &[]),
                (
                    "timeline",
                    "Visible recorded versions, newest first.",
                    &["object", "key"],
                    &["before"][..],
                ),
                (
                    "get_at",
                    "Read a record and its links at one version.",
                    &["object", "key", "version"],
                    &["justification"],
                ),
                (
                    "changes",
                    "Compare visible fields between versions.",
                    &["object", "key", "from", "to"],
                    &[],
                ),
                (
                    "impact",
                    "Compare independently readable derived results.",
                    &["object", "key", "from", "to"],
                    &[],
                ),
                (
                    "undo_preview",
                    "Preview compensation of the latest eligible correction.",
                    &["object", "key", "version", "reason"],
                    &[],
                ),
            ] {
                let props = required
                    .iter()
                    .chain(optional)
                    .map(|k| (k.to_string(), json!({"type":"string"})))
                    .collect::<Map<_, _>>();
                tools.push(
                    Tool::new(
                        name,
                        description,
                        schema(json!({"type":"object","properties":props,"required":required})),
                    )
                    .annotate(read_only.clone()),
                );
            }
        }
        let actions = self.allowed_actions()?;
        let eligible: Vec<_> = actions
            .iter()
            .filter(|(_, a)| a.approval.is_none() && a.execute.is_none())
            .map(|(n, _)| *n)
            .collect();
        if !eligible.is_empty() {
            let shared = self.o.security.is_some();
            let mut fields = json!({"action":{"type":"string","enum":eligible},"key":{"type":"string"},"params":{"type":"object","description":"Only the action's set fields, as in its act_ tool."}});
            let mut required = vec!["action", "key", "params"];
            if shared {
                fields["expected_version"] = json!({"type":"string","format":"uuid"});
                required.push("expected_version");
            }
            for (name, description, preview) in [
                (
                    "check_batch",
                    "Validate 2–50 distinct records without committing. No approval or external actions.",
                    true,
                ),
                (
                    "apply_batch",
                    "Commit all corrections together. Use the checked steps and reason. Shared retries require the same UUID and unchanged request.",
                    false,
                ),
            ] {
                let mut props = json!({"steps":{"type":"array","minItems":2,"maxItems":50,"items":{"type":"object","properties":fields,"required":required,"additionalProperties":false}},"reason":{"type":"string"}});
                let mut keys = vec!["steps", "reason"];
                if shared && !preview {
                    props["idempotency_key"] = json!({"type":"string","format":"uuid"});
                    keys.push("idempotency_key");
                }
                tools.push(
                    Tool::new(
                        name,
                        description,
                        schema(json!({"type":"object","properties":props,"required":keys})),
                    )
                    .annotate(
                        ToolAnnotations::new()
                            .read_only(preview)
                            .destructive(!preview)
                            .open_world(false),
                    ),
                );
            }
        }
        if actions.iter().any(|(_, a)| a.approval.is_some()) {
            tools.push(Tool::new("approval_status", "Check a submission. Only recorded confirms an edit. Only refunded confirms a sandbox refund.",
                schema(json!({"type":"object","properties":{"approval_id":{"type":"string","format":"uuid"}},"required":["approval_id"]})))
                .annotate(read_only.clone()));
        }
        for (name, a) in actions {
            let mut props = Map::new();
            props.insert("key".into(), json!({ "type": "string", "description": format!("{} key", a.on) }));
            props.insert("reason".into(), json!({ "type": "string", "description": "Why this change is made; stored in the edit log." }));
            for field in &a.set {
                let mut p = json!({ "description": format!("new value for {}.{field}", a.on) });
                if self.o.security.is_none() && let Some(t) = json_type(&self.o.objects[&a.on], field).await? {
                    p["type"] = json!(t);
                }
                props.insert(field.clone(), p);
            }
            if a.execute.is_some() {
                props.insert("amount".into(), json!({"type":"integer","minimum":1,"description":"Refund amount in USD cents"}));
                props.insert("currency".into(), json!({"type":"string","enum":["usd"]}));
            }
            if self.local_http && self.eligible(a, &props)? {
                tools.push(Tool::new(format!("preview_{name}"), "Validate a correction without saving. Supersedes the previous preview.",
                    schema(json!({"type":"object","properties":props,"required":props.keys().collect::<Vec<_>>()})))
                    .annotate(read_only.clone()));
                tools.push(Tool::new(format!("confirm_{name}"), "Record a single previewed correction after explicit confirmation.",
                    schema(json!({"type":"object","properties":{"preview_id":{"type":"string"}},"required":["preview_id"]})))
                    .annotate(ToolAnnotations::new().read_only(false).destructive(true).open_world(false)));
            }
            if self.o.security.is_some() {
                props.insert("expected_version".into(), json!({"type":"string","format":"uuid","description":"Use onto/recordVersion from get. On conflict reread and reconsider."}));
                if a.approval.is_some() {
                    tools.push(Tool::new(format!("preview_{name}"), "Check the proposed change and whether it needs human review.",
                        schema(json!({"type":"object","properties":props,"required":props.keys().collect::<Vec<_>>()})))
                        .annotate(read_only.clone()));
                }
                props.insert("idempotency_key".into(), json!({"type":"string","format":"uuid","description":"Generate a UUID per intent. Retry unchanged with the same UUID."}));
            }
            let required: Vec<_> = props.keys().cloned().collect();
            let rules = if a.approval.is_some() {
                " Pending means awaiting review. Check approval_status. Only recorded means committed.".into()
            } else if self.local_http || self.o.security.is_some() || a.rules.is_empty() { String::new() } else { format!(" Rules: {}.", a.rules.join("; ")) };
            let description = if a.execute.is_some() {
                "Refund a Stripe test charge. Pending awaits finance. Check approval_status. Only refunded confirms success. Escalate pending_reconciliation or requires_action to finance. Never retry with a new key.".into()
            } else {
                format!("Change {} on one {} (recorded in the append-only edit log).{rules}", a.set.join(", "), a.on)
            };
            tools.push(Tool::new(
                format!("act_{name}"),
                description,
                schema(json!({ "type": "object", "properties": props, "required": required })),
            )
            // Destructive: the current value is replaced. The old one stays in the edit log, but
            // clients should still ask before an agent changes live data.
            .annotate(ToolAnnotations::new().read_only(false).destructive(true).idempotent(false).open_world(a.execute.is_some())));
        }
        for name in self.o.reconciliation.keys(){
            if self.can("read",uid("Field",&format!("{name}.id"))?,"")?{
                tools.push(Tool::new("reconcile_provenance","Inspect the sources of one readable unified field.",
                    schema(json!({"type":"object","properties":{"view":{"type":"string"},"id":{"type":"string"},"field":{"type":"string"}},"required":["view","id","field"]}))).annotate(read_only.clone()));
                break;
            }
        }
        for tool in &mut tools {
            let properties = &mut Arc::make_mut(&mut tool.input_schema)["properties"];
            // Preserve actions that already have a business field called run_id.
            if properties.get("run_id").is_none() {
                properties["run_id"]=json!({"type":"string","description":"Optional activity journal from start_run.","x-onto-activity":true});
            }
        }
        for (name,description,properties,required,read) in [
            ("start_run","Start an optional activity journal. Supply a short objective without sensitive data.",json!({"objective":{"type":"string"}}),vec!["objective"],false),
            ("complete_run","Close an activity journal. The optional conclusion is caller-reported, not verified. Omit sensitive data.",json!({"run_id":{"type":"string"},"status":{"type":"string","enum":["completed","failed","abandoned","interrupted"]},"conclusion":{"type":"string"}}),vec!["run_id","status"],false),
            ("get_run","Inspect your activity journal and observed events.",json!({"run_id":{"type":"string"}}),vec!["run_id"],true),
            ("list_runs","List your 100 newest runs for this purpose.",json!({}),vec![],true),
        ] {
            tools.push(Tool::new(name,description,schema(json!({"type":"object","properties":properties,"required":required})))
                .annotate(ToolAnnotations::new().read_only(read).open_world(false)));
        }
        Ok(tools)
    }

    pub fn reviewer(&self)->cross::Review<'_>{
        cross::Review{o:&self.o,db:&self.pool,user:&self.user,purpose:&self.purpose}
    }

    async fn describe(&self) -> Result<Value> {
        let mut objects = Map::new();
        let mut visible = BTreeMap::new(); // object -> fields this purpose can see, for filtering links
        for (obj, ob) in &self.o.objects {
            let mut fields = Map::new();
            for name in ob.properties.keys() {
                let field = uid("Field", &format!("{obj}.{name}"))?;
                let access = if self.can("read", field.clone(), "")? {
                    "readable"
                } else if self.can("read", field, "any reason")? {
                    "needs justification"
                } else {
                    continue; // hidden fields are not even named
                };
                fields.insert(name.clone(), json!(access));
            }
            if !fields.is_empty() {
                visible.insert(obj, fields.keys().cloned().collect::<Vec<_>>());
                let mut info = json!({ "table": obj.to_lowercase(), "fields": fields });
                for (field, metric) in &ob.metrics {
                    if fields.get(field).is_some_and(|v| v == "readable") && metric.grain.iter().all(|f| fields.get(f).is_some_and(|v| v == "readable")) {
                        info["metrics"][field] = json!(metric);
                    }
                }
                if fields.contains_key(&ob.key) { info["key"] = json!(ob.key); }
                if let Some(v)=self.o.reconciliation.get(obj){
                    info["unified"]=json!(true);
                    if self.local_http && v.reviewers.contains(&self.purpose){info["review"]=json!(true)}
                }
                if let (Some(rule), Store::Shared(scope)) = (&ob.materialize, &self.pool) {
                    info["publication"] = rule.summary(&scope.identity.tenant).await;
                }
                objects.insert(obj.clone(), info);
            }
        }
        // A link is only named when both ends are visible: otherwise it would hint at hidden fields.
        for (obj, ob) in &self.o.objects {
            let sees = |o: &str, f: &str| visible.get(&o.to_string()).is_some_and(|fs| fs.iter().any(|x| x == f));
            let links: Map<_, _> = ob
                .links
                .iter()
                .filter(|(_, l)| sees(obj, &l.via) && sees(&l.to, &self.o.objects[&l.to].key))
                .map(|(name, l)| {
                    let (from, to) = (obj.to_lowercase(), l.to.to_lowercase());
                    let join = format!("{from}.{} = {to}.{}", l.via, self.o.objects[&l.to].key);
                    let mut info = json!({ "to": l.to, "join": join });
                    if self.local_http { info["via"] = json!(l.via); }
                    (name.clone(), info)
                })
                .collect();
            if let (false, Some(Value::Object(o))) = (links.is_empty(), objects.get_mut(obj)) {
                o.insert("links".into(), Value::Object(links));
            }
        }
        let actions: Map<_, _> = self
            .allowed_actions()?
            .into_iter()
            .map(|(name, a)| {
                let mut info = json!({ "on": a.on, "set": a.set });
                if a.execute.is_some() { info["execute"] = json!("stripe_test_refund"); }
                if a.approval.is_some() { info["may_return_pending"] = json!(true); }
                if !self.local_http && self.o.security.is_none() { info["rules"] = json!(a.rules); }
                (format!("act_{name}"), info)
            })
            .collect();
        status::attach(&self.o, &self.pool, &self.purpose, &mut objects).await;
        let mut result = json!({ "purpose": self.purpose, "objects": objects, "actions": actions });
        if self.local_http {
            result["edit_store"] = json!(if matches!(self.pool,Store::Local(_)) { "SQLite" } else { "PostgreSQL" });
        }
        Ok(result)
    }

    /// Tool dispatch, kept free of MCP types so tests can call it directly.
    pub fn runs(&self) -> activity::Runs<'_> {
        activity::Runs::new(&self.pool,&self.user,&self.purpose)
    }

    pub async fn observe(&self,tool:&Tool,args:&mut Map<String,Value>)->Result<Option<activity::Attempt>> {
        if tool.input_schema["properties"].get("run_id").is_some_and(|p|p["x-onto-activity"]==true)
            && let Some(id)=args.remove("run_id") {
            return Ok(Some(self.runs().begin(id.as_str().ok_or("invalid run id")?,&tool.name).await?));
        }
        Ok(None)
    }

    pub async fn call(&self,name:&str,args:&Map<String,Value>)->Result<String>{
        if !args.contains_key("run_id") || matches!(name,"get_run"|"complete_run") {
            return self.execute(name,args,&mut Value::Null).await;
        }
        let tools=self.tools().await?;
        let tool=tools.iter().find(|t|t.name==name).ok_or("unknown tool")?;
        let mut args=args.clone();
        let attempt=self.observe(tool,&mut args).await?;
        let mut details=json!({});
        let result=self.execute(name,&args,&mut details).await;
        if let Some(attempt)=attempt {
            self.runs().finish(attempt,result.is_ok(),details).await.map_err(|_|"run outcome unavailable; inspect history before retrying")?;
        }
        result
    }

    pub async fn execute(&self,name:&str,args:&Map<String,Value>,details:&mut Value)->Result<String>{
        let text = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("");
        if self.local_http && matches!(name, "incoming" | "conflicts" | "timeline" | "get_at" | "changes" | "impact") {
            let reader = temporal::Reader {
                o: &self.o,
                db: &self.pool,
                user: &self.user,
                purpose: &self.purpose,
                obj: text(if name == "incoming" { "source" } else { "object" }),
                key: text("key"),
            };
            let data = match name {
                "incoming" => {
                    // Leave room for the next page within JavaScript's exact integer range.
                    let offset = match args.get("offset") {
                        None => 0,
                        Some(v) => v.as_u64().filter(|n| *n <= (1 << 53) - 11).ok_or("invalid offset")?,
                    };
                    reader.incoming(text("link"), usize::try_from(offset)?, args.get("version").and_then(Value::as_str)).await?
                }
                "conflicts" => {
                    if args.contains_key("object") != args.contains_key("key") || (args.contains_key("object") && reader.obj.is_empty()) {
                        return Err("supply both object and key".into());
                    }
                    let offset = args.get("offset").and_then(Value::as_str).unwrap_or("0").parse()?;
                    reader.conflicts(offset, 10).await.unwrap_or_else(|_| json!({"status":"unavailable"}))
                }
                "get_at" => reader.get(text("version"), text("justification")).await?,
                "timeline" => {
                    let mut result = reader.timeline(text("before")).await?;
                    if text("before").is_empty()
                        && let Some(version) = result["entries"][0]["version"].as_str()
                        && let Ok((action, before, _)) =
                            temporal::undo_target(&self.o, &self.pool, reader.obj, reader.key, version).await
                        && before.values().all(Value::is_string)
                        && self
                            .tools()
                            .await?
                            .iter()
                            .any(|t| t.name == format!("preview_{action}"))
                    {
                        result["undo"] = json!({"action":action,"version":version});
                    }
                    result
                }
                _ => reader.compare(text("from"), text("to"), name == "impact").await?,
            };
            return Ok(serde_json::to_string_pretty(&data)?);
        }
        match name {
            "check_batch" | "apply_batch" if self.o.security.is_none() => {
                let steps:Vec<batch::Step>=serde_json::from_value(args.get("steps").cloned().ok_or("missing steps")?)?;
                let data=batch::local(&self.o,&self.pool,&self.user,&self.purpose,&steps,text("reason"),name=="check_batch").await?;
                *details=data.clone();
                Ok(data.to_string())
            }
            "start_run"=>Ok(self.runs().start(text("objective")).await?.to_string()),
            "complete_run"=>Ok(self.runs().close(text("run_id"),text("status"),args.get("conclusion").map(|_|text("conclusion"))).await?.to_string()),
            "get_run"=>Ok(self.runs().get(text("run_id")).await?.to_string()),
            "list_runs"=>Ok(self.runs().list().await?.to_string()),
            "reconcile_provenance"=>Ok(cross::provenance(&self.o,&self.pool,&self.purpose,text("view"),text("id"),text("field")).await?.to_string()),
            "describe" => Ok(serde_json::to_string_pretty(&self.describe().await?)?),
            "get" => {
                let out = get(&self.o, &self.pool, &self.user, &self.purpose, text("justification"), text("object"), text("key")).await?;
                *details=json!({"rows":1,"objects":[text("object")]});
                Ok(serde_json::to_string_pretty(&out)?)
            }
            "query" | "query_fresh" => {
                let range = if name == "query_fresh" {
                    if !self.readable_summary(text("object"), text("justification").trim())?
                        || args.contains_key("format") && !matches!(text("format"),"table"|"json") {
                        return Err("invalid summary request".into());
                    }
                    Some(materialize::Range::new(text("object"), text("from_month"), text("through_month"))?)
                } else { None };
                let (out,inputs) = query_for(&self.o, &self.pool, &self.user, &self.purpose, text("justification"), text("sql"), range.as_ref()).await?;
                *details=json!({"objects":inputs,"rows":out.iter().map(|b|b.num_rows()).sum::<usize>()});
                if text("format") == "json" {
                    return Ok(String::from_utf8(json_rows(&out)?)?);
                }
                if self.o.security.is_none() && serve::limits::active() && out.iter().all(|batch| batch.num_rows() == 0) {
                    return Ok("No rows returned.".into());
                }
                Ok(pretty_format_batches(&out)?.to_string())
            }
            _ => {
                let action = name.strip_prefix("act_").ok_or(format!("unknown tool {name:?}"))?;
                let params: Map<_, _> = args.iter().filter(|(k, _)| *k != "key" && *k != "reason").map(|(k, v)| (k.clone(), v.clone())).collect();
                let receipt = act(&self.o, &self.pool, &self.user, &self.purpose, action, text("key"), &params, text("reason")).await?;
                *details=json!({"edit_id":receipt.id,"status":"recorded"});
                Ok(receipt.to_string())
            }
        }
    }
}

impl ServerHandler for OntoMcp {
    fn get_info(&self) -> InitializeResult {
        // rmcp's default server info names rmcp itself; clients show this name, so report ours.
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("onto", env!("CARGO_PKG_VERSION")))
            .with_instructions(format!(
            "Ontology access under the fixed purpose {:?}. Call `describe` first. Every identifier read and every edit is audited.",
            self.purpose
        ))
    }

    async fn list_tools(&self, _: Option<PaginatedRequestParams>, _: RequestContext<RoleServer>) -> std::result::Result<ListToolsResult, ErrorData> {
        let tools = self.tools().await.map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(&self, request: CallToolRequestParams, _: RequestContext<RoleServer>) -> std::result::Result<CallToolResponse, ErrorData> {
        // Errors go back as tool results so the agent can read them (denials, failed rules, bad SQL).
        let args = request.arguments.unwrap_or_default();
        let call = self.call(&request.name, &args);
        let response = if std::env::var_os("ONTO_BOUNDED_MCP").is_some() {
            let limits = serve::limits::load().map_err(|_| ErrorData::internal_error("invalid limits", None))?;
            serve::limits::scoped(&limits, async {
                serve::limits::start(tokio::time::Instant::now() + limits.timeout);
                tokio::time::timeout(limits.timeout, call).await.unwrap_or_else(|_| Err("request timed out".into()))
            }).await
        } else {
            call.await
        };
        let result = match response {
            Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Err(e) => CallToolResult::error(vec![ContentBlock::text(e.to_string())]),
        };
        Ok(result.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn server(purpose: &str) -> OntoMcp {
        let o = crate::tests::listings(operator::LISTINGS);
        let pool = connect(&crate::test_database_url()).await.unwrap();
        OntoMcp::new(o, pool, "test", purpose)
    }

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[tokio::test]
    async fn tools_and_describe_follow_the_purpose() {
        let s = server("agent-outreach").await;
        let names: Vec<_> = s.tools().await.unwrap().into_iter().map(|t| t.name).collect();
        assert_eq!(names, ["describe", "query", "get","start_run","complete_run","get_run","list_runs"], "agent-outreach has no actions");
        let d = s.call("describe", &Map::new()).await.unwrap();
        assert!(d.contains(r#""phone": "needs justification""#) && !d.contains("Listing"), "{d}");

        let s = server("listing-maintenance").await;
        assert!(s.tools().await.unwrap().iter().any(|t| t.name == "act_CorrectPrice"));
        let d = s.call("describe", &Map::new()).await.unwrap();
        assert!(!d.contains("phone"), "hidden fields are not named: {d}");
    }

    #[tokio::test]
    async fn tools_carry_hints_and_field_types() {
        let tools = server("listing-maintenance").await.tools().await.unwrap();
        let hints = |n: &str| {
            let a = tools.iter().find(|t| t.name == n).unwrap().annotations.clone().unwrap();
            (a.read_only_hint, a.destructive_hint)
        };
        assert_eq!(hints("describe"), (Some(true), None));
        assert_eq!(hints("query"), (Some(true), None));
        assert_eq!(hints("act_CorrectPrice"), (Some(false), Some(true)));
        let act = tools.iter().find(|t| t.name == "act_CorrectPrice").unwrap();
        assert_eq!(act.input_schema["properties"]["price"]["type"], "integer");
    }

    #[tokio::test]
    async fn describe_shows_links_as_joins_only_when_both_ends_are_visible() {
        let d: Value = serde_json::from_str(&server("owner").await.call("describe", &Map::new()).await.unwrap()).unwrap();
        assert_eq!(d["objects"]["Listing"]["links"]["agent"], json!({ "to": "Agent", "join": "listing.agent_id = agent.agent_id" }));
        assert_eq!(d["objects"]["StreetStats"]["links"]["street"]["join"], "streetstats.street_id = street.street_id");

        let (o, pool) = crate::tests::with_purpose("[Listing.*, Street.*]").await;
        let s = OntoMcp::new(o, pool, "test", "probe");
        let d: Value = serde_json::from_str(&s.call("describe", &Map::new()).await.unwrap()).unwrap();
        let links = &d["objects"]["Listing"]["links"];
        assert!(links.get("street").is_some() && links.get("agent").is_none(), "Agent is hidden: {links}");
    }

    #[tokio::test]
    async fn get_follows_links_and_respects_the_purpose() {
        let s = server("owner").await;
        let l: Value = serde_json::from_str(&s.call("get", &args(json!({ "object": "Listing", "key": "1" }))).await.unwrap()).unwrap();
        assert_eq!((&l["street"]["name"], &l["agent"]["name"]), (&json!("Strada Lipscani"), &json!("Ana Pop")));
        assert!(l["agent"].get("phone").is_none(), "identifier needs a justification: {l}");
        let a: Value = serde_json::from_str(&s.call("get", &args(json!({ "object": "Agent", "key": "100", "justification": "test" }))).await.unwrap()).unwrap();
        assert_eq!(a["phone"], "+40700000001");

        let (o, pool) = crate::tests::with_purpose("[Listing.*, Street.*]").await;
        let p = OntoMcp::new(o, pool, "test", "probe");
        let l: Value = serde_json::from_str(&p.call("get", &args(json!({ "object": "Listing", "key": "1" }))).await.unwrap()).unwrap();
        assert!(l.get("street").is_some() && l.get("agent").is_none(), "Agent is hidden: {l}");
        let err = p.call("get", &args(json!({ "object": "Agent", "key": "100" }))).await.unwrap_err();
        assert!(err.to_string().contains("no Agent with key"), "a hidden object looks absent: {err}");
        let err = s.call("get", &args(json!({ "object": "Listing", "key": "1' OR '1'='1" }))).await.unwrap_err();
        assert!(err.to_string().contains("no Listing with key"), "{err}");
    }

    #[tokio::test]
    async fn server_reports_itself_as_onto() {
        let info = server("owner").await.get_info().server_info;
        assert_eq!((info.name.as_str(), info.version.as_str()), ("onto", env!("CARGO_PKG_VERSION")));
    }

    #[tokio::test]
    async fn agent_cannot_act_outside_its_purpose_even_by_guessing_the_tool() {
        let s = server("agent-outreach").await;
        let err = s.call("act_CorrectPrice", &args(json!({ "key": "2", "reason": "x", "price": 1 }))).await.unwrap_err();
        assert!(err.to_string().contains("not permitted"), "{err}");
    }

    #[tokio::test]
    async fn agent_edits_are_attributed_to_the_human_via_mcp() {
        let s = server("listing-maintenance").await;
        let out = s.call("act_CorrectPrice", &args(json!({ "key": "3", "reason": "agent test", "price": 210000 }))).await.unwrap();
        let id: i64 = out.trim_start_matches("edit ").trim_end_matches(" recorded").parse().unwrap();
        let edits = s.pool.history("Listing", "3").await.unwrap();
        assert_eq!(edits.iter().find(|e| e["id"] == id).unwrap()["actor"], "test via mcp");
    }
}
