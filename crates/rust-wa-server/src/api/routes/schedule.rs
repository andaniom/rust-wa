use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use rust_wa_core::db::schedules::ScheduleRepo;
use rust_wa_core::domain::{ApiResponse, Paginated, ScheduleListFilter, ScheduledSendRecord};
use serde::Deserialize;
use utoipa::IntoParams;

use crate::api::middleware::resolve_device;
use crate::api::response::{ApiJson, ApiResult};
use crate::state::AppState;

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct DeviceQuery {
    pub device_id: Option<String>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct ScheduleListQuery {
    pub device_id: Option<String>,
    pub status: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[utoipa::path(
    get,
    path = "/send/schedules",
    tag = "Schedules",
    security(("basic_auth" = [])),
    params(
        ScheduleListQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses(
        (status = 200, description = "Paginated scheduled sends", body = inline(ApiResponse<Paginated<ScheduledSendRecord>>))
    )
)]
pub async fn list_schedules(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ScheduleListQuery>,
) -> ApiResult<Paginated<ScheduledSendRecord>> {
    let (record, _) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let filter = ScheduleListFilter {
        status: query.status,
        limit: query.limit,
        offset: query.offset,
    };
    let page = ScheduleRepo::list(&state.pool, &record.device_id, &filter).await?;
    Ok(ApiJson::ok("schedules listed", page))
}

#[utoipa::path(
    get,
    path = "/send/schedules/{schedule_id}",
    tag = "Schedules",
    security(("basic_auth" = [])),
    params(
        ("schedule_id" = String, Path, description = "Schedule ID"),
        DeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses(
        (status = 200, description = "Scheduled send detail", body = inline(ApiResponse<ScheduledSendRecord>))
    )
)]
pub async fn get_schedule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(schedule_id): Path<String>,
    Query(query): Query<DeviceQuery>,
) -> ApiResult<ScheduledSendRecord> {
    let (record, _) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let sched = ScheduleRepo::get(&state.pool, &record.device_id, &schedule_id).await?;
    Ok(ApiJson::ok("schedule detail", sched))
}

#[utoipa::path(
    post,
    path = "/send/schedules/{schedule_id}/pause",
    tag = "Schedules",
    security(("basic_auth" = [])),
    params(
        ("schedule_id" = String, Path, description = "Schedule ID"),
        DeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses(
        (status = 200, description = "Paused schedule", body = inline(ApiResponse<ScheduledSendRecord>))
    )
)]
pub async fn pause_schedule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(schedule_id): Path<String>,
    Query(query): Query<DeviceQuery>,
) -> ApiResult<ScheduledSendRecord> {
    let (record, _) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let sched = state
        .schedule_worker
        .pause(&record.device_id, &schedule_id)
        .await?;
    Ok(ApiJson::ok("schedule paused", sched))
}

#[utoipa::path(
    post,
    path = "/send/schedules/{schedule_id}/resume",
    tag = "Schedules",
    security(("basic_auth" = [])),
    params(
        ("schedule_id" = String, Path, description = "Schedule ID"),
        DeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses(
        (status = 200, description = "Resumed schedule", body = inline(ApiResponse<ScheduledSendRecord>))
    )
)]
pub async fn resume_schedule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(schedule_id): Path<String>,
    Query(query): Query<DeviceQuery>,
) -> ApiResult<ScheduledSendRecord> {
    let (record, _) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let sched = state
        .schedule_worker
        .resume(&record.device_id, &schedule_id)
        .await?;
    Ok(ApiJson::ok("schedule resumed", sched))
}

#[utoipa::path(
    post,
    path = "/send/schedules/{schedule_id}/cancel",
    tag = "Schedules",
    security(("basic_auth" = [])),
    params(
        ("schedule_id" = String, Path, description = "Schedule ID"),
        DeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses(
        (status = 200, description = "Cancelled schedule", body = inline(ApiResponse<ScheduledSendRecord>))
    )
)]
pub async fn cancel_schedule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(schedule_id): Path<String>,
    Query(query): Query<DeviceQuery>,
) -> ApiResult<ScheduledSendRecord> {
    let (record, _) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let sched = state
        .schedule_worker
        .cancel(&record.device_id, &schedule_id)
        .await?;
    Ok(ApiJson::ok("schedule cancelled", sched))
}
