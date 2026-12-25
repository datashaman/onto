use super::*;

pub(super) struct Decision {
    pub seq: i64,
    pub original: i64,
    pub field: String,
    pub kind: &'static str,
    pub evidence: Value,
}

// The sequence is private. Only snapshot cursors and visible decisions leave the server.
pub struct Guard {
    seq: i64,
    original: i64,
    revision: i64,
    snapshot: String,
}

struct Review {
    guard: Guard,
    data: Value,
    source: ScalarValue,
    correction: ScalarValue,
}

fn display(v: &ScalarValue) -> Result<Value> {
    Ok(if v.is_null() {
        Value::Null
    } else {
        json!(v.cast_to(&DataType::Utf8)?.to_string())
    })
}

async fn raw(view: &View, obj: &str, key: &str) -> Result<RecordBatch> {
    let ob = &view.o.objects[obj];
    let ctx = new_ctx();
    ob.register(&ctx, false, &[]).await?;
    unique_row(ctx.table("src").await?, ob, key)
        .await?
        .ok_or_else(|| "missing or ambiguous source key".into())
}

fn scalar(batch: &RecordBatch, field: &str) -> Result<ScalarValue> {
    Ok(ScalarValue::try_from_array(
        batch.column_by_name(field).ok_or("missing field")?,
        0,
    )?)
}

