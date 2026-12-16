use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use url::Url;

use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboundUrlErrorKind {
    InvalidUrl,
    PolicyViolation,
    TransientDns,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundUrlError {
    pub kind: OutboundUrlErrorKind,
    pub message: String,
}

impl OutboundUrlError {
    fn new(kind: OutboundUrlErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn is_retryable(&self) -> bool {
        self.kind == OutboundUrlErrorKind::TransientDns
    }
}

impl std::fmt::Display for OutboundUrlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for OutboundUrlError {}

impl From<OutboundUrlError> for AppError {
    fn from(err: OutboundUrlError) -> Self {
        AppError::InvalidRequest(err.message)
    }
}

#[derive(Debug, Clone)]
pub struct ValidatedOutboundUrl {
    pub url: Url,
    pub host: String,
    pub port: u16,
    pub resolved_addrs: Vec<SocketAddr>,
}

/// Validate an outbound HTTP/HTTPS URL against SSRF rules.
/// Resolves DNS via `tokio::net::lookup_host` and rejects private/loopback/link-local/CGNAT/
/// unspecified/IPv4-mapped-IPv6 targets unless `allow_private_urls` is `true`.
pub async fn validate_outbound_url(
    raw_url: &str,
    allow_private_urls: bool,
) -> Result<ValidatedOutboundUrl, AppError> {
    validate_outbound_url_classified(raw_url, allow_private_urls)
        .await
        .map_err(AppError::from)
}

/// Validate an outbound HTTP/HTTPS URL against SSRF rules while classifying failures
/// into `InvalidUrl`, `PolicyViolation`, or retryable `TransientDns`.
pub async fn validate_outbound_url_classified(
    raw_url: &str,
    allow_private_urls: bool,
) -> Result<ValidatedOutboundUrl, OutboundUrlError> {
    let parsed = Url::parse(raw_url.trim()).map_err(|e| {
        OutboundUrlError::new(
            OutboundUrlErrorKind::InvalidUrl,
            format!("invalid url '{raw_url}': {e}"),
        )
    })?;

    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(OutboundUrlError::new(
                OutboundUrlErrorKind::InvalidUrl,
                format!("unsupported url scheme '{other}': only http and https are allowed"),
            ));
        }
    }

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(OutboundUrlError::new(
            OutboundUrlErrorKind::InvalidUrl,
            "url userinfo credentials are not permitted",
        ));
    }

    let host_str = parsed
        .host_str()
        .ok_or_else(|| {
            OutboundUrlError::new(OutboundUrlErrorKind::InvalidUrl, "url must include a host")
        })?
        .to_string();
    let port = parsed.port_or_known_default().ok_or_else(|| {
        OutboundUrlError::new(
            OutboundUrlErrorKind::InvalidUrl,
            "url must include a valid port",
        )
    })?;

    // Check literal IP first if host parses as an IP address (strip brackets for IPv6).
    let unbracketed = host_str.trim_start_matches('[').trim_end_matches(']');
    if let Ok(literal_ip) = unbracketed.parse::<IpAddr>() {
        if !allow_private_urls && is_forbidden_ip(literal_ip) {
            return Err(OutboundUrlError::new(
                OutboundUrlErrorKind::PolicyViolation,
                format!("outbound url target IP '{literal_ip}' is forbidden by SSRF policy"),
            ));
        }
        return Ok(ValidatedOutboundUrl {
            url: parsed,
            host: unbracketed.to_string(),
            port,
            resolved_addrs: vec![SocketAddr::new(literal_ip, port)],
        });
    }

    if !allow_private_urls && is_forbidden_hostname(unbracketed) {
        return Err(OutboundUrlError::new(
            OutboundUrlErrorKind::PolicyViolation,
            format!("outbound url hostname '{unbracketed}' is forbidden by SSRF policy"),
        ));
    }

    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((unbracketed, port))
        .await
        .map_err(|e| {
            OutboundUrlError::new(
                OutboundUrlErrorKind::TransientDns,
                format!("failed to resolve outbound host '{unbracketed}': {e}"),
            )
        })?
        .collect();

    if addrs.is_empty() {
        return Err(OutboundUrlError::new(
            OutboundUrlErrorKind::TransientDns,
            format!("outbound host '{unbracketed}' resolved to no IP addresses"),
        ));
    }

    if !allow_private_urls {
        for addr in &addrs {
            if is_forbidden_ip(addr.ip()) {
                return Err(OutboundUrlError::new(
                    OutboundUrlErrorKind::PolicyViolation,
                    format!(
                        "outbound host '{unbracketed}' resolved to forbidden IP '{}'",
                        addr.ip()
                    ),
                ));
            }
        }
    }

    Ok(ValidatedOutboundUrl {
        url: parsed,
        host: unbracketed.to_string(),
        port,
        resolved_addrs: addrs,
    })
}

pub fn is_forbidden_hostname(host: &str) -> bool {
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    lower == "localhost"
        || lower.ends_with(".localhost")
        || lower == "metadata.google.internal"
        || lower.ends_with(".internal")
}

pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_ipv4(v4),
        IpAddr::V6(v6) => is_forbidden_ipv6(v6),
    }
}

