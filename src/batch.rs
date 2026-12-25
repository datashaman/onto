//! A single commit of ordinary corrections. No approval or external side effects.
use super::*;
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub action: String,
    pub key: String,
    pub params: Map<String, Value>,
    #[serde(default, deserialize_with = "security::required_if_present")]
    pub expected_version: Option<String>,
}

pub fn check(o: &Ontology, steps: &[Step], reason: &str) -> Result<()> {
    if !(2..=50).contains(&steps.len()) || reason.trim().is_empty() {
        return Err("a batch requires 2 to 50 corrections and a reason".into());
    }
    let mut targets = BTreeSet::new();
    for step in steps {
        let a = o.actions.get(&step.action).ok_or("unknown batch action")?;
        if a.approval.is_some() || a.execute.is_some() {
            return Err("approval and execution actions cannot be batched".into());
        }
        if !targets.insert((&a.on, &step.key)) {
            return Err("duplicate batch target".into());
        }
        if step.params.len() != a.set.len() || !a.set.iter().all(|k| step.params.contains_key(k)) {
            return Err("incorrect batch fields".into());
        }
        if o.security.is_some() != step.expected_version.is_some() {
            return Err("expected_version is required only in shared mode".into());
        }
    }
    Ok(())
}

pub async fn local(
    o: &Ontology,
    db: &Store,
    user: &str,
    purpose: &str,
    steps: &[Step],
    reason: &str,
    preview: bool,
) -> Result<Value> {
    check(o, steps, reason)?;
    let mut edits = Vec::new();
    for step in steps {
        let object = &o.actions[&step.action].on;
        let revision = db.revision(object, &step.key).await?;
        let Validation::Accepted(before, after, false) = validate(
            o,
            Input::Store(db),
            user,
            purpose,
            &step.action,
            &step.key,
            &step.params,
            reason,
        )
        .await?
        else {
            return Err("batch denied or rejected by an action rule".into());
        };
        edits.push(temporal::BatchEdit {
            step,
            object,
            revision,
            before,
            after,
        });
    }
    if preview {
        return Ok(json!({"status":"preview","count":steps.len()}));
    }
    let result = temporal::commit_batch(o, db, user, purpose, reason, &edits).await?;
    for (i, e) in edits.iter().enumerate() {
        let objects = [e.object.to_lowercase()];
        lineage::emit(lineage::event(
            &format!("{purpose}.{}", e.step.action),
            user,
            purpose,
            &objects,
            &objects,
            json!({"editId":result["edit_ids"][i],"batchId":result["batch_id"]}),
        ))
        .await;
    }
    Ok(result)
}
