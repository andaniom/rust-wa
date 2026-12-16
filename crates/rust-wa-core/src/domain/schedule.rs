use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleRecurrence {
    Once,
    Daily,
    Weekly,
    Monthly,
}

impl ScheduleRecurrence {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Daily => "daily",
            Self::Weekly => "weekly",
            Self::Monthly => "monthly",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "once" => Some(Self::Once),
            "daily" => Some(Self::Daily),
            "weekly" => Some(Self::Weekly),
            "monthly" => Some(Self::Monthly),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleStatus {
    Pending,
    Running,
    Paused,
    Completed,
    Cancelled,
    Failed,
}

impl ScheduleStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScheduledSendRecord {
    pub id: String,
    pub device_id: String,
    pub account: String,
    pub recipient: String,
    pub message_type: String,
    pub payload_json: String,
    pub scheduled_at: String,
    pub timezone: String,
    pub recurrence: String,
    pub weekdays_json: String,
    pub day_of_month: Option<i64>,
    pub end_at: Option<String>,
    pub occurrence_limit: Option<i64>,
    pub occurrences_sent: i64,
    pub status: String,
    pub pending_message_id: String,
    pub attempts: i64,
    pub last_error: String,
    pub next_run_at: String,
    pub idempotency_key: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateScheduleInput {
    pub id: String,
    pub device_id: String,
    pub account: String,
    pub recipient: String,
    pub message_type: String,
    pub payload_json: String,
    pub scheduled_at: String,
    pub timezone: String,
    pub recurrence: ScheduleRecurrence,
    pub weekdays_json: String,
    pub day_of_month: Option<i64>,
    pub end_at: Option<String>,
    pub occurrence_limit: Option<i64>,
    pub next_run_at: String,
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema, IntoParams)]
pub struct ScheduleListFilter {
    pub status: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}
