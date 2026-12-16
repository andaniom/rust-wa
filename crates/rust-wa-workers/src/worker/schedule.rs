use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Datelike, Days, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, SecondsFormat, TimeZone, Utc};
use chrono_tz::Tz;
use rust_wa_core::config::Config;
use rust_wa_core::db::messages::UpsertMessageParams;
use rust_wa_core::db::pool::now_rfc3339;
use rust_wa_core::db::schedules::ScheduleRepo;
use rust_wa_core::domain::{
    MediaKind, ScheduleRecurrence, ScheduledSendRecord, SendContactCmd, SendInteractiveCmd,
    SendLinkCmd, SendLocationCmd, SendMediaCmd, SendMessageOutcome, SendPollCmd, SendTextCmd,
};
use rust_wa_core::error::AppError;
use rust_wa_whatsapp::DeviceManager;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::worker::blast::{default_mime_for_kind, resolve_asset_bytes};

pub const MAX_SCHEDULE_ATTEMPTS: i64 = 3;
pub const DEFAULT_SCHEDULE_POLL_INTERVAL_SECS: u64 = 2;
pub const DEFAULT_SCHEDULE_RETRY_BACKOFF_SECS: i64 = 5;

#[derive(Debug, Clone)]
pub struct ScheduleWorkerConfig {
    pub poll_interval: Duration,
    pub retry_backoff_secs: i64,
}

