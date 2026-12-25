use super::*;
use std::collections::BTreeSet;

pub struct Reader<'a> {
    pub o: &'a Ontology,
    pub db: &'a Store,
    pub user: &'a str,
    pub purpose: &'a str,
    pub obj: &'a str,
    pub key: &'a str,
}

fn diff(a: &Value, b: &Value) -> Value {
    let mut changes = Map::new();
    for field in [a, b].into_iter().filter_map(Value::as_object).flat_map(Map::keys) {
        if a.get(field) != b.get(field) {
            changes.insert(field.clone(), json!({"before":a[field],"after":b[field]}));
        }
    }
    Value::Object(changes)
}

impl Reader<'_> {
    pub(super) fn allowed(&self, obj: &str, field: &str) -> Result<bool> {
        allowed(
            self.o,
            Some(self.db),
            self.user,
            "read",
            uid("Field", &format!("{obj}.{field}"))?,
            self.purpose,
            "",
        )
    }

    pub async fn get(&self, at: &str, reason: &str) -> Result<Value> {
        let v = replay(self.o, self.db, at).await?;
        get(&v.o, &v.store, self.user, self.purpose, reason, self.obj, self.key).await
    }

    // Compare only ordinary readable fields. Keep decimal and integer text exact for JS.
    async fn records(&self, v: &View, raw: bool, impact: bool) -> Result<(Value, Value)> {
        let ob = self.o.objects.get(self.obj).ok_or("unavailable")?;
        if !self.allowed(self.obj, &ob.key)? {
            return Err("unavailable".into());
        }
        let bare = Store::Replay(Box::new(self.db.clone()), 0);
        let s = session(&v.o, if raw { &bare } else { &v.store }, self.user, self.purpose, "").await?;
        let mut record = Value::Null;
        let mut derived = Map::new();
        for (name, object) in &v.o.objects {
            let table = name.to_lowercase();
            if name != self.obj
                && (!impact
                    || object.sql.is_none()
                    || !self.allowed(name, &object.key)?
                    || !lineage::derivations(std::slice::from_ref(&table), &s.derived)
                        .iter()
                        .any(|(_, deps)| deps.contains(&self.obj.to_lowercase())))
            {
                continue;
            }
            let mut df = s.ctx.table(&table).await?;
            if name == self.obj {
                df = df
                    .filter(cast(Expr::Column(Column::from_name(&object.key)), DataType::Utf8).eq(lit(self.key)))?
                    .limit(0, Some(2))?;
            }
            let mut fields = Vec::new();
            for f in object.properties.keys() {
                if self.allowed(name, f)? {
                    fields.push(Expr::Column(Column::from_name(f)))
                }
            }
            let mut values = Map::new();
            for batch in serve::limits::collect(df.select(fields)?, true).await? {
                for i in 0..batch.num_rows() {
                    let mut row = Map::new();
                    for (field, col) in batch.schema().fields().iter().zip(batch.columns()) {
                        let val = ScalarValue::try_from_array(col, i)?;
                        row.insert(
                            field.name().clone(),
                            if val.is_null() {
                                Value::Null
                            } else {
                                json!(val.cast_to(&DataType::Utf8)?.to_string())
                            },
                        );
                    }
                    let key = row[&object.key].as_str().ok_or("unavailable")?.to_owned();
                    if values.insert(key, Value::Object(row)).is_some() {
                        return Err("unavailable".into());
                    }
                }
            }
            if name == self.obj {
                record = values.remove(self.key).unwrap_or(Value::Null)
            } else {
                derived.insert(name.clone(), Value::Object(values));
            }
        }
        Ok((record, Value::Object(derived)))
    }

    pub async fn compare(&self, from: &str, to: &str, impact: bool) -> Result<Value> {
        let a = replay(self.o, self.db, from).await?;
        let b = replay(self.o, self.db, to).await?;
        let (left, old) = self.records(&a, false, impact).await?;
        let (right, new) = self.records(&b, false, impact).await?;
        if left.is_null() && right.is_null() {
            return Err("unavailable".into());
        }
        let status = if left.is_null() {
            "added"
        } else if right.is_null() {
            "removed"
        } else {
            "present"
        };
        let gaps: Vec<(i64,)> = rows!(
            self.db,
            "SELECT COUNT(*) FROM onto_versions WHERE seq>$1 AND seq<=$2 AND NOT covered",
            a.seq.min(b.seq),
            a.seq.max(b.seq)
        );
        let mut result = json!({"from":from,"to":to,"status":status,"complete":gaps[0].0==0,"effective":diff(&left,&right),
            "source":diff(&self.records(&a,true,false).await?.0,&self.records(&b,true,false).await?.0)});
        if impact {
            let mut impacts = Map::new();
            for (name, before) in old.as_object().ok_or("unavailable")? {
                let after = &new[name];
                let mut changed = Map::new();
                for key in [before, after]
                    .into_iter()
                    .filter_map(Value::as_object)
                    .flat_map(Map::keys)
                    .collect::<BTreeSet<_>>()
                {
                    if before[key] != after[key] {
                        changed.insert(key.clone(), diff(&before[key], &after[key]));
                    }
                }
                impacts.insert(name.clone(), json!({"depends_on":self.obj,"observed_changes":changed}));
            }
            result["impact"] = Value::Object(impacts);
        }
        Ok(result)
    }

    pub async fn timeline(&self, before: &str) -> Result<Value> {
        let mut end = if before.is_empty() {
            i64::MAX
        } else {
            position(self.db, before).await?.0
        };
        let mut entries = Vec::new();
        let mut more = false;
        let mut pending: Option<(Value, Value, Value)> = None;
        'pages: loop {
            const PAGE: &str = "SELECT v.seq,v.cursor,v.ts,v.kind,d.field
                FROM onto_versions v LEFT JOIN onto_decisions d ON d.version=v.cursor
                LEFT JOIN edits e ON e.id=COALESCE(v.edit,d.original)
                WHERE v.project=$1 AND v.covered AND v.seq<$2
                AND (v.kind='snapshot' OR (e.object=$3 AND e.key=$4) OR $5
                OR EXISTS(SELECT 1 FROM onto_batch_edits b JOIN edits m ON m.id=b.edit
                    WHERE b.batch_id=v.cursor AND m.object=$3 AND m.key=$4))
                ORDER BY v.seq DESC LIMIT 16";
            let derived = self.o.objects.get(self.obj).ok_or("unavailable")?.sql.is_some();
            let page: Vec<(i64, String, String, String, Option<String>)> =
                rows!(self.db, PAGE, project()?, end, self.obj, self.key, derived);
            if page.is_empty() {
                break;
            }
            for (seq, cursor, ts, kind, field) in page {
                end = seq;
                let v = replay(self.o, self.db, &cursor).await?;
                let record = self.records(&v, false, false).await?.0;
                let source = self.records(&v, true, false).await?.0;
                if let Some((mut e, last, raw)) = pending.take()
                    && (record != last || source != raw || e.get("decision").is_some())
                {
                    e["changes"] = diff(&record, &last);
                    if entries.len() == 10 {
                        more = true;
                        break 'pages;
                    }
                    entries.push(e);
                }
                let mut entry =
                    json!({"version":cursor,"time":ts,"snapshot":kind=="snapshot","present":!record.is_null()});
                if !derived
                    && let Some(f) = field
                    && self.allowed(self.obj, &f)?
                {
                    entry["decision"] = json!(kind);
                    entry["field"] = json!(f);
                }
                pending = Some((entry, record, source));
            }
        }
        if let Some((e, row, _)) = pending
            && !row.is_null()
        {
            if entries.len() == 10 {
                more = true
            } else {
                entries.push(e)
            }
        }
        if entries.is_empty() {
            return Err("unavailable".into());
        }
        let next = more.then(|| &entries[9]["version"]);
        let head: Vec<(bool,)> = rows!(self.db, "SELECT covered FROM onto_versions ORDER BY seq DESC LIMIT 1");
        Ok(json!({"entries":entries,"next":next,"covered":head[0].0}))
    }
}

