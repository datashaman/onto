//! One fixed Stripe test-mode destination. The caller never supplies a URL or credentials.
use super::*;
use reqwest::{Client, RequestBuilder};
use std::time::Duration;

pub const REVIEW_LIMIT: i64 = 50000;

pub fn value(row: &RecordBatch, name: &str) -> Result<Value> {
    approvals::typed(&ScalarValue::try_from_array(row.column_by_name(name).ok_or("missing charge field")?, 0)?)
}

pub fn valid_amount(row: &RecordBatch, args: &Map<String, Value>) -> Result<bool> {
    let (Some(amount), Some(captured), Some(refunded)) =
        (args["amount"].as_i64(), value(row, "amount")?.as_i64(), value(row, "refunded")?.as_i64())
    else {
        return Ok(false);
    };
    Ok(args["currency"] == "usd"
        && value(row, "currency")? == "usd"
        && amount > 0
        && refunded >= 0
        && captured >= refunded
        && amount <= captured - refunded)
}

fn valid_id(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix).is_some_and(|s| !s.is_empty() && s.len() <= 250 && s.bytes().all(|c| c.is_ascii_alphanumeric()))
}

pub fn charge_id(id: &str) -> bool {
    valid_id(id, "ch_")
}

pub struct Stripe {
    client: Client,
    origin: String,
    token: String,
}

pub struct Refund<'a> {
    pub id: &'a str,
    pub charge: &'a str,
    pub context: &'a Value,
    pub before: &'a Map<String, Value>,
    pub after: &'a Map<String, Value>,
    pub key: &'a str,
    pub reference: Option<&'a str>,
}

pub struct Outcome {
    pub status: &'static str,
    pub reference: String,
}

impl Stripe {
    pub fn load() -> Result<Self> {
        let token = std::env::var("ONTO_STRIPE_TEST_KEY")?;
        if !["sk_test_", "rk_test_"].iter().any(|prefix| valid_id(&token, prefix)) {
            return Err("Stripe test credentials required".into());
        }
        let mut builder = Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(8))
            .no_proxy()
            .retry(reqwest::retry::never());
        // Only this literal dummy credential can reach the local integration fixture.
        let origin = if token == "sk_test_ontoFixture" {
            let port = std::env::var("ONTO_FIXTURE_PORT")?.parse::<u16>()?;
            let ca = std::fs::read(std::env::var_os("ONTO_FIXTURE_CA").ok_or("missing fixture CA")?)?;
            builder = builder.tls_certs_only(reqwest::Certificate::from_pem_bundle(&ca)?);
            format!("https://localhost:{port}")
        } else {
            "https://api.stripe.com".into()
        };
        Ok(Self { client: builder.build()?, origin, token })
    }

    async fn request(&self, request: RequestBuilder) -> Result<Value> {
        let response = request.bearer_auth(&self.token).send().await?;
        if !response.status().is_success() {
            return Err("unconfirmed Stripe result".into());
        }
        Ok(response.json().await?)
    }

    pub async fn matches_charge(&self, charge: &str, context: &Value, before: &Map<String, Value>) -> Result<bool> {
        if !charge_id(charge) {
            return Ok(false);
        }
        let c = self.request(self.client.get(format!("{}/v1/charges/{}", self.origin, charge))).await?;
        if c["object"] != "charge" || c["id"] != charge || c["livemode"] != false {
            return Err("invalid charge".into());
        }
        Ok(c["currency"] == "usd"
            && c["paid"] == true
            && c["captured"] == true
            && c["status"] == "succeeded"
            && c["metadata"]["onto_tenant"] == context["tenant"]
            && c["metadata"]["onto_dataset"] == context["dataset"]
            && c["amount_captured"] == before["amount"]
            && c["amount_refunded"] == before["refunded"])
    }

    async fn create(&self, r: &Refund<'_>) -> Result<Outcome> {
        let request = self.client.post(format!("{}/v1/refunds", self.origin)).header("Idempotency-Key", r.key).form(&[
            ("charge", r.charge),
            ("amount", &r.after["amount"].to_string()),
            ("metadata[onto_id]", r.id),
        ]);
        r.verify(self.request(request).await?)
    }

    async fn lookup(&self, r: &Refund<'_>) -> Result<Option<Outcome>> {
        if let Some(reference) = r.reference {
            if !valid_id(reference, "re_") {
                return Err("invalid refund ID".into());
            }
            let response = self.request(self.client.get(format!("{}/v1/refunds/{reference}", self.origin))).await?;
            return r.verify(response).map(Some);
        }
        let list = self.request(self.client.get(format!("{}/v1/refunds?charge={}&limit=100", self.origin, r.charge))).await?;
        if list["object"] != "list" {
            return Err("invalid refund list".into());
        }
        let mut found = None;
        for item in list["data"].as_array().ok_or("missing refunds")? {
            if item["object"] != "refund" || item["charge"] != r.charge || !item["metadata"].is_object() {
                return Err("invalid refund list entry".into());
            }
            if item["metadata"]["onto_id"] == r.id {
                if found.is_some() {
                    return Err("ambiguous refund".into());
                }
                found = Some(r.verify(item.clone())?);
            }
        }
        // shortcut: stop on incomplete searches. Add pagination for high-volume charges.
        if list["has_more"] != false {
            return Err("incomplete refund list".into());
        }
        Ok(found)
    }

    async fn cancel(&self, r: &Refund<'_>) -> Result<Outcome> {
        let reference = r.reference.ok_or("missing refund reference")?;
        if !valid_id(reference, "re_") {
            return Err("invalid refund ID".into());
        }
        let request = self
            .client
            .post(format!("{}/v1/refunds/{reference}/cancel", self.origin))
            .header("Idempotency-Key", format!("cancel-{}", r.key));
        r.verify(self.request(request).await?)
    }
}

