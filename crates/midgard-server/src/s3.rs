//! A minimal S3 client for the asset mirror (`[assets.s3]`, docs/06 §2): `PUT` and `DELETE` of single objects, signed
//! with AWS Signature Version 4. It works with AWS S3, Cloudflare R2 and MinIO. Own code instead of an SDK: two
//! requests, and the SDKs bring a second HTTP stack. The signature is checked against botocore in a unit test.

use std::fmt::Write as _;
use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use midgard_core::config::S3Config;
use sha2::{Digest, Sha256};

pub struct Bucket {
    /// `scheme://host[:port]`.
    origin: String,
    host: String,
    /// `/<bucket>` for path-style endpoints, empty for AWS (bucket in the host name).
    path_prefix: String,
    /// Folder inside the bucket, with a trailing slash (or empty).
    key_prefix: String,
    region: String,
    access_key: String,
    secret: String,
    http: reqwest::Client,
}

const TIMEOUT: Duration = Duration::from_secs(60);

impl Bucket {
    pub fn new(cfg: &S3Config, secret: String, http: reqwest::Client) -> Self {
        let (origin, path_prefix) = match cfg.endpoint() {
            Some(e) => (e.to_string(), format!("/{}", cfg.bucket)),
            None => (
                format!("https://{}.s3.{}.amazonaws.com", cfg.bucket, cfg.region),
                String::new(),
            ),
        };
        let host = origin.split_once("://").map_or("", |(_, h)| h).to_string();
        Self {
            origin,
            host,
            path_prefix,
            key_prefix: if cfg.prefix.is_empty() {
                String::new()
            } else {
                format!("{}/", cfg.prefix)
            },
            region: cfg.region.clone(),
            access_key: cfg.access_key_id.clone(),
            secret,
            http,
        }
    }

    /// Where the objects go, e.g. `https://acc.r2.cloudflarestorage.com/bucket/prefix/` (a changed target uploads all
    /// again).
    pub fn target(&self) -> String {
        format!("{}{}/{}", self.origin, self.path_prefix, self.key_prefix)
    }

    pub async fn put(
        &self,
        key: &str,
        body: Vec<u8>,
        content_type: &str,
        cache_control: &str,
    ) -> Result<(), String> {
        let headers = [
            ("cache-control", cache_control),
            ("content-type", content_type),
        ];
        self.send(reqwest::Method::PUT, key, &headers, body).await
    }

    pub async fn delete(&self, key: &str) -> Result<(), String> {
        self.send(reqwest::Method::DELETE, key, &[], Vec::new())
            .await
    }

    async fn send(
        &self,
        method: reqwest::Method,
        key: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> Result<(), String> {
        let path = format!(
            "{}/{}",
            self.path_prefix,
            uri_encode_path(&format!("{}{key}", self.key_prefix))
        );
        let now = time::OffsetDateTime::now_utc();
        let amz_date = format!(
            "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
            now.year(),
            u8::from(now.month()),
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        );
        let payload = hex::encode(Sha256::digest(&body));
        let auth = authorization(&Signing {
            method: method.as_str(),
            host: &self.host,
            path: &path,
            headers,
            payload_hash: &payload,
            amz_date: &amz_date,
            region: &self.region,
            access_key: &self.access_key,
            secret: &self.secret,
        });
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.origin))
            .timeout(TIMEOUT)
            .header("x-amz-date", &amz_date)
            .header("x-amz-content-sha256", &payload)
            .header("authorization", auth)
            .body(body);
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        let res = req.send().await.map_err(|e| format!("{key}: {e}"))?;
        if res.status().is_success() {
            Ok(())
        } else {
            let status = res.status();
            let text = res.text().await.unwrap_or_default();
            Err(format!(
                "{key}: {status} {}",
                text.chars().take(300).collect::<String>()
            ))
        }
    }
}

struct Signing<'a> {
    method: &'a str,
    host: &'a str,
    /// Already URI-encoded.
    path: &'a str,
    /// Lower-case names; signed besides host, x-amz-content-sha256 and x-amz-date.
    headers: &'a [(&'a str, &'a str)],
    payload_hash: &'a str,
    amz_date: &'a str,
    region: &'a str,
    access_key: &'a str,
    secret: &'a str,
}

/// The `Authorization` header (AWS SigV4, single chunk, no query string).
fn authorization(s: &Signing<'_>) -> String {
    let mut all: Vec<(&str, &str)> = vec![
        ("host", s.host),
        ("x-amz-content-sha256", s.payload_hash),
        ("x-amz-date", s.amz_date),
    ];
    all.extend_from_slice(s.headers);
    all.sort_by_key(|(n, _)| *n);
    let mut canonical_headers = String::new();
    for (n, v) in &all {
        let _ = writeln!(canonical_headers, "{n}:{}", v.trim());
    }
    let signed: Vec<&str> = all.iter().map(|(n, _)| *n).collect();
    let signed = signed.join(";");
    let canonical = format!(
        "{}\n{}\n\n{canonical_headers}\n{signed}\n{}",
        s.method, s.path, s.payload_hash
    );
    let date = &s.amz_date[..8];
    let scope = format!("{date}/{}/s3/aws4_request", s.region);
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{scope}\n{}",
        s.amz_date,
        hex::encode(Sha256::digest(canonical.as_bytes()))
    );
    let mut key = hmac(format!("AWS4{}", s.secret).as_bytes(), date.as_bytes());
    for part in [s.region, "s3", "aws4_request"] {
        key = hmac(&key, part.as_bytes());
    }
    let signature = hex::encode(hmac(&key, to_sign.as_bytes()));
    format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={signature}",
        s.access_key
    )
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes any key length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// S3's URI encoding of an object key: every byte except `A–Z a–z 0–9 - . _ ~` and the `/` between folders.
fn uri_encode_path(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for b in key.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reference computed with botocore 1.35 (`S3SigV4Auth`, region `auto`) for the same request.
    #[test]
    fn signature_matches_botocore() {
        let auth = authorization(&Signing {
            method: "PUT",
            host: "abc.r2.cloudflarestorage.com",
            path: "/midgard/assets/item/501.webp",
            headers: &[
                ("content-type", "image/webp"),
                ("cache-control", "public, max-age=31536000, immutable"),
            ],
            payload_hash: &hex::encode(Sha256::digest(b"hello")),
            amz_date: "20261128T020710Z",
            region: "auto",
            access_key: "AKIAIOSFODNN7EXAMPLE",
            secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        });
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20261128/auto/s3/aws4_request, \
             SignedHeaders=cache-control;content-type;host;x-amz-content-sha256;x-amz-date, \
             Signature=a4f5c97630338d63176bd2afee39993ae8bc3eb08c64cc6388d58bb664bd6951"
        );
    }

    #[test]
    fn keys_are_encoded_like_s3_expects() {
        assert_eq!(
            uri_encode_path("cp/map/gld_dun01@2.webp"),
            "cp/map/gld_dun01%402.webp"
        );
        assert_eq!(uri_encode_path("a b+c"), "a%20b%2Bc");
    }
}
