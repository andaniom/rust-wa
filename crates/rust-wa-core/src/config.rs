use std::net::IpAddr;
use std::path::PathBuf;

use clap::Parser;
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

use crate::error::AppError;

pub const DEFAULT_MAX_FILE_SIZE: usize = 50 * 1024 * 1024; // 50 MiB
pub const DEFAULT_WEBHOOK_MAX_RETRIES: u32 = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BasicAuthCredential {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, Parser, Serialize, Deserialize)]
#[command(
    name = "rust-wa",
    about = "WhatsApp Web Multi-Device API, Blast Engine, MCP & Dashboard"
)]
pub struct Config {
    #[arg(long = "host", env = "APP_HOST", default_value = "127.0.0.1")]
    pub host: String,

    #[arg(long = "port", env = "APP_PORT", default_value_t = 3000)]
    pub port: u16,

    #[arg(long = "basic-auth", env = "APP_BASIC_AUTH")]
    pub basic_auth: Option<String>,

    #[arg(
        long = "allow-unauthenticated",
        env = "APP_ALLOW_UNAUTHENTICATED",
        default_value_t = false
    )]
    pub allow_unauthenticated: bool,

    #[arg(long = "database-url", env = "DATABASE_URL")]
    pub database_url: Option<String>,

    #[arg(long = "db-path", env = "DB_PATH")]
    pub db_path: Option<String>,

    #[arg(
        long = "storage-dir",
        env = "STORAGE_DIR",
        default_value = "./data/storage"
    )]
    pub storage_dir: PathBuf,

    #[arg(long = "max-file-size", env = "MAX_FILE_SIZE", default_value_t = DEFAULT_MAX_FILE_SIZE)]
    pub max_file_size: usize,

    #[arg(long = "webhook", env = "WHATSAPP_WEBHOOK")]
    pub whatsapp_webhook: Option<String>,

    #[arg(
        long = "webhook-secret",
        env = "WHATSAPP_WEBHOOK_SECRET",
        default_value = ""
    )]
    pub whatsapp_webhook_secret: String,

    #[arg(
        long = "webhook-events",
        env = "WHATSAPP_WEBHOOK_EVENTS",
        default_value = ""
    )]
    pub whatsapp_webhook_events: String,

    #[arg(
        long = "webhook-ignore-jids",
        env = "WHATSAPP_WEBHOOK_IGNORE_JIDS",
        default_value = ""
    )]
    pub whatsapp_webhook_ignore_jids: String,

    #[arg(long = "webhook-max-retries", env = "WEBHOOK_MAX_RETRIES", default_value_t = DEFAULT_WEBHOOK_MAX_RETRIES)]
    pub webhook_max_retries: u32,

    #[arg(
        long = "allow-private-urls",
        env = "ALLOW_PRIVATE_URLS",
        default_value_t = false
    )]
    pub allow_private_urls: bool,

    #[arg(long = "rust-log", env = "RUST_LOG", default_value = "info")]
    pub rust_log: String,

    #[arg(long = "mcp-stdio", default_value_t = false)]
    pub mcp_stdio: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: 3000,
            basic_auth: None,
            allow_unauthenticated: false,
            database_url: None,
            db_path: None,
            storage_dir: PathBuf::from("./data/storage"),
            max_file_size: DEFAULT_MAX_FILE_SIZE,
            whatsapp_webhook: None,
            whatsapp_webhook_secret: String::new(),
            whatsapp_webhook_events: String::new(),
            whatsapp_webhook_ignore_jids: String::new(),
            webhook_max_retries: DEFAULT_WEBHOOK_MAX_RETRIES,
            allow_private_urls: false,
            rust_log: "info".to_string(),
            mcp_stdio: false,
        }
    }
}

impl Config {
    /// Parse CLI arguments and environment variables.
    pub fn from_env_and_cli() -> Self {
        Self::parse()
    }

