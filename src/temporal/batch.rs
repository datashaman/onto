use super::*;

pub(crate) struct BatchEdit<'a> {
    pub step: &'a crate::batch::Step,
    pub object: &'a str,
    pub revision: i64,
    pub before: Map<String, Value>,
    pub after: Map<String, Value>,
}

/// A version is a commit position. Never expose an intermediate edit cut.
pub(crate) async fn commit_batch(
    o: &Ontology,
    db: &Store,
    user: &str,
    purpose: &str,
    reason: &str,
    edits: &[BatchEdit<'_>],
) -> Result<Value> {
    let cursor = Uuid::new_v4().to_string();
    let result = locked!(db, tx, {
        let head: Option<(i64, String, String, i64, bool)> = sqlx::query_as(
            "SELECT seq,project,manifest,cut,covered FROM onto_versions ORDER BY seq DESC LIMIT 1",
        )
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((_, identity, source, cut, covered)) = &head {
            let max: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id),0) FROM edits")
                .fetch_one(&mut *tx)
                .await?;
            if !covered
                || max != *cut
                || project()? != *identity
                || !manifest(source)?.matches(o)?
            {
                return Err("refresh the snapshot before a batch".into());
            }
            let retired: String =
                sqlx::query_scalar("SELECT retired FROM onto_store WHERE identity_id=$1")
                    .bind(identity)
                    .fetch_one(&mut *tx)
                    .await?;
            let retired = retired_keys(&retired)?;
            if edits
                .iter()
                .any(|e| retired.contains(&hash(format!("{}:{}", e.object, e.step.key).as_bytes())))
            {
                return Err("retired key reused".into());
            }
        }
        let mut ids = Vec::new();
        for e in edits {
            let id: i64 = sqlx::query_scalar(INSERT_EDIT)
                .bind(user)
                .bind(purpose)
                .bind(reason)
                .bind(&e.step.action)
                .bind(e.object)
                .bind(&e.step.key)
                .bind(Json(&e.before))
                .bind(Json(&e.after))
                .bind(e.revision)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or("batch conflict, reread all targets")?;
            sqlx::query("INSERT INTO onto_batch_edits(batch_id,edit) VALUES($1,$2)")
                .bind(&cursor)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            ids.push(id);
        }
        let mut data = json!({"status":"recorded","batch_id":cursor,"edit_ids":ids});
        if let Some((seq, identity, source, _, _)) = head {
            sqlx::query("INSERT INTO onto_versions(seq,cursor,ts,project,kind,manifest,cut,covered) VALUES($1,$2,$3,$4,'batch',$5,$6,true)")
                .bind(seq+1).bind(&cursor).bind(chrono::Utc::now().to_rfc3339()).bind(identity).bind(source)
                .bind(ids.last().ok_or("empty batch")?).execute(&mut *tx).await?;
            data["version"] = json!(cursor);
        }
        data
    });
    Ok(result)
}
