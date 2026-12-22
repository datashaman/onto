use super::*;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub(crate) struct Proposal {
    pub id: Uuid,
    created: Instant,
    args: Map<String, Value>,
    draft: Draft,
}
enum Draft {
    Review(temporal::Guard),
    Edit(EditDraft),
}
struct EditDraft {
    action: String,
    undo: Option<String>,
    revision: i64,
    source: [u8; 32],
    changes: Value,
}

impl Proposal {
    pub fn accepts(&self, name: &str) -> bool {
        match &self.draft {
            Draft::Review(_) => name == "reconcile_confirm",
            Draft::Edit(e) => name.strip_prefix("confirm_") == Some(&e.action),
        }
    }
    pub fn valid(&self) -> bool {
        self.created.elapsed() < Duration::from_secs(300)
    }
}

impl OntoMcp {
    pub(super) fn eligible(&self, a: &Action, props: &Map<String, Value>) -> Result<bool> {
        let ob = &self.o.objects[&a.on];
        if a.execute.is_some()
            || a.approval.is_some()
            || a.set.is_empty()
            || ob.sql.is_some()
            || a.set.iter().any(|f| !props[f]["type"].is_string())
        {
            return Ok(false);
        }
        for f in a.set.iter().chain([&ob.key]) {
            if !self.can("read", uid("Field", &format!("{}.{f}", a.on))?, "")? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(crate) async fn undo(
        &self,
        args: &Map<String, Value>,
        id: Uuid,
        tools: &[Tool],
    ) -> Result<(Value, Option<Proposal>)> {
        let text = |k: &str| args[k].as_str().ok_or("missing argument");
        let version = text("version")?;
        let key = text("key")?;
        let (action, before, revision) =
            temporal::undo_target(&self.o, &self.pool, text("object")?, key, version).await?;
        // Use only an advertised preview. Never accept restoration values from the client.
        let tool = tools
            .iter()
            .find(|t| t.name == format!("preview_{action}"))
            .ok_or("unavailable")?;
        let fields = &self.o.actions[&action].set;
        if fields.len() != before.len() {
            return Err("incompatible action".into());
        }
        let mut params = Map::new();
        for f in fields {
            let v = before.get(f).and_then(Value::as_str).ok_or("unsupported restoration")?;
            let value = match tool.input_schema["properties"][f]["type"].as_str() {
                Some("string") => json!(v),
                Some("integer" | "number" | "boolean") => serde_json::from_str(v)?,
                _ => return Err("unsupported restoration".into()),
            };
            params.insert(f.clone(), value);
        }
        params.insert("key".into(), json!(key));
        params.insert("reason".into(), args["reason"].clone());
        let (mut result, mut proposal) = self.propose(&action, &params, id, None).await?;
        if let Some(p) = &mut proposal
            && let Draft::Edit(e) = &mut p.draft
        {
            if e.revision != revision
                || e.changes
                    .as_object()
                    .is_none_or(|c| c.iter().any(|(f, v)| v["after"] != before[f]))
            {
                return Err("stale or lossy restoration".into());
            }
            e.undo = Some(version.to_owned());
            result["action"] = json!(action);
            result["undo"] = json!(version);
        }
        Ok((result, proposal))
    }

    // Both passes validate a single materialized source record, including values masked by prior edits.
    pub(crate) async fn propose(
        &self,
        action: &str,
        args: &Map<String, Value>,
        id: Uuid,
        prior: Option<&Proposal>,
    ) -> Result<(Value, Option<Proposal>)> {
        let a = &self.o.actions[action];
        let ob = &self.o.objects[&a.on];
        let key = args["key"].as_str().ok_or("missing key")?;
        let reason = args["reason"].as_str().ok_or("missing reason")?;
        let reject = || (json!({"status":"rejected"}), None);
        let conflict = || (json!({"status":"conflict"}), None);
        if reason.trim().is_empty() {
            return Ok(reject());
        }
        let revision = self.pool.revision(&a.on, key).await?;
        let expected = match prior.map(|p| &p.draft) {
            Some(Draft::Edit(e)) => Some(e),
            Some(Draft::Review(_)) => return Ok(conflict()),
            None => None,
        };
        if expected.is_some_and(|e| e.revision != revision) {
            return Ok(conflict());
        }
        let ctx = new_ctx();
        ob.register(&ctx, false, &[]).await?;
        let Some(raw) = unique_row(ctx.table("src").await?, ob, key).await? else {
            return Ok((json!({"status":"unavailable"}), None));
        };
        let mut digest = Sha256::new();
        digest.update(raw.schema().to_string());
        digest.update(json_rows(std::slice::from_ref(&raw))?);
        let source: [u8; 32] = digest.finalize().into();
        if expected.is_some_and(|e| e.source != source) {
            return Ok(conflict());
        }
        let ctx = new_ctx();
        ctx.register_batch("src", raw)?;
        let df = overlay(&a.on, ob, ctx, self.pool.latest(&a.on).await?).await?;
        let mut params = Map::new();
        let mut changes = Map::new();
        for field in &a.set {
            let ty = df.schema().field_with_unqualified_name(field)?.data_type();
            let v = &args[field];
            let valid = if ty.is_string() {
                v.is_string()
            } else if ty.is_integer() {
                v.is_i64() || v.is_u64()
            } else if ty.is_numeric() {
                v.is_number()
            } else {
                v.is_boolean()
            };
            if !valid {
                return Ok(reject());
            }
            let text = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
            let Ok(typed) = ScalarValue::Utf8(Some(text)).cast_to(ty) else {
                return Ok(reject());
            };
            if typed.is_null() {
                return Ok(reject());
            }
            changes.insert(field.clone(), json!({"after":typed.to_string()}));
            params.insert(field.clone(), v.clone());
        }
        let decision = validate(
            &self.o,
            Input::Fixture(df),
            &self.user,
            &self.purpose,
            action,
            key,
            &params,
            reason,
        )
        .await?;
        let mut checks = vec!["passed"; a.rules.len()];
        match decision {
            Validation::Denied => Ok((json!({"status":"unavailable"}), None)),
            Validation::Rejected(rule) => {
                if let Some(i) = a.rules.iter().position(|r| *r == rule) {
                    checks[i] = "failed";
                    checks[i + 1..].fill("not evaluated");
                }
                Ok((json!({"status":"rejected","checks":checks}), None))
            }
            Validation::Accepted(before, after, _) => {
                changes.retain(|field, v| {
                    v["before"] = before[field].clone();
                    v["after"] != v["before"]
                });
                if changes.is_empty() {
                    return Ok((json!({"status":"unchanged"}), None));
                }
                let changes = Value::Object(changes);
                if let (Some(p), Some(e)) = (prior, expected) {
                    if !p.valid() || e.changes != changes {
                        return Ok(conflict());
                    }
                    let edit = append_edit(
                        &self.o,
                        e.undo.as_deref(),
                        &self.pool,
                        &self.user,
                        &self.purpose,
                        action,
                        &a.on,
                        key,
                        reason,
                        revision,
                        before,
                        after,
                    )
                    .await?;
                    return Ok(match edit {
                        Some(n) => {
                            let mut receipt = json!({"status":"recorded","edit_id":n.id.to_string()});
                            if let Some(version) = n.version {
                                receipt["version"] = json!(version)
                            }
                            if n.uncovered {
                                receipt["covered"] = json!(false)
                            }
                            (receipt, None)
                        }
                        None => conflict(),
                    });
                }
                if self.pool.revision(&a.on, key).await? != revision {
                    return Ok(conflict());
                }
                let result = json!({"status":"ready","preview_id":id.to_string(),"key":key,"reason":reason,"checks":checks,"changes":changes});
                let proposal = Proposal {
                    id,
                    created: Instant::now(),
                    args: args.clone(),
                    draft: Draft::Edit(EditDraft {
                        action: action.into(),
                        undo: None,
                        revision,
                        source,
                        changes,
                    }),
                };
                Ok((result, Some(proposal)))
            }
        }
    }

    pub(crate) async fn reconcile(
        &self,
        args: &Map<String, Value>,
        id: Uuid,
        prior: Option<&temporal::Guard>,
    ) -> Result<(Value, Option<Proposal>)> {
        let reader = temporal::Reader {
            o: &self.o,
            db: &self.pool,
            user: &self.user,
            purpose: &self.purpose,
            obj: args["object"].as_str().ok_or("missing object")?,
            key: args["key"].as_str().ok_or("missing key")?,
        };
        let (mut data, guard) = reader.reconcile(args, prior).await?;
        let proposal = guard.map(|g| {
            data["preview_id"] = json!(id.to_string());
            Proposal {
                id,
                created: Instant::now(),
                args: args.clone(),
                draft: Draft::Review(g),
            }
        });
        Ok((data, proposal))
    }
    pub(crate) async fn confirm(&self, p: Proposal) -> Result<Value> {
        match &p.draft {
            Draft::Review(g) => Ok(self.reconcile(&p.args, p.id, Some(g)).await?.0),
            Draft::Edit(e) => Ok(self.propose(&e.action, &p.args, p.id, Some(&p)).await?.0),
        }
    }
}

#[test]
fn preview_expires_after_five_minutes() {
    let mut p = Proposal {
        id: Uuid::new_v4(),
        created: Instant::now(),
        args: Map::new(),
        draft: Draft::Edit(EditDraft {
            action: "Fix".into(),
            undo: None,
            revision: 0,
            source: [0; 32],
            changes: Value::Null,
        }),
    };
    assert!(p.valid());
    p.created -= Duration::from_secs(300);
    assert!(!p.valid());
}
