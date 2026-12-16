use std::collections::{HashMap, HashSet};

use rust_wa_core::config::constant_time_str_eq;
use rust_wa_core::domain::{
    BlastPreviewRow, BlastRecipientInput, DeviceRecord, compute_sender_ref, normalize_jid,
};
use rust_wa_core::error::AppError;

#[derive(Debug, Clone)]
pub struct ParsedBlastCsv {
    pub total_recipients: usize,
    pub skipped_duplicates: usize,
    pub recipients: Vec<BlastRecipientInput>,
    pub preview_rows: Vec<BlastPreviewRow>,
}

/// Validate that `bytes` is valid UTF-8 without NUL (`\0`) bytes, stripping an optional UTF-8 BOM.
pub fn validate_utf8_no_nul(bytes: &[u8]) -> Result<&str, AppError> {
    if bytes.contains(&0) {
        return Err(AppError::InvalidRequest(
            "CSV payload must not contain NUL bytes".to_string(),
        ));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| AppError::InvalidRequest("CSV payload must be valid UTF-8".to_string()))?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text))
}

/// Extract all `{{var}}` placeholder variable names from `template`.
pub fn extract_template_variables(template: &str) -> Result<Vec<String>, AppError> {
    let mut vars = Vec::new();
    let mut seen = HashSet::new();
    let mut rest = template;

    while let Some(start) = rest.find("{{") {
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("}}") else {
            return Err(AppError::InvalidRequest(
                "unclosed template placeholder '{{'".to_string(),
            ));
        };
        let raw_name = after_open[..end].trim();
        if raw_name.is_empty() {
            return Err(AppError::InvalidRequest(
                "empty template placeholder '{{}}' is not allowed".to_string(),
            ));
        }
        if seen.insert(raw_name.to_string()) {
            vars.push(raw_name.to_string());
        }
        rest = &after_open[end + 2..];
    }

    Ok(vars)
}

/// Render `template` by replacing each `{{var}}` placeholder with the matching column value.
pub fn render_template(
    template: &str,
    var_to_col_idx: &HashMap<String, usize>,
    record: &csv::StringRecord,
) -> Result<String, AppError> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;

    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("}}") else {
            return Err(AppError::InvalidRequest(
                "unclosed template placeholder '{{'".to_string(),
            ));
        };
        let var_name = after_open[..end].trim();
        let col_idx = var_to_col_idx.get(var_name).ok_or_else(|| {
            AppError::InvalidRequest(format!(
                "template references missing CSV column '{var_name}'"
            ))
        })?;
        let val = record.get(*col_idx).unwrap_or("").trim();
        out.push_str(val);
        rest = &after_open[end + 2..];
    }

    out.push_str(rest);
    Ok(out)
}

/// Parse a CSV file and render `template` for each unique recipient JID.
///
/// - Enforces UTF-8 without NUL bytes
/// - Requires a case-insensitive `phone` column
/// - Rejects any `{{var}}` placeholder referencing a column absent from the CSV header
/// - Normalizes `phone` -> `resolved_jid` and deduplicates repeated JIDs (keeping first row)
pub fn parse_and_render_blast_csv(
    csv_bytes: &[u8],
    template: &str,
) -> Result<ParsedBlastCsv, AppError> {
    let text = validate_utf8_no_nul(csv_bytes)?;
    if text.trim().is_empty() {
        return Err(AppError::InvalidRequest("CSV payload is empty".to_string()));
    }

    let template_vars = extract_template_variables(template)?;

    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .trim(csv::Trim::Headers)
        .flexible(false)
        .from_reader(text.as_bytes());

    let headers: Vec<String> = reader
        .headers()
        .map_err(|e| AppError::InvalidRequest(format!("invalid CSV header: {e}")))?
        .iter()
        .map(|h| h.trim().to_string())
        .collect();

    if headers.is_empty() {
        return Err(AppError::InvalidRequest(
            "CSV must contain a header row".to_string(),
        ));
    }

    let phone_col_idx = headers
        .iter()
        .position(|h| h.eq_ignore_ascii_case("phone"))
        .ok_or_else(|| {
            AppError::InvalidRequest("CSV must contain a 'phone' column".to_string())
        })?;

    let mut var_to_col_idx = HashMap::with_capacity(template_vars.len());
    for var in &template_vars {
        let idx = headers
            .iter()
            .position(|h| h == var)
            .or_else(|| headers.iter().position(|h| h.eq_ignore_ascii_case(var)))
            .ok_or_else(|| {
                AppError::InvalidRequest(format!(
                    "template references missing CSV column '{var}'"
                ))
            })?;
        var_to_col_idx.insert(var.clone(), idx);
    }

    let mut seen_jids = HashSet::new();
    let mut skipped_duplicates = 0usize;
    let mut recipients = Vec::new();
    let mut preview_rows = Vec::new();

    for (idx, row_res) in reader.records().enumerate() {
        let row_num = (idx + 1) as i64;
        let record = row_res.map_err(|e| {
            AppError::InvalidRequest(format!("invalid CSV at row {row_num}: {e}"))
        })?;

        let phone = record.get(phone_col_idx).unwrap_or("").trim();
        if phone.is_empty() {
            return Err(AppError::InvalidRequest(format!(
                "CSV row {row_num} has an empty phone value"
            )));
        }

        let resolved_jid = normalize_jid(phone).map_err(|e| {
            AppError::InvalidRequest(format!("CSV row {row_num} invalid phone '{phone}': {e}"))
        })?;

        if !seen_jids.insert(resolved_jid.clone()) {
            skipped_duplicates += 1;
            continue;
        }

        let rendered_message = render_template(template, &var_to_col_idx, &record)?;
        recipients.push(BlastRecipientInput {
            row_num,
            phone: phone.to_string(),
            resolved_jid: resolved_jid.clone(),
            message: rendered_message.clone(),
        });
        preview_rows.push(BlastPreviewRow {
            row_num,
            phone: phone.to_string(),
            resolved_jid,
            rendered_message,
        });
    }

    if recipients.is_empty() {
        return Err(AppError::InvalidRequest(
            "CSV contains no valid recipient rows".to_string(),
        ));
    }

    Ok(ParsedBlastCsv {
        total_recipients: recipients.len(),
        skipped_duplicates,
        recipients,
        preview_rows,
    })
}

/// Compute `sender_ref` for a device (`sha256(device_id + ":" + created_at + ":" + jid)`).
pub fn compute_device_sender_ref(record: &DeviceRecord, live_jid: Option<&str>) -> String {
    let jid = live_jid
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(record.jid.as_str());
    compute_sender_ref(&record.device_id, &record.created_at, jid)
}

/// Constant-time verification of `sender_ref` binding preview to blast creation.
pub fn verify_sender_ref(expected: &str, provided: &str) -> Result<(), AppError> {
    let trimmed = provided.trim();
    if trimmed.is_empty() || !constant_time_str_eq(expected.as_bytes(), trimmed.as_bytes()) {
        return Err(AppError::InvalidRequest(
            "sender_ref does not match current device session; preview again".to_string(),
        ));
    }
    Ok(())
}

/// Derive the canonical blast/schedule account key (`devices.jid` when paired, or `slot:<device_id>`).
pub fn device_account_key(device_id: &str, jid: &str) -> String {
    let trimmed = jid.trim();
    if trimmed.is_empty() {
        format!("slot:{device_id}")
    } else {
        trimmed.to_string()
    }
}
