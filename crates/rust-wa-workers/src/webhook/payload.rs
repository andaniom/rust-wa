use chrono::{SecondsFormat, Utc};
use rust_wa_core::domain::{BackendEvent, WebhookEnvelope};
use rust_wa_core::error::AppError;

/// Convert a [`BackendEvent`] into the canonical GOWA [`WebhookEnvelope`].
pub fn build_webhook_envelope(event: &BackendEvent) -> WebhookEnvelope {
    event.to_envelope()
}

/// Serialize a [`WebhookEnvelope`] into canonical JSON string.
pub fn serialize_webhook_envelope(envelope: &WebhookEnvelope) -> Result<String, AppError> {
    serde_json::to_string(envelope).map_err(AppError::from)
}

/// Convert and serialize a [`BackendEvent`] into `(`[`WebhookEnvelope`]`, raw_json)`.
pub fn serialize_backend_event(event: &BackendEvent) -> Result<(WebhookEnvelope, String), AppError> {
    let envelope = build_webhook_envelope(event);
    let raw_json = serialize_webhook_envelope(&envelope)?;
    Ok((envelope, raw_json))
}

/// Build a synthetic `webhook.test` [`BackendEvent`] for `POST /webhooks/test`.
pub fn build_test_webhook_event(
    device_id: impl Into<String>,
    device_jid: impl Into<String>,
    payload: Option<serde_json::Value>,
) -> BackendEvent {
    let timestamp = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let payload = payload.unwrap_or_else(|| {
        serde_json::json!({
            "message": "rust-wa webhook test",
            "ok": true,
        })
    });
    BackendEvent::WebhookTest {
        device_id: device_id.into(),
        device_jid: device_jid.into(),
        timestamp,
        payload,
    }
}
