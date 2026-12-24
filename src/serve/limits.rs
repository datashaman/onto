use super::*;
use datafusion::execution::memory_pool::{MemoryConsumer, MemoryReservation};
use datafusion::error::DataFusionError;
use std::cell::Cell;

pub struct Limits {
    pub concurrency: usize,
    pub timeout: Duration,
    pub memory: usize,
    pub rows: usize,
    pub bytes: usize,
    pub shutdown: Duration,
}

const SETTINGS: [(&str, usize, usize, usize); 6] = [
    ("ONTO_MAX_IN_FLIGHT", 8, 1, 120),
    ("ONTO_QUERY_TIMEOUT_MS", 15000, 100, 120000),
    ("ONTO_QUERY_MEMORY_MIB", 256, 16, 4096),
    ("ONTO_MAX_RESULT_ROWS", 1000, 1, 100000),
    ("ONTO_MAX_RESULT_BYTES", 1048576, 1024, 16777216),
    ("ONTO_SHUTDOWN_TIMEOUT_MS", 30000, 1000, 300000),
];

fn parse(value: &str, min: usize, max: usize) -> Option<usize> {
    value.bytes().all(|b| b.is_ascii_digit()).then(|| value.parse().ok()).flatten().filter(|v| (min..=max).contains(v))
}

pub fn load() -> std::result::Result<Limits, &'static str> {
    let mut values = [0; 6];
    for (v, (key, default, min, max)) in values.iter_mut().zip(SETTINGS) {
        *v = match std::env::var(key) {
            Ok(s) => parse(&s, min, max).ok_or(key)?,
            Err(std::env::VarError::NotPresent) => default,
            Err(_) => return Err(key),
        };
    }
    let [concurrency, timeout, memory, rows, bytes, shutdown] = values;
    Ok(Limits {
        concurrency,
        timeout: Duration::from_millis(timeout as u64),
        memory: memory * 1024 * 1024,
        rows,
        bytes,
        shutdown: Duration::from_millis(shutdown as u64),
    })
}

tokio::task_local! {
    static BUDGET: Budget;
}

struct Budget {
    deadline: Cell<Option<tokio::time::Instant>>,
    bytes: usize,
    reservation: MemoryReservation,
    reason: Cell<Option<&'static str>>,
    rows: usize,
}

pub async fn scoped<T>(limits: &Limits, work: impl Future<Output = T>) -> T {
    let pool = &RUNTIME.get().unwrap().memory_pool;
    let reservation = MemoryConsumer::new("Onto materialization").register(pool);
    BUDGET
        .scope(
            Budget {
                reservation,
                deadline: Cell::new(None),
                reason: Cell::new(None),
                rows: limits.rows,
                bytes: limits.bytes,
            },
            work,
        )
        .await
}

pub fn init(limits: &Limits) -> Result<()> {
    let runtime = datafusion::execution::runtime_env::RuntimeEnvBuilder::new().with_memory_limit(limits.memory, 1.0).build_arc()?;
    RUNTIME.set(runtime).map_err(|_| "runtime already initialized".into())
}

pub fn active() -> bool {
    BUDGET.try_with(|_| ()).is_ok()
}

pub fn start(deadline: tokio::time::Instant) {
    BUDGET.with(|b| b.deadline.set(Some(deadline)));
}

pub fn deadline() -> Option<tokio::time::Instant> {
    BUDGET.try_with(|b| b.deadline.get()).ok().flatten()
}

pub async fn statement_timeout(conn: &mut sqlx::PgConnection) -> Result<()> {
    statement_timeout_at(conn, deadline()).await
}

pub async fn statement_timeout_at(conn: &mut sqlx::PgConnection, deadline: Option<tokio::time::Instant>) -> Result<()> {
    if let Some(end) = deadline {
        // Rounding down can surface a database error before the request deadline.
        let remaining = end.saturating_duration_since(tokio::time::Instant::now());
        let ms = remaining.as_nanos().div_ceil(1_000_000).max(1);
        sqlx::query("SELECT set_config('statement_timeout', $1, true)").bind(ms.to_string()).execute(conn).await?;
    }
    Ok(())
}

pub fn encode(value: &Value) -> Bytes {
    struct Body {
        data: Vec<u8>,
        limit: usize,
    }
    impl std::io::Write for Body {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if buf.len() > self.limit - self.data.len() {
                return Err(std::io::ErrorKind::FileTooLarge.into());
            }
            self.data.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    if let Ok(Some(limit)) = BUDGET.try_with(|b| b.deadline.get().map(|_| b.bytes)) {
        let mut body = Body { data: vec![], limit };
        if serde_json::to_writer(&mut body, value).is_err() {
            mark("result_bytes");
            return Bytes::new();
        }
        return body.data.into();
    }
    Bytes::from(value.to_string())
}

pub fn mark(reason: &'static str) {
    let _ = BUDGET.try_with(|b| b.reason.set(Some(reason)));
}

pub fn finish() -> Option<&'static str> {
    BUDGET.with(|b| {
        b.deadline.set(None);
        b.reason.get()
    })
}

pub fn reserve(bytes: usize) -> Result<()> {
    if let Ok(Err(e)) = BUDGET.try_with(|b| b.reservation.try_grow(bytes)) {
        mark("memory");
        return Err(e.into());
    }
    Ok(())
}

/// A source's own error from inside a scan (coverage, connection), so callers can still match its type.
fn unwrap(e: DataFusionError) -> Box<dyn Error + Send + Sync> {
    match e {
        DataFusionError::External(inner) => inner,
        DataFusionError::Context(_, inner) | DataFusionError::Diagnostic(_, inner) => unwrap(*inner),
        e => e.into(),
    }
}

pub async fn collect(df: DataFrame, final_rows: bool) -> Result<Vec<RecordBatch>> {
    let Ok(limit) = BUDGET.try_with(|b| b.rows) else { return df.collect().await.map_err(unwrap) };
    let mut stream = df.execute_stream().await.map_err(unwrap)?;
    let mut batches = Vec::new();
    let mut count = 0;
    while let Some(batch) = stream.try_next().await.map_err(unwrap)? {
        count += batch.num_rows();
        if final_rows && count > limit {
            mark("result_rows");
            return Err("result row limit".into());
        }
        reserve(batch.get_array_memory_size())?;
        batches.push(batch);
    }
    if final_rows && let Some(first) = batches.first() {
        // Arrow pads every row to the widest cell. A single long value can amplify a small batch.
        use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
        let options = FormatOptions::default().with_display_error(true);
        let mut widths: Vec<_> = first.schema().fields().iter().map(|f| f.name().len()).collect();
        let mut lines = count + 4;
        for batch in &batches {
            for (column, width) in batch.columns().iter().zip(&mut widths) {
                let format = ArrayFormatter::try_new(column, &options)?;
                for row in 0..batch.num_rows() {
                    let value = format.value(row).to_string();
                    lines += value.as_bytes().iter().filter(|&&c| c == b'\n').count();
                    *width = (*width).max(value.len());
                }
            }
        }
        let padded = widths.iter().map(|w| w + 3).sum::<usize>().saturating_mul(lines);
        reserve(padded.saturating_mul(2))?;
    }
    Ok(batches)
}

#[cfg(test)]
#[test]
fn ranges() {
    for (_, default, min, max) in SETTINGS {
        for n in [min, max, default] {
            assert_eq!(parse(&n.to_string(), min, max), Some(n));
        }
        for bad in ["", " 1", "1 ", "+1", "-1", "1.0", "１２", &(min - 1).to_string(), &(max + 1).to_string()] {
            assert_eq!(parse(bad, min, max), None);
        }
    }
}
