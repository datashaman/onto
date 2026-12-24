//! OpenLineage run events for queries and actions, sent to `$OPENLINEAGE_URL/api/v1/lineage`
//! (the OpenLineage clients' convention). Unset means no events. Only completed runs are sent:
//! refused or failed requests moved no data, and they are the edit log's and audit log's job.
//! SQL text, justifications and reasons are left out, since they can contain identifiers.

use std::collections::{BTreeMap, BTreeSet};

use datafusion::{
    common::tree_node::TreeNodeRecursion,
    logical_expr::LogicalPlan,
};
use serde_json::{Value, json};

const NAMESPACE: &str = "onto";
// Any URI is valid; onto has no public home to point at yet.
const PRODUCER: &str = "urn:onto";
const SCHEMA: &str = "https://openlineage.io/spec/2-0-2/OpenLineage.json#/definitions/RunEvent";

/// Object tables a planned query reads, including inside subqueries. DataFusion inlines each view
/// as an alias over the view's plan; matching that plan exactly, not just the alias name, keeps
/// `FROM agent AS listing` or a CTE named `listing` from being counted as a read of `listing`.
pub fn tables(plan: &LogicalPlan, views: &[(String, LogicalPlan)]) -> Vec<String> {
    let mut names = BTreeSet::new();
    let _ = plan.apply_with_subqueries(|n| {
        if let LogicalPlan::SubqueryAlias(a) = n
            && let Some((name, _)) = views.iter().find(|(name, p)| a.alias.table() == name && a.input.as_ref() == p)
        {
            names.insert(name.clone());
            // The view's insides are the private sources; never report those.
            return Ok(TreeNodeRecursion::Jump);
        }
        Ok(TreeNodeRecursion::Continue)
    });
    names.into_iter().collect()
}

/// Each derived object a query depended on, directly or through other derived objects, with its inputs.
pub fn derivations(inputs: &[String], derived: &BTreeMap<String, Vec<String>>) -> Vec<(String, Vec<String>)> {
    let mut seen = BTreeSet::new();
    let mut todo = inputs.to_vec();
    let mut out = Vec::new();
    while let Some(t) = todo.pop() {
        if let Some(from) = derived.get(&t)
            && seen.insert(t.clone())
        {
            todo.extend(from.iter().cloned());
            out.push((t, from.clone()));
        }
    }
    out
}

/// One COMPLETE event. Callers put the purpose in query and action job names, so lineage graphs
/// show who reads what for which purpose.
pub fn event(job: &str, user: &str, purpose: &str, inputs: &[String], outputs: &[String], extra: Value) -> Value {
    let datasets = |names: &[String]| names.iter().map(|n| json!({ "namespace": NAMESPACE, "name": n })).collect::<Vec<_>>();
    let mut facet = json!({
        "_producer": PRODUCER,
        "_schemaURL": "urn:onto:OntoRunFacet",
        "actor": user,
        "purpose": purpose,
    });
    if let (Some(f), Value::Object(extra)) = (facet.as_object_mut(), extra) {
        f.extend(extra);
    }
    json!({
        "eventType": "COMPLETE",
        "eventTime": chrono::Utc::now().to_rfc3339(),
        "run": { "runId": uuid::Uuid::new_v4().to_string(), "facets": { "onto": facet } },
        "job": { "namespace": NAMESPACE, "name": job },
        "inputs": datasets(inputs),
        "outputs": datasets(outputs),
        "producer": PRODUCER,
        "schemaURL": SCHEMA,
    })
}

/// Send if configured. A lineage outage must not fail the request, so errors only go to stderr
/// (stdout carries the MCP protocol).
pub async fn emit(event: Value) {
    // Tests write real edits under made-up purposes; keep them out of the lineage server.
    if cfg!(test) || std::env::args().nth(1).as_deref() == Some("demo") {
        return;
    }
    let Ok(base) = std::env::var("OPENLINEAGE_URL") else { return };
    let url = format!("{}/api/v1/lineage", base.trim_end_matches('/'));
    let sent = async {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(2))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()?
            .post(url)
            .json(&event)
            .send()
            .await?
            .error_for_status()
    }
    .await;
    match sent {
        Ok(response) if !response.status().is_success() => eprintln!("openlineage: {}", response.status()),
        Ok(_) => {}
        Err(e) => eprintln!("openlineage: {}", e.without_url()),
    }
}

#[cfg(test)]
mod tests {
    use datafusion::prelude::*;

    use super::*;

    #[tokio::test]
    async fn tables_are_the_objects_read_not_aliases_or_private_sources() {
        let ctx = SessionContext::new();
        ctx.sql("CREATE TABLE src (id INT, x INT)").await.unwrap();
        let mut views = Vec::new();
        for t in ["agent", "listing", "street"] {
            let df = ctx.sql(&format!("SELECT id, x + {} AS x FROM src", views.len())).await.unwrap();
            views.push((t.to_string(), df.logical_plan().clone()));
            ctx.register_table(t, df.into_view()).unwrap();
        }
        let read = async |sql: &str| tables(ctx.sql(sql).await.unwrap().logical_plan(), &views);
        assert_eq!(
            read("SELECT a.id FROM agent a JOIN listing l ON a.id = l.x WHERE l.x IN (SELECT id FROM street)").await,
            ["agent", "listing", "street"]
        );
        assert_eq!(read("SELECT * FROM agent AS listing").await, ["agent"]);
        assert_eq!(read("WITH listing AS (SELECT * FROM street) SELECT * FROM listing").await, ["street"]);
    }

    #[test]
    fn derivations_follow_chains_once() {
        let derived = BTreeMap::from([
            ("streetstats".to_string(), vec!["listing".to_string(), "street".to_string()]),
            ("hotstreets".to_string(), vec!["streetstats".to_string()]),
        ]);
        let got = derivations(&["hotstreets".into(), "streetstats".into(), "agent".into()], &derived);
        let names: BTreeSet<_> = got.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!((got.len(), names), (2, BTreeSet::from(["hotstreets", "streetstats"])));
    }

    #[test]
    fn event_names_job_by_purpose_and_carries_facets() {
        let e = event("listing-maintenance.CorrectPrice", "ana", "listing-maintenance", &["listing".into()], &["listing".into()], json!({ "editId": 7 }));
        assert_eq!(e["job"]["name"], "listing-maintenance.CorrectPrice");
        assert_eq!(e["outputs"][0], json!({ "namespace": "onto", "name": "listing" }));
        let f = &e["run"]["facets"]["onto"];
        assert_eq!((&f["actor"], &f["purpose"], &f["editId"]), (&json!("ana"), &json!("listing-maintenance"), &json!(7)));
        assert!(uuid::Uuid::parse_str(e["run"]["runId"].as_str().unwrap()).is_ok());
    }
}
