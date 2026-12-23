use super::*;

pub(super) struct Work {
    pub mode: &'static str,
    pub reason: &'static str,
    pub events: i64,
    pub keys: i64,
}

impl Tracking {
    pub(super) async fn pending(&self, rule: &Rule, tenant: &str) -> Result<Value> {
        let mut db = rule.writer().await?;
        let mut tx = postgres::read_only(&mut db).await?;
        let row = sqlx::query(AssertSqlSafe(format!(
            r#"SELECT count(*),
            extract(epoch from clock_timestamp()-min(created_at))::bigint
            FROM {} WHERE tenant COLLATE "C"=$1"#,
            self.outbox
        )))
        .bind(tenant)
        .fetch_one(&mut *tx)
        .await?;
        Ok(
            json!({"events":row.try_get::<i64,_>(0)?,"oldest_age_seconds":row.try_get::<Option<i64>,_>(1)?}),
        )
    }

    pub(super) async fn capture(
        &self,
        db: &mut PgConnection,
        rule: &Rule,
        tenant: &str,
        month: &str,
        filter: &str,
        full: bool,
    ) -> Result<Work> {
        let schema_sql="SELECT c.relkind='r' AND c.relpersistence='p'
          AND NOT EXISTS(SELECT FROM pg_inherits WHERE inhparent=c.oid OR inhrelid=c.oid)
          AND NOT EXISTS(SELECT FROM pg_index WHERE indrelid=c.oid AND indisunique AND NOT indisprimary)
          AND EXISTS(SELECT FROM pg_attribute a JOIN pg_constraint p ON p.conrelid=a.attrelid
            AND p.contype='p' AND p.conkey=ARRAY[a.attnum]
            WHERE a.attrelid=c.oid AND attname='id' AND atttypid='bigint'::regtype AND attidentity='a')
          AND (SELECT count(*) FROM pg_attribute WHERE attrelid=c.oid AND attnotnull AND
            ((attname='tenant' AND atttypid='text'::regtype)
            OR (attname='month' AND atttypid='date'::regtype)
            OR (attname='created_at' AND atttypid='timestamptz'::regtype AND EXISTS(
                SELECT FROM pg_attrdef WHERE adrelid=c.oid AND adnum=attnum
                AND pg_get_expr(adbin, adrelid)='clock_timestamp()'))))=3
          AND EXISTS(SELECT FROM pg_attribute a JOIN pg_attribute b USING(attname,atttypid,atttypmod,attcollation)
            WHERE a.attrelid=c.oid AND b.attrelid=$2::text::regclass AND a.attname=$3 AND NOT a.attnotnull
            AND (a.attcollation=0 OR EXISTS(SELECT FROM pg_collation WHERE oid=a.attcollation AND collisdeterministic)))
          FROM pg_class c WHERE c.oid=$1::text::regclass";
        let valid: bool = sqlx::query_scalar(schema_sql)
            .bind(&self.outbox)
            .bind(&rule.target)
            .bind(&self.dimension)
            .fetch_one(&mut *db)
            .await?;
        if !valid {
            return Err("invalid outbox".into());
        }
        let dim = quote(&self.dimension);
        sqlx::query(AssertSqlSafe(format!(
            r#"CREATE TEMP TABLE captured ON COMMIT DROP AS
            SELECT id,{dim} AS k,month FROM {} WHERE tenant COLLATE "C"=$1
            AND month >= $2::text::date AND month < $2::text::date+interval '1 month'"#,
            self.outbox
        )))
        .bind(tenant)
        .bind(month)
        .execute(&mut *db)
        .await?;
        let (events, keys, marker, invalid): (i64, i64, bool, bool) = sqlx::query_as(
            "SELECT count(*),count(distinct k),count(*)>count(k),
            count(*) FILTER(WHERE month<>$1::text::date)>0 FROM pg_temp.captured",
        )
        .bind(month)
        .fetch_one(&mut *db)
        .await?;
        if invalid {
            return Err("invalid event month".into());
        }
        let (initialized, failed): (bool, bool) = sqlx::query_as(AssertSqlSafe(format!(
            r#"SELECT
            covered_at IS NOT NULL AND published_at IS NOT NULL AND revision IS NOT NULL,failed
            FROM {} WHERE tenant COLLATE "C"=$1 AND month=$2::text::date"#,
            rule.ledger
        )))
        .bind(tenant)
        .bind(month)
        .fetch_one(&mut *db)
        .await?;
        let (mode, reason) = if full {
            ("full", "requested")
        } else if !initialized {
            ("full", "initial")
        } else if failed {
            ("full", "retry")
        } else if marker {
            ("full", "marker")
        } else if events == 0 {
            ("checked", "idle")
        } else {
            let sql = format!(
                "SELECT EXISTS(SELECT FROM {} WHERE {filter}
                AND {dim} NOT IN (SELECT k FROM pg_temp.captured))",
                rule.target
            );
            let unaffected: bool = sqlx::query_scalar(AssertSqlSafe(sql))
                .bind(tenant)
                .bind(month)
                .fetch_one(&mut *db)
                .await?;
            if unaffected {
                ("incremental", "changes")
            } else {
                ("full", "all")
            }
        };
        Ok(Work {
            mode,
            reason,
            events,
            keys,
        })
    }

    pub(super) async fn consume(&self, db: &mut PgConnection, work: &Work) -> Result<()> {
        // Lower sequence numbers may still be uncommitted when we take the snapshot.
        let removed = sqlx::query(AssertSqlSafe(format!(
            "DELETE FROM {} e USING pg_temp.captured c WHERE e.id=c.id",
            self.outbox
        )))
        .execute(db)
        .await?
        .rows_affected();
        if removed != work.events as u64 {
            return Err("event acknowledgement failed".into());
        }
        Ok(())
    }
}