impl Default for ScheduleWorkerConfig {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(DEFAULT_SCHEDULE_POLL_INTERVAL_SECS),
            retry_backoff_secs: DEFAULT_SCHEDULE_RETRY_BACKOFF_SECS,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScheduledMediaPayload {
    #[serde(default)]
    pub caption: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub data_base64: Option<String>,
    #[serde(default)]
    pub media_url: Option<String>,
    #[serde(default)]
    pub view_once: bool,
    #[serde(default = "default_true")]
    pub compress: bool,
    #[serde(default)]
    pub ptt: bool,
    #[serde(default)]
    pub media_duration: Option<u32>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScheduledTextPayload {
    pub message: String,
    #[serde(default)]
    pub reply_message_id: Option<String>,
    #[serde(default)]
    pub mentions: Vec<String>,
    #[serde(default)]
    pub is_forwarded: bool,
    #[serde(default)]
    pub duration: Option<u32>,
}

/// Worker for `scheduled_sends` supporting `once`, `daily`, `weekly`, `monthly`
/// with IANA timezone + DST handling, startup recovery, and 3-attempt retry.
#[derive(Clone)]
pub struct ScheduleWorker {
    pool: sqlx::SqlitePool,
    config: Arc<Config>,
    device_manager: DeviceManager,
    worker_config: ScheduleWorkerConfig,
}

impl ScheduleWorker {
    pub fn new(
        pool: sqlx::SqlitePool,
        config: Arc<Config>,
        device_manager: DeviceManager,
    ) -> Self {
        Self::with_config(pool, config, device_manager, ScheduleWorkerConfig::default())
    }

    pub fn with_config(
        pool: sqlx::SqlitePool,
        config: Arc<Config>,
        device_manager: DeviceManager,
        worker_config: ScheduleWorkerConfig,
    ) -> Self {
        Self {
            pool,
            config,
            device_manager,
            worker_config,
        }
    }

    /// Startup recovery: transition interrupted `running` schedules back to `pending`
    /// while preserving `attempts` and `pending_message_id` for idempotent retry.
    pub async fn recover_on_startup(&self) -> Result<u64, AppError> {
        ScheduleRepo::recover_interrupted_on_startup(&self.pool).await
    }

    /// Spawn the background schedule polling loop.
    pub fn spawn(&self) -> (JoinHandle<()>, watch::Sender<bool>) {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let worker = self.clone();
        let handle = tokio::spawn(async move {
            worker.run(shutdown_rx).await;
        });
        (handle, shutdown_tx)
    }

    /// Run startup recovery and then poll due schedules until shutdown.
    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) {
        match self.recover_on_startup().await {
            Ok(recovered) if recovered > 0 => {
                warn!(
                    recovered_schedules = recovered,
                    "ScheduleWorker recovered interrupted running schedules"
                );
            }
            Ok(_) => {}
            Err(err) => {
                error!(error = %err, "ScheduleWorker startup recovery failed");
            }
        }

        info!("ScheduleWorker started");

        let mut ticker = tokio::time::interval(self.worker_config.poll_interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        info!("ScheduleWorker shutting down");
                        break;
                    }
                }
                _ = ticker.tick() => {
                    loop {
                        if *shutdown.borrow() {
                            return;
                        }
                        match self.step().await {
                            Ok(true) => continue,
                            Ok(false) => break,
                            Err(err) => {
                                warn!(error = %err, "ScheduleWorker step failed");
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    /// Claim and process at most one due schedule.
    /// Returns `Ok(true)` if a due schedule was processed, `Ok(false)` otherwise.
    pub async fn step(&self) -> Result<bool, AppError> {
        let now = now_rfc3339();
        let generated_msg_id = Uuid::new_v4().to_string();
        let Some(record) =
            ScheduleRepo::claim_due_one(&self.pool, &now, &generated_msg_id).await?
        else {
            return Ok(false);
        };

        let recurrence = ScheduleRecurrence::parse(&record.recurrence).unwrap_or(ScheduleRecurrence::Once);
        let weekdays: Vec<u32> = serde_json::from_str(&record.weekdays_json).unwrap_or_default();
        let current_run_utc = DateTime::parse_from_rfc3339(&record.next_run_at)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now());
        // Preserve the original scheduled wall-clock time-of-day across retries and DST
        // spring-forward gaps so neither retry backoffs nor gap days drift recurring schedules.
        let target_wall_time = extract_scheduled_wall_time(&record.scheduled_at, &record.timezone);
        let anchor_utc = if let Some(sched_time) = target_wall_time
            && let Ok(tz) = parse_timezone(&record.timezone)
        {
            let run_local = current_run_utc.with_timezone(&tz);
            resolve_local_datetime(tz, run_local.date_naive(), sched_time)
                .unwrap_or(current_run_utc)
        } else {
            current_run_utc
        };

        match self.execute_schedule(&record).await {
            Ok((outcome, own_jid, own_push_name, content_preview, media_type, filename, mime_type, file_length)) => {
                let (url, direct_path, media_key, file_sha256, file_enc_sha256, file_length) =
                    match outcome.media {
                        Some(m) => (
                            m.url,
                            m.direct_path,
                            (!m.media_key.is_empty()).then_some(m.media_key),
                            (!m.file_sha256.is_empty()).then_some(m.file_sha256),
                            (!m.file_enc_sha256.is_empty()).then_some(m.file_enc_sha256),
                            if m.file_length > 0 {
                                m.file_length
                            } else {
                                file_length
                            },
                        ),
                        None => (String::new(), String::new(), None, None, None, file_length),
                    };

                if let Err(err) = self
                    .device_manager
                    .record_outgoing_message(
                        UpsertMessageParams {
                            id: outcome.message_id.clone(),
                            chat_jid: outcome.chat_jid.clone(),
                            device_id: record.device_id.clone(),
                            sender: own_jid,
                            sender_name: own_push_name,
                            content: content_preview,
                            timestamp: outcome.timestamp.clone(),
                            is_from_me: true,
                            media_type,
                            filename,
                            mime_type,
                            url,
                            direct_path,
                            media_key,
                            file_sha256,
                            file_enc_sha256,
                            file_length,
                            context_metadata: String::new(),
                        },
                        None,
                    )
                    .await
                {
                    warn!(
                        schedule_id = %record.id,
                        error = %err,
                        "failed to persist outgoing scheduled message"
                    );
                }

                let new_occurrences_sent = record.occurrences_sent + 1;
                let next_occ = compute_next_occurrence_with_wall_time(
                    anchor_utc,
                    target_wall_time,
                    &record.timezone,
                    recurrence,
                    &weekdays,
                    record.day_of_month,
                    record.end_at.as_deref(),
                    record.occurrence_limit,
                    new_occurrences_sent,
                )?;

                match next_occ {
                    Some(next_dt) => {
                        let next_str = next_dt.to_rfc3339_opts(SecondsFormat::Secs, true);
                        ScheduleRepo::mark_occurrence_sent(
                            &self.pool,
                            &record.id,
                            Some(&next_str),
                            "pending",
                        )
                        .await?;
                    }
                    None => {
                        ScheduleRepo::mark_occurrence_sent(
                            &self.pool,
                            &record.id,
                            None,
                            "completed",
                        )
                        .await?;
                    }
                }

                if self.worker_config.retry_backoff_secs > 0 {
                    let cooldown_until = (Utc::now() + chrono::Duration::seconds(2))
                        .to_rfc3339_opts(SecondsFormat::Secs, true);
                    ScheduleRepo::record_account_cooldown(
                        &self.pool,
                        &record.account,
                        &cooldown_until,
                    )
                    .await?;
                }
            }
            Err(err) => {
                let err_msg = err.to_string();
                if record.attempts < MAX_SCHEDULE_ATTEMPTS {
                    let retry_at = if self.worker_config.retry_backoff_secs > 0 {
                        Some(
                            (Utc::now()
                                + chrono::Duration::seconds(
                                    self.worker_config.retry_backoff_secs,
                                ))
                            .to_rfc3339_opts(SecondsFormat::Secs, true),
                        )
                    } else {
                        None
                    };
                    ScheduleRepo::mark_attempt_failed(
                        &self.pool,
                        &record.id,
                        &err_msg,
                        retry_at.as_deref(),
                        "pending",
                        false,
                    )
                    .await?;
                } else if recurrence == ScheduleRecurrence::Once {
                    ScheduleRepo::mark_attempt_failed(
                        &self.pool,
                        &record.id,
                        &err_msg,
                        None,
                        "failed",
                        false,
                    )
                    .await?;
                } else {
                    let next_occ = compute_next_occurrence_with_wall_time(
                        anchor_utc,
                        target_wall_time,
                        &record.timezone,
                        recurrence,
                        &weekdays,
                        record.day_of_month,
                        record.end_at.as_deref(),
                        record.occurrence_limit,
                        record.occurrences_sent,
                    )?;
                    match next_occ {
                        Some(next_dt) => {
                            let next_str = next_dt.to_rfc3339_opts(SecondsFormat::Secs, true);
                            ScheduleRepo::mark_attempt_failed(
                                &self.pool,
                                &record.id,
                                &err_msg,
                                Some(&next_str),
                                "pending",
                                true,
                            )
                            .await?;
                        }
                        None => {
                            ScheduleRepo::mark_attempt_failed(
                                &self.pool,
                                &record.id,
                                &err_msg,
                                None,
                                "failed",
                                false,
                            )
                            .await?;
                        }
                    }
                }
            }
        }

        Ok(true)
    }

    async fn execute_schedule(
        &self,
        record: &ScheduledSendRecord,
    ) -> Result<(SendMessageOutcome, String, String, String, String, String, String, i64), AppError> {
        let client = self.device_manager.get_client(&record.device_id).await?;
        let snap = client.status().await;
        let message_id = (!record.pending_message_id.is_empty()).then(|| record.pending_message_id.clone());

        let msg_type = record.message_type.trim().to_ascii_lowercase();
        match msg_type.as_str() {
            "text" => {
                let payload: ScheduledTextPayload = serde_json::from_str(&record.payload_json)?;
                let outcome = client
                    .send_text(SendTextCmd {
                        phone: record.recipient.clone(),
                        message: payload.message.clone(),
                        reply_message_id: payload.reply_message_id,
                        mentions: payload.mentions,
                        is_forwarded: payload.is_forwarded,
                        duration_secs: payload.duration,
                        message_id,
                    })
                    .await?;
                Ok((
                    outcome,
                    snap.jid,
                    snap.push_name,
                    payload.message,
                    String::new(),
                    String::new(),
                    String::new(),
                    0,
                ))
            }
            "image" | "video" | "audio" | "file" | "document" | "sticker" => {
                let kind = match msg_type.as_str() {
                    "image" => MediaKind::Image,
                    "video" => MediaKind::Video,
                    "audio" => MediaKind::Audio,
                    "sticker" => MediaKind::Sticker,
                    _ => MediaKind::File,
                };
                let payload: ScheduledMediaPayload = serde_json::from_str(&record.payload_json)?;
                let bytes = resolve_asset_bytes(
                    payload.data_base64.as_deref(),
                    payload.media_url.as_deref(),
                    self.config.max_file_size,
                    self.config.allow_private_urls,
                )
                .await?;
                let file_len = bytes.len() as i64;
                let mime_type = if payload.mime_type.trim().is_empty() {
                    default_mime_for_kind(kind).to_string()
                } else {
                    payload.mime_type.clone()
                };
                let filename = payload.filename.clone().unwrap_or_default();
                let content = payload.caption.clone().unwrap_or_default();

                let outcome = client
                    .send_media(SendMediaCmd {
                        phone: record.recipient.clone(),
                        kind,
                        data: bytes,
                        filename: payload.filename,
                        mime_type: mime_type.clone(),
                        caption: payload.caption,
                        reply_message_id: None,
                        view_once: payload.view_once,
                        compress: payload.compress,
                        ptt: payload.ptt,
                        is_forwarded: false,
                        duration_secs: None,
                        media_duration_secs: payload.media_duration,
                        reused_upload: None,
                        message_id,
                    })
                    .await?;

                Ok((
                    outcome,
                    snap.jid,
                    snap.push_name,
                    content,
                    kind.as_str().to_string(),
                    filename,
                    mime_type,
                    file_len,
                ))
            }
            "contact" => {
                let mut cmd: SendContactCmd = serde_json::from_str(&record.payload_json)?;
                cmd.message_id = message_id;
                let preview = format!("{}: {}", cmd.contact_name, cmd.contact_phone);
                let outcome = client.send_contact(cmd).await?;
                Ok((
                    outcome,
                    snap.jid,
                    snap.push_name,
                    preview,
                    "contact".to_string(),
                    String::new(),
                    String::new(),
                    0,
                ))
            }
            "link" => {
                let mut cmd: SendLinkCmd = serde_json::from_str(&record.payload_json)?;
                cmd.message_id = message_id;
                let preview = cmd.link.clone();
                let outcome = client.send_link(cmd).await?;
                Ok((
                    outcome,
                    snap.jid,
                    snap.push_name,
                    preview,
                    String::new(),
                    String::new(),
                    String::new(),
                    0,
                ))
            }
            "location" => {
                let mut cmd: SendLocationCmd = serde_json::from_str(&record.payload_json)?;
                cmd.message_id = message_id;
                let preview = format!("{:.6},{:.6}", cmd.latitude, cmd.longitude);
                let outcome = client.send_location(cmd).await?;
                Ok((
                    outcome,
                    snap.jid,
                    snap.push_name,
                    preview,
                    "location".to_string(),
                    String::new(),
                    String::new(),
                    0,
                ))
            }
            "poll" => {
                let mut cmd: SendPollCmd = serde_json::from_str(&record.payload_json)?;
                cmd.message_id = message_id;
                let preview = cmd.question.clone();
                let outcome = client.send_poll(cmd).await?;
                Ok((
                    outcome,
                    snap.jid,
                    snap.push_name,
                    preview,
                    "poll".to_string(),
                    String::new(),
                    String::new(),
                    0,
                ))
            }
            "interactive" => {
                let mut cmd: SendInteractiveCmd = serde_json::from_str(&record.payload_json)?;
                cmd.message_id = message_id;
                let preview = cmd.body.clone();
                let outcome = client.send_interactive(cmd).await?;
                Ok((
                    outcome,
                    snap.jid,
                    snap.push_name,
                    preview,
                    String::new(),
                    String::new(),
                    String::new(),
                    0,
                ))
            }
            other => Err(AppError::InvalidRequest(format!(
                "unsupported scheduled message_type '{other}'"
            ))),
        }
    }

    pub async fn pause(
        &self,
        device_id: &str,
        schedule_id: &str,
    ) -> Result<ScheduledSendRecord, AppError> {
        ScheduleRepo::pause(&self.pool, device_id, schedule_id).await
    }

    pub async fn resume(
        &self,
        device_id: &str,
        schedule_id: &str,
    ) -> Result<ScheduledSendRecord, AppError> {
        ScheduleRepo::resume(&self.pool, device_id, schedule_id).await
    }

    pub async fn cancel(
        &self,
        device_id: &str,
        schedule_id: &str,
    ) -> Result<ScheduledSendRecord, AppError> {
        ScheduleRepo::cancel(&self.pool, device_id, schedule_id).await
    }
}

/// Parse an IANA timezone name (defaulting to `"UTC"` if empty).
pub fn parse_timezone(timezone: &str) -> Result<Tz, AppError> {
    let trimmed = timezone.trim();
    let effective = if trimmed.is_empty() { "UTC" } else { trimmed };
    effective.parse::<Tz>().map_err(|_| {
        AppError::InvalidRequest(format!("invalid IANA timezone '{timezone}'"))
    })
}

/// Resolve a `(NaiveDate, NaiveTime)` in `tz` to UTC with explicit DST rules:
/// - `LocalResult::Single(dt)` -> `dt.with_timezone(&Utc)`
/// - `LocalResult::Ambiguous(earliest, _)` -> `earliest.with_timezone(&Utc)`
/// - `LocalResult::None` (spring-forward gap) -> earliest valid instant after the gap
pub fn resolve_local_datetime(
    tz: Tz,
    date: NaiveDate,
    time: NaiveTime,
) -> Result<DateTime<Utc>, AppError> {
    let naive = NaiveDateTime::new(date, time);
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(dt) => Ok(dt.with_timezone(&Utc)),
        LocalResult::Ambiguous(earliest, _latest) => Ok(earliest.with_timezone(&Utc)),
        LocalResult::None => {
            for mins in 1..=1440 {
                let candidate = naive + chrono::Duration::minutes(mins);
                match tz.from_local_datetime(&candidate) {
                    LocalResult::Single(dt) => return Ok(dt.with_timezone(&Utc)),
                    LocalResult::Ambiguous(earliest, _) => return Ok(earliest.with_timezone(&Utc)),
                    LocalResult::None => continue,
                }
            }
            Err(AppError::InvalidRequest(format!(
                "unable to resolve local datetime '{naive}' in timezone '{tz}'"
            )))
        }
    }
}

/// Parse a scheduled timestamp string (RFC3339 or naive local `YYYY-MM-DDTHH:MM:SS`)
/// in `timezone` into UTC with DST resolution.
pub fn parse_scheduled_at_utc(
    scheduled_at: &str,
    timezone: &str,
) -> Result<DateTime<Utc>, AppError> {
    let trimmed = scheduled_at.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidRequest(
            "scheduled_at must not be empty".to_string(),
        ));
    }

    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Ok(dt.with_timezone(&Utc));
    }