pub fn is_forbidden_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    // 0.0.0.0/8 ("this" network / unspecified)
    if octets[0] == 0 {
        return true;
    }
    // 10.0.0.0/8 (RFC1918)
    if octets[0] == 10 {
        return true;
    }
    // 100.64.0.0/10 (CGNAT RFC6598)
    if octets[0] == 100 && (octets[1] & 0b1100_0000) == 64 {
        return true;
    }
    // 127.0.0.0/8 (loopback)
    if octets[0] == 127 {
        return true;
    }
    // 169.254.0.0/16 (link-local / cloud metadata)
    if octets[0] == 169 && octets[1] == 254 {
        return true;
    }
    // 172.16.0.0/12 (RFC1918)
    if octets[0] == 172 && (16..=31).contains(&octets[1]) {
        return true;
    }
    // 192.0.0.0/24 (IETF protocol assignments)
    if octets[0] == 192 && octets[1] == 0 && octets[2] == 0 {
        return true;
    }
    // 192.168.0.0/16 (RFC1918)
    if octets[0] == 192 && octets[1] == 168 {
        return true;
    }
    // 198.18.0.0/15 (benchmarking)
    if octets[0] == 198 && (octets[1] == 18 || octets[1] == 19) {
        return true;
    }
    // 224.0.0.0/4 (multicast) and 240.0.0.0/4 (reserved/broadcast)
    if octets[0] >= 224 {
        return true;
    }
    false
}

pub fn is_forbidden_ipv6(ip: Ipv6Addr) -> bool {
    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() {
        return true;
    }
    // IPv4-mapped IPv6 (::ffff:0:0/96)
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_forbidden_ipv4(v4);
    }
    // Deprecated IPv4-compatible IPv6 (::/96 except :: and ::1 already caught)
    let segments = ip.segments();
    if segments[0..6] == [0, 0, 0, 0, 0, 0] {
        let v4 = Ipv4Addr::new(
            (segments[6] >> 8) as u8,
            (segments[6] & 0xff) as u8,
            (segments[7] >> 8) as u8,
            (segments[7] & 0xff) as u8,
        );
        return is_forbidden_ipv4(v4);
    }
    // Unique local IPv6 (fc00::/7)
    if (segments[0] & 0xfe00) == 0xfc00 {
        return true;
    }
    // Link-local IPv6 (fe80::/10)
    if (segments[0] & 0xffc0) == 0xfe80 {
        return true;
    }
    // Site-local deprecated (fec0::/10)
    if (segments[0] & 0xffc0) == 0xfec0 {
        return true;
    }
    // 6to4 (2002::/16) wrapping embedded IPv4
    if segments[0] == 0x2002 {
        let v4 = Ipv4Addr::new(
            (segments[1] >> 8) as u8,
            (segments[1] & 0xff) as u8,
            (segments[2] >> 8) as u8,
            (segments[2] & 0xff) as u8,
        );
        if is_forbidden_ipv4(v4) {
            return true;
        }
    }
    // NAT64 well-known prefix (64:ff9b::/96)
    if segments[0] == 0x0064 && segments[1] == 0xff9b && segments[2..6] == [0, 0, 0, 0] {
        return true;
    }
    // NAT64 local-use prefix (64:ff9b:1::/48)
    if segments[0] == 0x0064 && segments[1] == 0xff9b && segments[2] == 0x0001 {
        return true;
    }
    // Teredo tunneling (2001::/32)
    if segments[0] == 0x2001 && segments[1] == 0x0000 {
        return true;
    }
    // Documentation range (2001:db8::/32)
    if segments[0] == 0x2001 && segments[1] == 0x0db8 {
        return true;
    }
    false
}

const RESERVED_WEBHOOK_HEADERS: &[&str] = &[
    "host",
    "content-length",
    "content-type",
    "transfer-encoding",
    "connection",
    "x-hub-signature-256",
];

fn is_valid_http_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
            matches!(
                b,
                b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.'
                | b'^' | b'_' | b'`' | b'|' | b'~' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z'
            )
        })
}

fn is_valid_http_header_value(value: &str) -> bool {
    !value
        .bytes()
        .any(|b| b == b'\r' || b == b'\n' || b == 0 || (b < 0x20 && b != b'\t') || b == 0x7f)
}

/// Validate custom webhook headers against CRLF/NUL injection and reserved header overrides.
pub fn validate_webhook_headers(
    headers: &HashMap<String, String>,
) -> Result<Vec<(String, String)>, AppError> {
    let mut validated = Vec::with_capacity(headers.len());
    for (raw_name, raw_value) in headers {
        let name = raw_name.trim();
        if !is_valid_http_header_name(name) {
            return Err(AppError::InvalidRequest(format!(
                "invalid webhook header name: '{raw_name}'"
            )));
        }
        let lower = name.to_ascii_lowercase();
        if RESERVED_WEBHOOK_HEADERS.contains(&lower.as_str()) || lower.starts_with("x-webhook-") {
            return Err(AppError::InvalidRequest(format!(
                "webhook header '{name}' is reserved and cannot be overridden"
            )));
        }
        if !is_valid_http_header_value(raw_value) {
            return Err(AppError::InvalidRequest(format!(
                "invalid characters in webhook header value for '{name}'"
            )));
        }
        validated.push((name.to_string(), raw_value.clone()));
    }
    validated.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(validated)
}
