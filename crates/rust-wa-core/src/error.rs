use serde::Serialize;
use thiserror::Error;
use utoipa::ToSchema;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("invalid request: {0}")]
    InvalidRequest(String),

    #[error("device_id is required when 0 or >1 devices exist")]
    DeviceIdRequired,

    #[error("unauthorized: {0}")]
    Unauthorized(String),

    #[error("avatar is hidden by user privacy settings")]
    AvatarHidden,

    #[error("device not found: {0}")]
    DeviceNotFound(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("avatar not set")]
    AvatarNotSet,

    #[error("idempotency key already used with a different request payload")]
    IdempotencyKeyReused,

    #[error("device is not logged in: {0}")]
    DeviceNotLoggedIn(String),

    #[error("payload too large: {0}")]
    PayloadTooLarge(String),

    #[error("internal error: {0}")]
    Internal(String),
}

impl AppError {
    pub fn invalid_request(msg: impl Into<String>) -> Self {
        Self::InvalidRequest(msg.into())
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::NotFound(msg.into())
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self::Internal(msg.into())
    }

    pub fn error_code(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "INVALID_REQUEST",
            Self::DeviceIdRequired => "DEVICE_ID_REQUIRED",
            Self::Unauthorized(_) => "UNAUTHORIZED",
            Self::AvatarHidden => "AVATAR_HIDDEN",
            Self::DeviceNotFound(_) => "DEVICE_NOT_FOUND",
            Self::NotFound(_) => "NOT_FOUND",
            Self::AvatarNotSet => "AVATAR_NOT_SET",
            Self::IdempotencyKeyReused => "IDEMPOTENCY_KEY_REUSED",
            Self::DeviceNotLoggedIn(_) => "DEVICE_NOT_LOGGED_IN",
            Self::PayloadTooLarge(_) => "PAYLOAD_TOO_LARGE",
            Self::Internal(_) => "INTERNAL_ERROR",
        }
    }

    pub fn status_code_u16(&self) -> u16 {
        match self {
            Self::InvalidRequest(_) | Self::DeviceIdRequired => 400,
            Self::Unauthorized(_) => 401,
            Self::AvatarHidden => 403,
            Self::DeviceNotFound(_) | Self::NotFound(_) | Self::AvatarNotSet => 404,
            Self::IdempotencyKeyReused | Self::DeviceNotLoggedIn(_) => 409,
            Self::PayloadTooLarge(_) => 413,
            Self::Internal(_) => 500,
        }
    }

    pub fn to_error_response(&self) -> ErrorResponseBody {
        ErrorResponseBody {
            code: self.error_code().to_string(),
            message: self.to_string(),
            results: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ErrorResponseBody {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub results: Option<serde_json::Value>,
}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> Self {
        match err {
            sqlx::Error::RowNotFound => Self::NotFound("record not found".to_string()),
            other => Self::Internal(format!("database error: {other}")),
        }
    }
}

impl From<serde_json::Error> for AppError {
    fn from(err: serde_json::Error) -> Self {
        Self::InvalidRequest(format!("json error: {err}"))
    }
}

impl From<std::io::Error> for AppError {
    fn from(err: std::io::Error) -> Self {
        Self::Internal(format!("io error: {err}"))
    }
}

impl From<anyhow::Error> for AppError {
    fn from(err: anyhow::Error) -> Self {
        Self::Internal(err.to_string())
    }
}
