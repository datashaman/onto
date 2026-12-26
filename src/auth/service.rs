//! Google service account grants always use the same read-only scope and token endpoint.
use super::*;
use aws_lc_rs::{
    rand::SystemRandom,
    signature::{RSA_PKCS1_SHA256, RsaKeyPair},
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as URL},
};

const BAD_KEY: &str = "Check the Google service account JSON and private key";
const GRANT: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";

fn assertion(data: &str) -> Result<String> {
    let serve::Unique(doc) = serde_json::from_str(data).map_err(|_| BAD_KEY)?;
    if doc["type"] != "service_account" || doc.get("token_uri").is_some_and(|uri| uri != TOKEN) {
        return Err(BAD_KEY.into());
    }
    let email = doc["client_email"]
        .as_str()
        .filter(|s| valid(s) && s.contains('@'))
        .ok_or(BAD_KEY)?;
    let pem = doc["private_key"]
        .as_str()
        .and_then(|s| s.trim().strip_prefix("-----BEGIN PRIVATE KEY-----"))
        .and_then(|s| s.strip_suffix("-----END PRIVATE KEY-----"))
        .ok_or(BAD_KEY)?;
    let der = STANDARD
        .decode(pem.split_ascii_whitespace().collect::<String>())
        .map_err(|_| BAD_KEY)?;
    let key = RsaKeyPair::from_pkcs8(&der).map_err(|_| BAD_KEY)?;
    let now = chrono::Utc::now().timestamp();
    let claims = json!({"iss":email,"scope":SCOPE,"aud":TOKEN,"iat":now,"exp":now+3600});
    let message = format!(
        "{}.{}",
        URL.encode(br#"{"alg":"RS256","typ":"JWT"}"#),
        URL.encode(claims.to_string())
    );
    let mut signature = vec![0; key.public_modulus_len()];
    key.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        message.as_bytes(),
        &mut signature,
    )
    .map_err(|_| BAD_KEY)?;
    Ok(format!("{message}.{}", URL.encode(signature)))
}

pub(super) async fn token(data: &str) -> Result<Access> {
    grant(data, TOKEN).await
}

async fn grant(data: &str, endpoint: &str) -> Result<Access> {
    let jwt = assertion(data)?;
    Ok(
        exchange(endpoint, &[("grant_type", GRANT), ("assertion", &jwt)])
            .await?
            .ok_or("Google rejected the service account grant. Check the key and system clock")?
            .access,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::{
        encoding::AsDer,
        rsa::KeySize,
        signature::{KeyPair, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey},
    };

    #[tokio::test]
    async fn signed_read_only_grant() -> Result<()> {
        let key = RsaKeyPair::generate(KeySize::Rsa2048).unwrap();
        let pem = STANDARD.encode(key.as_der().unwrap().as_ref());
        let mut doc = json!({"type":"service_account","client_email":"reader@example.org",
            "private_key":format!("-----BEGIN PRIVATE KEY-----\n{pem}\n-----END PRIVATE KEY-----\n"),
            "sub":"ignored", "token_uri":TOKEN});
        let jwt = assertion(&doc.to_string())?;
        let (message, signature) = jwt.rsplit_once('.').unwrap();
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key.public_key().as_ref())
            .verify(message.as_bytes(), &URL.decode(signature)?)
            .unwrap();
        let (header, body) = message.split_once('.').unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&URL.decode(header)?)?["alg"],
            "RS256"
        );
        let claims: Value = serde_json::from_slice(&URL.decode(body)?)?;
        assert_eq!(claims["iss"], doc["client_email"]);
        assert_eq!(claims["aud"], TOKEN);
        assert_eq!(claims["scope"], SCOPE);
        assert!(claims.get("sub").is_none());
        assert_eq!(
            claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap(),
            3600
        );
        let endpoint = super::super::tests::provider(
            200,
            json!({"access_token":"synthetic","token_type":"Bearer","expires_in":300}),
        )
        .await?;
        assert_eq!(grant(&doc.to_string(), &endpoint).await?.token, "synthetic");
        doc["token_uri"] = json!("https://example.org");
        assert!(assertion(&doc.to_string()).is_err());
        Ok(())
    }
}
