use sha2::{Digest, Sha256};

use crate::error::AppError;

/// Strict `device_id` validation matching `^[a-zA-Z0-9._-]{1,64}$` and rejecting `.` and `..`.
pub fn validate_device_id(device_id: &str) -> Result<(), AppError> {
    if device_id.is_empty() || device_id.len() > 64 {
        return Err(AppError::InvalidRequest(
            "device_id must be between 1 and 64 characters".to_string(),
        ));
    }
    if device_id == "." || device_id == ".." {
        return Err(AppError::InvalidRequest(
            "device_id must not be '.' or '..'".to_string(),
        ));
    }
    if !device_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
    {
        return Err(AppError::InvalidRequest(
            "device_id may only contain ASCII letters, digits, '.', '_', and '-'".to_string(),
        ));
    }
    Ok(())
}

/// Normalize phone numbers, bare group IDs, or explicit WhatsApp JIDs into canonical JID form.
pub fn normalize_jid(input: &str) -> Result<String, AppError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidRequest(
            "recipient/jid must not be empty".to_string(),
        ));
    }

    if let Some((user_raw, domain_raw)) = trimmed.split_once('@') {
        let user = user_raw.trim();
        let domain = domain_raw.trim().to_ascii_lowercase();
        if user.is_empty() || domain.is_empty() {
            return Err(AppError::InvalidRequest(format!("invalid JID '{input}'")));
        }
        let normalized_domain = match domain.as_str() {
            "c.us" => "s.whatsapp.net",
            "s.whatsapp.net" | "g.us" | "lid" | "newsletter" | "broadcast" => domain.as_str(),
            _ => {
                return Err(AppError::InvalidRequest(format!(
                    "unsupported JID domain '@{domain}'"
                )));
            }
        };
        return Ok(format!("{user}@{normalized_domain}"));
    }

    // Legacy group JID without domain (e.g., "628123456789-1600000000")
    if let Some((left, right)) = trimmed.split_once('-')
        && !left.is_empty()
        && !right.is_empty()
        && left.bytes().all(|b| b.is_ascii_digit())
        && right.bytes().all(|b| b.is_ascii_digit())
        && left.len() >= 6
        && right.len() >= 6
    {
        return Ok(format!("{left}-{right}@g.us"));
    }

    let cleaned: String = trimmed
        .chars()
        .filter(|c| !matches!(c, '+' | ' ' | '-' | '(' | ')'))
        .collect();

    if cleaned.len() < 5 || !cleaned.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AppError::InvalidRequest(format!(
            "invalid phone number or JID '{input}'"
        )));
    }

    if cleaned.len() > 15 || cleaned.starts_with("120363") {
        Ok(format!("{cleaned}@g.us"))
    } else {
        Ok(format!("{cleaned}@s.whatsapp.net"))
    }
}

pub fn is_group_jid(jid: &str) -> bool {
    jid.ends_with("@g.us")
}

pub fn is_newsletter_jid(jid: &str) -> bool {
    jid.ends_with("@newsletter")
}

/// Strip device agent suffix (`:12`) from `628123:12@s.whatsapp.net` -> `628123@s.whatsapp.net`.
pub fn strip_ad_suffix(jid: &str) -> String {
    if let Some((user, domain)) = jid.split_once('@')
        && let Some((base_user, _agent)) = user.split_once(':')
    {
        return format!("{base_user}@{domain}");
    }
    jid.to_string()
}

/// Compute `sender_ref` = `sha256(device_id + ":" + created_at + ":" + jid)` hex digest.
pub fn compute_sender_ref(device_id: &str, created_at: &str, jid: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(device_id.as_bytes());
    hasher.update(b":");
    hasher.update(created_at.as_bytes());
    hasher.update(b":");
    hasher.update(jid.as_bytes());
    hex::encode(hasher.finalize())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}
