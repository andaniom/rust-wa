use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

/// Compute `X-Hub-Signature-256` header value: `sha256=<hex(HMAC-SHA256(secret, raw_body))>`.
pub fn sign_hub_signature(secret: &str, raw_body: &[u8]) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(raw_body);
    let digest = mac.finalize().into_bytes();
    format!("sha256={}", hex::encode(digest))
}

/// Compute `X-Webhook-Signature-256` header value:
/// `sha256=<hex(HMAC-SHA256(secret, "{timestamp}.{raw_body}"))>`.
pub fn sign_webhook_signature(secret: &str, timestamp: i64, raw_body: &[u8]) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(raw_body);
    let digest = mac.finalize().into_bytes();
    format!("sha256={}", hex::encode(digest))
}

/// Constant-time verification of `X-Hub-Signature-256` using `subtle::ConstantTimeEq`.
pub fn verify_hub_signature(secret: &str, raw_body: &[u8], header_value: &str) -> bool {
    let Some(decoded) = decode_sha256_header(header_value) else {
        return false;
    };
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(raw_body);
    let expected = mac.finalize().into_bytes();
    bool::from(expected.as_slice().ct_eq(decoded.as_slice()))
}

/// Constant-time verification of `X-Webhook-Signature-256` using `subtle::ConstantTimeEq`.
pub fn verify_webhook_signature(
    secret: &str,
    timestamp: i64,
    raw_body: &[u8],
    header_value: &str,
) -> bool {
    let Some(decoded) = decode_sha256_header(header_value) else {
        return false;
    };
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(raw_body);
    let expected = mac.finalize().into_bytes();
    bool::from(expected.as_slice().ct_eq(decoded.as_slice()))
}

fn decode_sha256_header(header_value: &str) -> Option<[u8; 32]> {
    let trimmed = header_value.trim();
    let hex_part = trimmed
        .strip_prefix("sha256=")
        .or_else(|| trimmed.strip_prefix("SHA256="))?;
    let bytes = hex::decode(hex_part).ok()?;
    bytes.try_into().ok()
}