impl Reader<'_> {
    async fn reviews(&self, only: Option<&str>) -> Result<(bool, Vec<Review>)> {
        if !self.o.purposes.contains_key(self.purpose) {
            return Err("unknown purpose".into());
        }
        let db = self.db;
        type Head = (i64, i64, String, String, bool, i64);
        let mut head: Vec<Head> = rows!(
            db,
            "SELECT seq,cut,manifest,(SELECT cursor FROM onto_versions WHERE kind='snapshot' ORDER BY seq DESC LIMIT 1),
             covered,(SELECT COALESCE(MAX(id),0) FROM edits) FROM onto_versions
             WHERE project=$1 AND project=(SELECT identity_id FROM onto_store) ORDER BY seq DESC LIMIT 1",
            project()?
        );
        let (seq, cut, digest, snapshot, covered, max) = head.pop().ok_or("run onto snapshot create first")?;
        let current = replay(self.o, db, &snapshot).await?;
        let fresh = covered && cut == max && manifest(&digest)?.matches(self.o)?;
        // Use the last write per field, including writes made before tracking started.
        type Write = (i64, String, String, Json<Map<String, Value>>, Option<String>);
        let edits: Vec<Write> = rows!(
            db,
            "SELECT e.id,e.object,e.key,e.after,
            (SELECT cursor FROM onto_versions WHERE kind='snapshot' AND seq<=v.seq ORDER BY seq DESC LIMIT 1)
            FROM edits e LEFT JOIN onto_batch_edits b ON b.edit=e.id LEFT JOIN onto_versions v ON (e.id=v.edit OR b.batch_id=v.cursor) AND v.covered
            WHERE e.id<=$1 AND ($2='' OR (e.object=$2 AND e.key=$3)) ORDER BY e.id",
            cut,
            self.obj,
            self.key
        );
        let mut active = BTreeMap::new();
        let mut revision = 0;
        for (id, obj, key, Json(after), base) in edits {
            revision = id;
            let ob = self.o.objects.get(&obj).ok_or("missing object")?;
            if !self.allowed(&obj, &ob.key)? {
                continue;
            }
            for (field, value) in after {
                if only.is_some_and(|f| f != field) || !self.allowed(&obj, &field)? {
                    continue;
                }
                let k = (obj.clone(), key.clone(), field);
                if value == json!({"release":true}) {
                    active.remove(&k);
                } else {
                    active.insert(k, (id, base.clone(), value));
                }
            }
        }
        let keeps: Vec<(i64, String, String)> = rows!(
            db,
            "SELECT d.original,d.field,
            (SELECT cursor FROM onto_versions WHERE kind='snapshot' AND seq<=v.seq ORDER BY seq DESC LIMIT 1)
            FROM onto_decisions d JOIN onto_versions v ON d.version=v.cursor WHERE v.kind='keep' AND v.seq<=$1 ORDER BY v.seq",
            seq
        );
        let keeps: BTreeMap<_, _> = keeps.into_iter().map(|(id, f, s)| ((id, f), s)).collect();
        let mut reviews = Vec::new();
        // Retain at most one historical input set alongside the current capture.
        let mut previous_view = None;
        for ((obj, key, field), (original, base, value)) in active {
            let baseline = keeps.get(&(original, field.clone())).or(base.as_ref());
            if baseline == Some(&snapshot) {
                continue;
            }
            let source = scalar(&raw(&current, &obj, &key).await?, &field)?;
            let text = match value {
                Value::String(s) => s,
                other => other.to_string(),
            };
            let correction = ScalarValue::Utf8(Some(text)).cast_to(&source.data_type())?;
            let mut data = json!({"object":obj,"key":key,"field":field,"snapshot":snapshot,"baseline":baseline,
                "source":display(&source)?,"correction":display(&correction)?,"matches":source==correction});
            if let Some(cursor) = baseline {
                if !matches!(&previous_view, Some((id, _)) if id == cursor) {
                    drop(previous_view.take());
                    previous_view = Some((cursor.clone(), replay(self.o, db, cursor).await?));
                }
                let (_, view) = previous_view.as_ref().ok_or("missing baseline")?;
                let previous = scalar(&raw(view, &obj, &key).await?, &field)?;
                if previous == source {
                    continue;
                }
                data["previous"] = display(&previous)?;
            }
            let mut actions = Vec::new();
            for (name, a) in &self.o.actions {
                if a.on == obj
                    && a.set.len() == 1
                    && a.set[0] == field
                    && a.execute.is_none()
                    && a.approval.is_none()
                    && allowed(
                        self.o,
                        Some(db),
                        self.user,
                        &format!("act:{name}"),
                        uid("Object", &obj)?,
                        self.purpose,
                        "any reason",
                    )?
                {
                    actions.push(name);
                }
            }
            data["actions"] = json!(actions);
            reviews.push(Review {
                data,
                source,
                correction,
                guard: Guard {
                    seq,
                    original,
                    revision,
                    snapshot: snapshot.clone(),
                },
            });
        }
        Ok((fresh, reviews))
    }

    pub async fn conflicts(&self, offset: usize, limit: usize) -> Result<Value> {
        let (fresh, rows) = self.reviews(None).await?;
        let total = rows.len();
        let end = offset.saturating_add(limit);
        let items: Vec<_> = rows.into_iter().skip(offset).take(limit).map(|r| r.data).collect();
        Ok(
            json!({"purpose":self.purpose,"status":if fresh {"current"}else{"outdated"},
            "items":items,"total":total,"next":(end<total).then_some(end)}),
        )
    }

    pub async fn reconcile(&self, args: &Map<String, Value>, prior: Option<&Guard>) -> Result<(Value, Option<Guard>)> {
        let text = |k: &str| args.get(k).and_then(Value::as_str).ok_or("missing argument");
        let field = text("field")?;
        let name = text("action")?;
        let reason = text("reason")?;
        let reject = |status: &str| Ok((json!({"status":status}), None));
        if self.obj.is_empty() || reason.trim().is_empty() {
            return reject("rejected");
        }
        let Ok((fresh, mut reviews)) = self.reviews(Some(field)).await else {
            return reject("unavailable");
        };
        let Some(r) = reviews.pop() else {
            return reject("conflict");
        };
        if !fresh
            || text("snapshot")? != r.guard.snapshot
            || prior.is_some_and(|p| {
                p.original != r.guard.original || p.revision != r.guard.revision || p.snapshot != r.guard.snapshot
            })
        {
            return reject("conflict");
        }
        if !r.data["actions"]
            .as_array()
            .is_some_and(|names| names.iter().any(|n| n == name))
            || !allowed(
                self.o,
                Some(self.db),
                self.user,
                &format!("act:{name}"),
                uid("Object", self.obj)?,
                self.purpose,
                reason,
            )?
        {
            return reject("unavailable");
        }
        let action = &self.o.actions[name];
        let ob = &self.o.objects[self.obj];
        let row = unique_row(current(self.obj, ob, self.db).await?, ob, self.key)
            .await?
            .ok_or("missing row")?;
        if scalar(&row, field)? != r.correction {
            return reject("conflict");
        }
        let (kind, target) = match (text("decision")?, args.get("value")) {
            ("keep", None) => ("keep", r.correction.clone()),
            ("accept", None) => ("accept", r.source.clone()),
            ("replace", Some(Value::String(v))) => {
                let Ok(new) = ScalarValue::Utf8(Some(v.clone())).cast_to(&r.source.data_type()) else {
                    return reject("rejected");
                };
                if new.is_null() {
                    return reject("rejected");
                }
                if new == r.correction {
                    return reject("use_keep");
                }
                if new == r.source {
                    return reject("use_accept");
                }
                ("replace", new)
            }
            _ => return reject("rejected"),
        };
        let proposed: Vec<_> = row
            .schema()
            .fields()
            .iter()
            .map(|f| {
                if f.name() == field {
                    lit(target.clone()).alias(field)
                } else {
                    Expr::Column(Column::from_name(f.name()))
                }
            })
            .collect();
        let ctx = new_ctx();
        ctx.register_table("proposed", ctx.read_batch(row)?.select(proposed)?.into_view())?;
        if failed_rule(action, &ctx).await?.is_some() {
            return reject("rejected");
        }
        let result = display(&target)?;
        let Some(p) = prior else {
            return Ok((
                json!({"status":"ready","review":r.data,"decision":kind,"result":result,"action":name}),
                Some(r.guard),
            ));
        };
        let mut before = Map::new();
        before.insert(field.into(), display(&r.correction)?);
        let mut after = Map::new();
        after.insert(
            field.into(),
            if kind == "accept" {
                json!({"release":true})
            } else {
                result.clone()
            },
        );
        let evidence = json!({"object":self.obj,"key":self.key,"field":field,"original":p.original,
            "review":r.data,"action":name,"purpose":self.purpose,"actor":self.user,"reason":reason,"result":result});
        let edit = Edit {
            user: self.user,
            purpose: self.purpose,
            action: name,
            object: self.obj,
            key: self.key,
            reason,
            revision: p.revision,
            before,
            after,
            undo: None,
            decision: Some(Decision {
                seq: p.seq,
                original: p.original,
                kind,
                field: field.into(),
                evidence,
            }),
        };
        let Some(receipt) = publish(self.o, self.db, Some(edit)).await? else {
            return reject("conflict");
        };
        Ok((
            json!({"status":"recorded","decision":kind,"decision_id":receipt.version,"version":receipt.version}),
            None,
        ))
    }
}

