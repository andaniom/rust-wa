use rust_wa_core::config::split_csv_list;
use rust_wa_core::domain::{BackendEvent, strip_ad_suffix};

/// Parse device `webhook_events` column (supports JSON string array or comma-separated list).
pub fn extract_device_webhook_events(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[')
        && let Ok(list) = serde_json::from_str::<Vec<String>>(trimmed)
    {
        return list
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    split_csv_list(trimmed)
}

/// Returns `true` if `jid` matches a `WHATSAPP_WEBHOOK_IGNORE_JIDS` rule.
///
/// Supported rule forms:
/// - Domain suffix: `@g.us`, `@s.whatsapp.net`, `@lid`, `@newsletter`, `@broadcast`
/// - Exact JID (with or without agent-device `:N` suffix)
pub fn jid_matches_ignore_rule(jid: &str, rule: &str) -> bool {
    let jid_trimmed = jid.trim();
    let rule_trimmed = rule.trim();
    if jid_trimmed.is_empty() || rule_trimmed.is_empty() {
        return false;
    }

    if rule_trimmed.starts_with('@') {
        return jid_trimmed
            .to_ascii_lowercase()
            .ends_with(&rule_trimmed.to_ascii_lowercase());
    }

    if jid_trimmed.eq_ignore_ascii_case(rule_trimmed) {
        return true;
    }

    let stripped_jid = strip_ad_suffix(jid_trimmed);
    let stripped_rule = strip_ad_suffix(rule_trimmed);
    stripped_jid.eq_ignore_ascii_case(&stripped_rule)
}

/// Evaluate whether an external webhook should be dispatched for `event` given an
/// event allow-list (empty = allow all non-ephemeral events) and JID ignore rules.
pub fn should_dispatch_event(
    event: &BackendEvent,
    allowed_events: &[String],
    ignore_jids: &[String],
) -> bool {
    // Ephemeral QR and pairing-code events belong to WebSocket `/ws` only.
    if event.is_ephemeral_auth_event() {
        return false;
    }

    if !allowed_events.is_empty() {
        let name = event.event_name();
        let allowed = allowed_events
            .iter()
            .map(|e| e.trim())
            .filter(|e| !e.is_empty())
            .any(|e| e.eq_ignore_ascii_case(name));
        if !allowed {
            return false;
        }
    }

    if !ignore_jids.is_empty() {
        let related = event.related_jids();
        for jid in related {
            if ignore_jids
                .iter()
                .any(|rule| jid_matches_ignore_rule(jid, rule))
            {
                return false;
            }
        }
    }

    true
}