impl Refund<'_> {
    fn verify(&self, data: Value) -> Result<Outcome> {
        let id = data["id"].as_str().ok_or("missing refund ID")?;
        if !valid_id(id, "re_")
            || self.reference.is_some_and(|v| v != id)
            || data["object"] != "refund"
            || data["charge"] != self.charge
            || data["currency"] != "usd"
            || data["amount"] != self.after["amount"]
            || data["metadata"]["onto_id"] != self.id
            || data.get("livemode").is_some_and(|live| live != false)
        {
            return Err("mismatched refund".into());
        }
        let status = match data["status"].as_str() {
            Some("succeeded") => "refunded",
            Some("failed") => "failed",
            Some("canceled") => "canceled",
            Some("requires_action") => "requires_action",
            _ => "pending_reconciliation",
        };
        Ok(Outcome { status, reference: id.into() })
    }
}

impl Stripe {
    // The caller committed the authorization and attempt audit before taking this row lock.
    pub async fn settle(
        &self,
        conn: &mut sqlx::PgConnection,
        r: &Refund<'_>,
        op: &str,
        current: bool,
    ) -> Result<Option<Outcome>> {
        if !charge_id(r.charge) {
            return Err("invalid charge".into());
        }
        if (op != "dispatch" || r.reference.is_some())
            && let Some(found) = self.lookup(r).await?
        {
            if op == "send_cancel" && found.status == "requires_action" && current {
                return self.cancel(r).await.map(Some);
            }
            return Ok(Some(found));
        }
        if op == "send_cancel" || !current || r.reference.is_some() || !self.matches_charge(r.charge, r.context, r.before).await?
        {
            return Ok(None);
        }
        let valid: bool = sqlx::query_scalar(
            "SELECT clock_timestamp()<expires_at AND clock_timestamp()<decided_at + interval '23 hours'
            FROM onto_approvals WHERE id=$1",
        )
        .bind(r.id)
        .fetch_one(conn)
        .await?;
        if !valid {
            return Ok(None);
        }
        self.create(r).await.map(Some)
    }
}