pub async fn merge_history(db: &Store, obj: &str, key: &str, history: &mut Vec<Value>) -> Result<()> {
    type Entry = (i64, Option<i64>, String, String, String, String);
    let decisions: Vec<Entry> = rows!(
        db,
        "SELECT v.cut,v.edit,v.cursor,v.ts,v.kind,d.evidence FROM onto_decisions d JOIN onto_versions v ON d.version=v.cursor
        JOIN edits e ON e.id=d.original WHERE e.object=$1 AND e.key=$2 ORDER BY v.seq",
        obj, key
    );
    for (cut, edit, version, time, kind, evidence) in decisions {
        let mut data: Value = serde_json::from_str(&evidence)?;
        data["version"] = json!(version);
        data["decision_id"] = json!(version);
        data["timestamp"] = json!(time);
        data["decision"] = json!(kind);
        if let Some(id) = edit {
            let row = history
                .iter_mut()
                .find(|r| r["id"] == id)
                .ok_or("missing decision edit")?;
            row.as_object_mut()
                .ok_or("invalid edit")?
                .extend(data.as_object().ok_or("invalid evidence")?.clone());
        } else {
            let index = history
                .iter()
                .position(|r| r["id"].as_i64().is_some_and(|n| n > cut))
                .unwrap_or(history.len());
            history.insert(index, data);
        }
    }
    Ok(())
}

#[test]
fn decimal_review_round_trips_without_binary_floats() {
    let amount = ScalarValue::Decimal128(Some(900719925474099301), 22, 2);
    let text = display(&amount).unwrap();
    assert_eq!(text, "9007199254740993.01");
    let typed = ScalarValue::Utf8(Some(text.as_str().unwrap().into()))
        .cast_to(&amount.data_type())
        .unwrap();
    assert_eq!(typed, amount);
    assert_ne!(typed, ScalarValue::Decimal128(Some(900719925474099302), 22, 2));
}