    /// Resolve effective SQLite connection string / path.
    /// Priority: `DATABASE_URL` -> `DB_PATH` -> `./data/rust-wa.db`.
    pub fn effective_database_target(&self) -> String {
        if let Some(url) = self
            .database_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return url.to_string();
        }
        if let Some(path) = self
            .db_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return path.to_string();
        }
        "./data/rust-wa.db".to_string()
    }

    /// Directory where per-device `whatsapp-rust-sqlite-storage` session `.db` files reside.
    pub fn sessions_dir(&self) -> PathBuf {
        self.storage_dir.join("sessions")
    }

    /// Returns whether the configured bind host is strictly loopback.
    pub fn is_loopback_host(&self) -> bool {
        is_loopback_host_str(&self.host)
    }

    /// Parse comma-separated `user:pass` pairs from `APP_BASIC_AUTH`.
    pub fn parsed_basic_auth(&self) -> Result<Vec<BasicAuthCredential>, AppError> {
        let Some(raw) = self
            .basic_auth
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(Vec::new());
        };

        let mut creds = Vec::new();
        for entry in raw.split(',') {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some((user, pass)) = trimmed.split_once(':') else {
                return Err(AppError::InvalidRequest(
                    "APP_BASIC_AUTH entries must be formatted as user:pass".to_string(),
                ));
            };
            if user.is_empty() || pass.is_empty() {
                return Err(AppError::InvalidRequest(
                    "APP_BASIC_AUTH username and password must not be empty".to_string(),
                ));
            }
            creds.push(BasicAuthCredential {
                username: user.to_string(),
                password: pass.to_string(),
            });
        }
        Ok(creds)
    }

    /// Enforce fail-closed startup authentication policy:
    /// non-loopback binds require `APP_BASIC_AUTH` unless `APP_ALLOW_UNAUTHENTICATED=true`.
    pub fn validate_startup_auth(&self) -> Result<(), AppError> {
        let creds = self.parsed_basic_auth()?;
        if !self.is_loopback_host() && creds.is_empty() && !self.allow_unauthenticated {
            return Err(AppError::Unauthorized(format!(
                "refusing to bind non-loopback host '{}' without APP_BASIC_AUTH (set APP_ALLOW_UNAUTHENTICATED=true to override)",
                self.host
            )));
        }
        if self.max_file_size == 0 {
            return Err(AppError::InvalidRequest(
                "MAX_FILE_SIZE must be greater than 0".to_string(),
            ));
        }
        Ok(())
    }

    /// Constant-time HTTP Basic Auth check against configured credentials.
    /// Returns `Ok(true)` if auth is disabled or credentials match, `Ok(false)` if credentials fail.
    pub fn verify_basic_auth(&self, username: &str, password: &str) -> Result<bool, AppError> {
        let creds = self.parsed_basic_auth()?;
        if creds.is_empty() {
            return Ok(true);
        }
        let mut matched = false;
        for cred in creds {
            let u_ok = constant_time_str_eq(cred.username.as_bytes(), username.as_bytes());
            let p_ok = constant_time_str_eq(cred.password.as_bytes(), password.as_bytes());
            matched |= u_ok & p_ok;
        }
        Ok(matched)
    }

    /// Parse comma-separated global webhook URLs.
    pub fn global_webhook_urls(&self) -> Vec<String> {
        split_csv_list(self.whatsapp_webhook.as_deref().unwrap_or(""))
    }

    /// Parse comma-separated global webhook event allow-list.
    pub fn global_webhook_events(&self) -> Vec<String> {
        split_csv_list(&self.whatsapp_webhook_events)
    }

    /// Parse comma-separated global webhook JID ignore rules.
    pub fn global_webhook_ignore_jids(&self) -> Vec<String> {
        split_csv_list(&self.whatsapp_webhook_ignore_jids)
    }
}

pub fn split_csv_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

pub fn is_loopback_host_str(host: &str) -> bool {
    let normalized = host.trim().trim_start_matches('[').trim_end_matches(']');
    if normalized.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if let Ok(ip) = normalized.parse::<IpAddr>() {
        return ip.is_loopback();
    }
    false
}

/// Constant-time byte-slice comparison without leaking length early via non-constant branches
/// beyond standard HMAC/BasicAuth length equality.
pub fn constant_time_str_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    bool::from(a.ct_eq(b))
}
