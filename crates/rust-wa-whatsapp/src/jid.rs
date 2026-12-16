use rust_wa_core::error::AppError;

pub use rust_wa_core::domain::{
    compute_sender_ref, is_group_jid, is_newsletter_jid, normalize_jid, sha256_hex,
    strip_ad_suffix, validate_device_id,
};

/// Normalize a phone number or JID string and parse it into a [`whatsapp_rust::Jid`].
pub fn to_wa_jid(input: &str) -> Result<whatsapp_rust::Jid, AppError> {
    let normalized = normalize_jid(input)?;
    normalized
        .parse::<whatsapp_rust::Jid>()
        .map_err(|e| AppError::InvalidRequest(format!("invalid WhatsApp JID '{input}': {e}")))
}

/// Strip agent/device suffix from a [`whatsapp_rust::Jid`].
pub fn strip_wa_ad(jid: &whatsapp_rust::Jid) -> whatsapp_rust::Jid {
    jid.to_non_ad()
}

/// Normalize a group invite link or bare code to just the invite code.
pub fn extract_group_invite_code(link_or_code: &str) -> Result<String, AppError> {
    let trimmed = link_or_code.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidRequest(
            "group invite link/code must not be empty".to_string(),
        ));
    }
    let code = trimmed
        .strip_prefix("https://chat.whatsapp.com/")
        .or_else(|| trimmed.strip_prefix("http://chat.whatsapp.com/"))
        .or_else(|| trimmed.strip_prefix("chat.whatsapp.com/"))
        .unwrap_or(trimmed)
        .split('?')
        .next()
        .unwrap_or(trimmed)
        .trim_matches('/');
    if code.is_empty() {
        return Err(AppError::InvalidRequest(
            "invalid group invite link/code".to_string(),
        ));
    }
    Ok(code.to_string())
}

/// Extract newsletter invite code if `input` is a `whatsapp.com/channel/<code>` URL,
/// or `None` if it looks like a JID.
pub fn extract_newsletter_invite_code(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if let Some(rest) = trimmed
        .strip_prefix("https://whatsapp.com/channel/")
        .or_else(|| trimmed.strip_prefix("http://whatsapp.com/channel/"))
        .or_else(|| trimmed.strip_prefix("https://www.whatsapp.com/channel/"))
        .or_else(|| trimmed.strip_prefix("whatsapp.com/channel/"))
    {
        let code = rest.split('?').next().unwrap_or(rest).trim_matches('/');
        if !code.is_empty() {
            return Some(code.to_string());
        }
    }
    if !trimmed.contains('@') && !trimmed.chars().all(|c| c.is_ascii_digit()) {
        return Some(trimmed.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use whatsapp_rust::wacore_binary::JidExt;

    #[test]
    fn to_wa_jid_normalizes_and_parses() {
        let dm = to_wa_jid("+62 812-3456-7890").expect("phone");
        assert_eq!(dm.to_string(), "6281234567890@s.whatsapp.net");

        let cus = to_wa_jid("6281234567890@c.us").expect("c.us");
        assert_eq!(cus.to_string(), "6281234567890@s.whatsapp.net");

        let group = to_wa_jid("120363000000000001@g.us").expect("group");
        assert!(group.is_group());

        let nl = to_wa_jid("120363000000000001@newsletter").expect("newsletter");
        assert!(nl.is_newsletter());

        let lid = to_wa_jid("123456789012345@lid").expect("lid");
        assert!(lid.is_lid());

        assert!(matches!(to_wa_jid(""), Err(AppError::InvalidRequest(_))));
        assert!(matches!(
            to_wa_jid("@s.whatsapp.net"),
            Err(AppError::InvalidRequest(_))
        ));
    }

    #[test]
    fn strip_wa_ad_removes_device_suffix() {
        let ad = "6281234567890:12@s.whatsapp.net"
            .parse::<whatsapp_rust::Jid>()
            .expect("ad jid");
        let stripped = strip_wa_ad(&ad);
        assert_eq!(stripped.to_string(), "6281234567890@s.whatsapp.net");
    }

    #[test]
    fn extract_group_invite_code_handles_urls_and_bare_codes() {
        assert_eq!(
            extract_group_invite_code("https://chat.whatsapp.com/ABC123xyz?fbclid=1").unwrap(),
            "ABC123xyz"
        );
        assert_eq!(
            extract_group_invite_code("http://chat.whatsapp.com/XYZ789/").unwrap(),
            "XYZ789"
        );
        assert_eq!(
            extract_group_invite_code("chat.whatsapp.com/CODE01").unwrap(),
            "CODE01"
        );
        assert_eq!(extract_group_invite_code("  BareCode  ").unwrap(), "BareCode");
        assert!(extract_group_invite_code("").is_err());
        assert!(extract_group_invite_code("https://chat.whatsapp.com/").is_err());
    }

    #[test]
    fn extract_newsletter_invite_code_distinguishes_jid_vs_invite() {
        assert_eq!(
            extract_newsletter_invite_code("https://whatsapp.com/channel/0029VaXYZ?utm=1"),
            Some("0029VaXYZ".to_string())
        );
        assert_eq!(
            extract_newsletter_invite_code("https://www.whatsapp.com/channel/AbCdEf/"),
            Some("AbCdEf".to_string())
        );
        assert_eq!(
            extract_newsletter_invite_code("my-channel-invite"),
            Some("my-channel-invite".to_string())
        );
        assert_eq!(
            extract_newsletter_invite_code("120363000000000001@newsletter"),
            None
        );
        assert_eq!(extract_newsletter_invite_code("628123456789"), None);
    }
}