impl Reader<'_> {
    pub async fn incoming(&self, name: &str, offset: usize, version: Option<&str>) -> Result<Value> {
        let source = self.o.objects.get(self.obj).ok_or("unavailable")?;
        let link = source.links.get(name).ok_or("unavailable")?;
        let target = &self.o.objects[&link.to];
        if !self.allowed(self.obj, &source.key)?
            || !self.allowed(self.obj, &link.via)?
            || !self.allowed(&link.to, &target.key)?
        {
            return Err("unavailable".into());
        }
        let view = match version {
            Some(v) => Some(replay(self.o, self.db, v).await?),
            None => None,
        };
        let (o, db) = view.as_ref().map_or((self.o, self.db), |v| (&v.o, &v.store));
        let s = session(o, db, self.user, self.purpose, "").await?;
        unique_row(s.ctx.table(link.to.to_lowercase()).await?, target, self.key)
            .await?
            .ok_or("unavailable")?;
        let mut fields = vec![&source.key];
        for field in source.properties.keys() {
            if fields.len() == 4 {
                break;
            }
            if field != &source.key && self.allowed(self.obj, field)? {
                fields.push(field);
            }
        }
        // Count identities before filtering so a duplicate pointing elsewhere also blocks navigation.
        let table = self.obj.to_lowercase();
        let sql = format!(
            r#"SELECT *, count(*) OVER (PARTITION BY arrow_cast("{}", 'Utf8')) AS "__onto.count" FROM "{}""#,
            source.key, table
        );
        let column = |f: &str| Expr::Column(Column::from_name(f));
        let df = s
            .ctx
            .sql(&sql)
            .await?
            .filter(cast(column(&link.via), DataType::Utf8).eq(lit(self.key)))?
            .sort(vec![column(&source.key).sort(true, false)])?
            .limit(offset, Some(11))?
            .select(
                fields
                    .iter()
                    .map(|f| cast(column(f), DataType::Utf8).alias(f.as_str()))
                    .chain([column("__onto.count")]),
            )?;
        let mut rows = Vec::new();
        for batch in serve::limits::collect(df, true).await? {
            for i in 0..batch.num_rows() {
                if batch
                    .column(fields.len())
                    .as_primitive::<datafusion::arrow::datatypes::Int64Type>()
                    .value(i)
                    != 1
                {
                    return Err("unavailable".into());
                }
                let mut row = Map::new();
                for (j, f) in fields.iter().enumerate() {
                    let col = batch.column(j).as_string::<i32>();
                    row.insert(
                        (*f).clone(),
                        if col.is_null(i) {
                            Value::Null
                        } else {
                            json!(col.value(i))
                        },
                    );
                }
                if row[&source.key].as_str().is_none_or(|v| v.trim().is_empty()) {
                    return Err("unavailable".into());
                }
                rows.push(row);
            }
        }
        let next = (rows.len() > 10).then_some(offset + 10);
        rows.truncate(10);
        report_reads(
            db,
            &s,
            self.user,
            self.purpose,
            "",
            "incoming",
            &[table, link.to.to_lowercase()],
        )
        .await?;
        Ok(json!({"rows":rows,"next":next}))
    }
}