    let tz = parse_timezone(timezone)?;
    let naive = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S"))
        .or_else(|_| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M"))
        .or_else(|_| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M"))
        .map_err(|e| {
            AppError::InvalidRequest(format!("invalid scheduled_at '{scheduled_at}': {e}"))
        })?;

    resolve_local_datetime(tz, naive.date(), naive.time())
}

/// Return the number of days in `(year, month)` (1-based month `1..=12`).
pub fn days_in_month(year: i32, month: u32) -> u32 {
    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let first_next = NaiveDate::from_ymd_opt(ny, nm, 1).expect("valid next month");
    first_next.pred_opt().expect("valid last day").day()
}

fn extract_scheduled_wall_time(scheduled_at: &str, timezone: &str) -> Option<NaiveTime> {
    let trimmed = scheduled_at.trim();
    if trimmed.is_empty() {
        return None;
    }
    let tz = parse_timezone(timezone).ok()?;
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&tz).time());
    }
    let naive = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S"))
        .or_else(|_| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M"))
        .or_else(|_| NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M"))
        .ok()?;
    Some(naive.time())
}

/// Compute the next occurrence UTC timestamp for a schedule after `current_run_utc`.
/// Returns `Ok(None)` when no further occurrences remain (due to `once`, `end_at`, or `occurrence_limit`).
#[allow(clippy::too_many_arguments)]
pub fn compute_next_occurrence(
    current_run_utc: DateTime<Utc>,
    timezone: &str,
    recurrence: ScheduleRecurrence,
    weekdays: &[u32],
    day_of_month: Option<i64>,
    end_at: Option<&str>,
    occurrence_limit: Option<i64>,
    occurrences_completed_so_far: i64,
) -> Result<Option<DateTime<Utc>>, AppError> {
    compute_next_occurrence_with_wall_time(
        current_run_utc,
        None,
        timezone,
        recurrence,
        weekdays,
        day_of_month,
        end_at,
        occurrence_limit,
        occurrences_completed_so_far,
    )
}

#[allow(clippy::too_many_arguments)]
fn compute_next_occurrence_with_wall_time(
    current_run_utc: DateTime<Utc>,
    target_wall_time: Option<NaiveTime>,
    timezone: &str,
    recurrence: ScheduleRecurrence,
    weekdays: &[u32],
    day_of_month: Option<i64>,
    end_at: Option<&str>,
    occurrence_limit: Option<i64>,
    occurrences_completed_so_far: i64,
) -> Result<Option<DateTime<Utc>>, AppError> {
    if let Some(limit) = occurrence_limit
        && occurrences_completed_so_far >= limit
    {
        return Ok(None);
    }

    if recurrence == ScheduleRecurrence::Once {
        return Ok(None);
    }

    let tz = parse_timezone(timezone)?;
    let current_local = current_run_utc.with_timezone(&tz);
    let local_time = target_wall_time.unwrap_or_else(|| current_local.time());
    let current_date = current_local.date_naive();

    let next_date = match recurrence {
        ScheduleRecurrence::Once => unreachable!(),
        ScheduleRecurrence::Daily => current_date
            .checked_add_days(Days::new(1))
            .ok_or_else(|| AppError::InvalidRequest("date overflow computing daily recurrence".to_string()))?,
        ScheduleRecurrence::Weekly => {
            let valid_days: Vec<u32> = weekdays.iter().copied().filter(|&d| d <= 6).collect();
            let target_days = if valid_days.is_empty() {
                vec![current_date.weekday().num_days_from_sunday()]
            } else {
                valid_days
            };
            let mut found = None;
            for offset in 1..=7 {
                if let Some(cand) = current_date.checked_add_days(Days::new(offset))
                    && target_days.contains(&cand.weekday().num_days_from_sunday())
                {
                    found = Some(cand);
                    break;
                }
            }
            found.ok_or_else(|| {
                AppError::InvalidRequest("failed to compute weekly recurrence date".to_string())
            })?
        }
        ScheduleRecurrence::Monthly => {
            let target_dom = day_of_month
                .unwrap_or_else(|| i64::from(current_date.day()))
                .clamp(1, 31) as u32;
            let year = current_date.year();
            let month = current_date.month();
            let (next_year, next_month) = if month == 12 {
                (year + 1, 1)
            } else {
                (year, month + 1)
            };
            let max_day = days_in_month(next_year, next_month);
            let clamped_day = target_dom.min(max_day);
            NaiveDate::from_ymd_opt(next_year, next_month, clamped_day).ok_or_else(|| {
                AppError::InvalidRequest("invalid date in monthly recurrence".to_string())
            })?
        }
    };

    let next_utc = resolve_local_datetime(tz, next_date, local_time)?;

    if let Some(end_str) = end_at.map(str::trim).filter(|s| !s.is_empty()) {
        let end_utc = parse_scheduled_at_utc(end_str, timezone)?;
        if next_utc > end_utc {
            return Ok(None);
        }
    }

    Ok(Some(next_utc))
}
