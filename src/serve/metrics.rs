use super::*;
use std::{collections::BTreeMap, fmt::Write};

const BUCKETS: [u64; 10] = [10, 50, 100, 250, 500, 1000, 2000, 5000, 10000, 30000];

#[derive(Default)]
struct Histogram {
    buckets: [u64; 10],
    count: u64,
    sum: Duration,
}

#[derive(Default)]
pub(super) struct Metrics {
    requests: BTreeMap<(&'static str, &'static str), u64>,
    durations: BTreeMap<&'static str, Histogram>,
    pub in_flight: usize,
    pub accepting: bool,
    pub generation: u64,
    limits: BTreeMap<&'static str, u64>,
    pub reloads: [u64; 2],
}

impl Metrics {
    pub fn render(&self, ready: bool) -> Reply {
        let mut text = format!(
            "# TYPE onto_ready gauge\nonto_ready {}\n# TYPE onto_requests_in_flight gauge\nonto_requests_in_flight {}\n",
            u8::from(ready),
            self.in_flight
        );
        text.push_str("# TYPE onto_reload_total counter\n");
        for (outcome, count) in ["failure", "success"].into_iter().zip(self.reloads) {
            writeln!(text, "onto_reload_total{{outcome=\"{outcome}\"}} {count}").unwrap();
        }
        text.push_str("# TYPE onto_requests_total counter\n");
        for ((op, outcome), count) in &self.requests {
            writeln!(text, "onto_requests_total{{operation=\"{op}\",outcome=\"{outcome}\"}} {count}").unwrap();
        }
        text.push_str("# TYPE onto_limit_rejections_total counter\n");
        for reason in ["concurrency", "memory", "deadline", "result_rows", "result_bytes"] {
            writeln!(
                text,
                "onto_limit_rejections_total{{reason=\"{reason}\"}} {}",
                self.limits.get(reason).copied().unwrap_or_default()
            )
            .unwrap();
        }
        let name = "onto_request_duration_seconds";
        writeln!(text, "# TYPE {name} histogram").unwrap();
        for (op, h) in &self.durations {
            for (ms, count) in BUCKETS.into_iter().zip(h.buckets) {
                writeln!(text, "{name}_bucket{{operation=\"{op}\",le=\"{}\"}} {count}", ms as f64 / 1000.).unwrap();
            }
            writeln!(text, "{name}_bucket{{operation=\"{op}\",le=\"+Inf\"}} {}", h.count).unwrap();
            writeln!(text, "{name}_count{{operation=\"{op}\"}} {}", h.count).unwrap();
            writeln!(text, "{name}_sum{{operation=\"{op}\"}} {}", h.sum.as_secs_f64()).unwrap();
        }
        Response::builder()
            .header("Content-Type", "text/plain; version=0.0.4; charset=utf-8")
            .header("Cache-Control", "no-store")
            .body(Full::new(Bytes::from(text)))
            .unwrap()
    }
}

pub(super) fn log(mut event: Value) {
    use std::io::Write;
    event["time"] = json!(chrono::Utc::now());
    let _ = writeln!(std::io::stderr().lock(), "{event}");
}

pub(super) struct Trace {
    metrics: Arc<Mutex<Metrics>>,
    pub id: String,
    start: Instant,
    pub operation: &'static str,
    pub outcome: &'static str,
    pub status: Option<Status>,
    pub sent: bool,
    pub auth: Option<Duration>,
    pub execution: Option<Duration>,
    pub audit: Option<Duration>,
    pub admitted: bool,
    pub reason: Option<&'static str>,
}

impl Trace {
    pub fn new(metrics: Arc<Mutex<Metrics>>, active: bool, max: usize, generation: u64) -> Self {
        let mut state = metrics.lock().unwrap();
        let active = active && state.accepting && generation == state.generation;
        let admitted = active && state.in_flight < max;
        if admitted {
            state.in_flight += 1;
        }
        drop(state);
        Self {
            metrics,
            admitted,
            reason: (active && !admitted).then_some("concurrency"),
            id: Uuid::new_v4().to_string(),
            start: Instant::now(),
            operation: "unknown",
            outcome: "unknown",
            status: None,
            sent: false,
            auth: None,
            execution: None,
            audit: None,
        }
    }

    pub fn business(&mut self, data: &Value) {
        self.outcome = match data["status"].as_str() {
            Some("pending" | "pending_reconciliation" | "requires_action") => "pending",
            Some("unavailable" | "conflict" | "idempotency_mismatch" | "failed" | "stale" | "expired") => "error",
            _ => "success",
        };
    }

    pub fn response(&mut self, res: &mut Reply) {
        res.headers_mut().insert("onto-request-id", self.id.parse().unwrap());
        self.status = Some(res.status());
        self.outcome = match res.status().as_u16() {
            _ if self.reason.is_some() => "limit",
            401 | 403 => "denied",
            503 => "unavailable",
            400.. => "error",
            _ if self.outcome == "unknown" => "success",
            _ => self.outcome,
        };
    }
}

impl Drop for Trace {
    fn drop(&mut self) {
        let elapsed = self.start.elapsed();
        {
            let mut m = self.metrics.lock().unwrap();
            if self.admitted {
                m.in_flight -= 1;
            }
            if let Some(reason) = self.reason {
                *m.limits.entry(reason).or_default() += 1;
            }
            *m.requests.entry((self.operation, self.outcome)).or_default() += 1;
            let h = m.durations.entry(self.operation).or_default();
            h.count += 1;
            h.sum += elapsed;
            for (count, ms) in h.buckets.iter_mut().zip(BUCKETS) {
                *count += u64::from(elapsed <= Duration::from_millis(ms));
            }
        }
        let mut event = json!({"event":"request","request_id":self.id,"operation":self.operation,
            "status":self.status.map(|s|s.as_u16()),"outcome":self.outcome,"duration_ms":elapsed.as_millis(),
            "delivery":if self.sent {"sent"} else {"disconnected"}});
        for (key, value) in [("auth_ms", self.auth), ("execution_ms", self.execution), ("audit_ms", self.audit)] {
            if let Some(d) = value {
                event[key] = json!(d.as_millis());
            }
        }
        if let Some(reason) = self.reason {
            event["reason"] = json!(reason);
        }
        log(event);
    }
}
