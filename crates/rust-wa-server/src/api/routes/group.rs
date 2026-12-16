use axum::extract::{Multipart, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use rust_wa_core::domain::{
    ApiResponse, GroupInfoResult, GroupParticipant, JoinRequestEntry, Paginated, PaginationQuery,
    ParticipantAction, ParticipantActionOutcome, normalize_jid,
};
use rust_wa_core::error::AppError;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::api::middleware::resolve_device;
use crate::api::response::{ApiErrorResponse, ApiJson, ApiResult, AppJson};
use crate::state::AppState;

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct GroupDeviceQuery {
    pub device_id: Option<String>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct GroupIdQuery {
    pub device_id: Option<String>,
    pub group_id: String,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct GroupPaginatedQuery {
    pub device_id: Option<String>,
    pub group_id: String,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct GroupLinkQuery {
    pub device_id: Option<String>,
    pub link: String,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct GroupInviteLinkQuery {
    pub device_id: Option<String>,
    pub group_id: String,
    pub reset: Option<bool>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateGroupRequest {
    pub title: String,
    #[serde(default)]
    pub participants: Vec<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct GroupParticipantsRequest {
    pub group_id: String,
    pub participants: Vec<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct GroupJoinLinkRequest {
    pub link: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct GroupIdRequest {
    pub group_id: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct GroupNameRequest {
    pub group_id: String,
    pub name: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct GroupTopicRequest {
    pub group_id: String,
    pub topic: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct GroupLockedRequest {
    pub group_id: String,
    pub locked: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct GroupAnnounceRequest {
    pub group_id: String,
    pub announce: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct GroupInviteLinkResponse {
    pub group_id: String,
    pub invite_link: String,
    pub link: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct GroupJoinResponse {
    pub group_id: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct GroupPhotoResponse {
    pub group_id: String,
    pub picture_id: Option<String>,
}

#[derive(Debug, ToSchema)]
#[allow(dead_code)]
pub struct GroupPhotoMultipartSchema {
    pub group_id: String,
    #[schema(value_type = Option<String>, format = Binary)]
    pub photo: Option<String>,
}

fn normalize_group_jid(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidRequest("group_id must not be empty".to_string()));
    }
    if trimmed.contains('@') {
        normalize_jid(trimmed)
    } else {
        Ok(format!("{trimmed}@g.us"))
    }
}

/// Mitigate CSV spreadsheet formula injection by prefixing leading `=`, `+`, `-`, `@`, `\t`, `\r`
/// (including after leading whitespace) with a single quote `'`.
pub fn sanitize_csv_cell(val: &str) -> String {
    let starts_dangerous = |s: &str| {
        s.starts_with('=')
            || s.starts_with('+')
            || s.starts_with('-')
            || s.starts_with('@')
            || s.starts_with('\t')
            || s.starts_with('\r')
    };
    if starts_dangerous(val) || starts_dangerous(val.trim_start()) {
        format!("'{val}")
    } else {
        val.to_string()
    }
}

#[utoipa::path(
    get,
    path = "/group/info",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupIdQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Group metadata", body = inline(ApiResponse<GroupInfoResult>)))
)]
pub async fn group_info(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupIdQuery>,
) -> ApiResult<GroupInfoResult> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let gjid = normalize_group_jid(&query.group_id)?;
    let info = client.group_info(&gjid).await?;
    Ok(ApiJson::ok("group info fetched", info))
}

#[utoipa::path(
    post,
    path = "/group",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = CreateGroupRequest,
    responses((status = 200, description = "Created group", body = inline(ApiResponse<GroupInfoResult>)))
)]
pub async fn create_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupDeviceQuery>,
    AppJson(req): AppJson<CreateGroupRequest>,
) -> ApiResult<GroupInfoResult> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    if req.title.trim().is_empty() {
        return Err(ApiErrorResponse(AppError::InvalidRequest(
            "group title must not be empty".to_string(),
        )));
    }
    let participants: Vec<String> = req
        .participants
        .iter()
        .map(|p| normalize_jid(p))
        .collect::<Result<Vec<_>, _>>()?;
    let created = client.create_group(req.title.trim(), participants).await?;
    Ok(ApiJson::ok("group created", created))
}

#[utoipa::path(
    get,
    path = "/group/participants",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupPaginatedQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Paginated group participants", body = inline(ApiResponse<Paginated<GroupParticipant>>)))
)]
pub async fn group_participants(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupPaginatedQuery>,
) -> ApiResult<Paginated<GroupParticipant>> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let gjid = normalize_group_jid(&query.group_id)?;
    let info = client.group_info(&gjid).await?;
    let (limit, offset) = PaginationQuery {
        limit: query.limit,
        offset: query.offset,
    }
    .normalized(100, 500);
    let total = info.participants.len() as i64;
    let start = (offset as usize).min(info.participants.len());
    let data = info
        .participants
        .into_iter()
        .skip(start)
        .take(limit as usize)
        .collect();
    Ok(ApiJson::ok(
        "group participants listed",
        Paginated::new(data, limit, offset, total),
    ))
}

#[utoipa::path(
    get,
    path = "/group/participants/export",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupIdQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "CSV export of group participants", content_type = "text/csv"))
)]
pub async fn export_group_participants(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupIdQuery>,
) -> Result<Response, ApiErrorResponse> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let gjid = normalize_group_jid(&query.group_id)?;
    let info = client.group_info(&gjid).await?;

    let mut wtr = csv::Writer::from_writer(Vec::new());
    wtr.write_record(["jid", "is_admin", "is_super_admin", "display_name"])
        .map_err(|e| AppError::Internal(format!("csv write error: {e}")))?;

    for p in info.participants {
        wtr.write_record([
            sanitize_csv_cell(&p.jid),
            p.is_admin.to_string(),
            p.is_super_admin.to_string(),
            sanitize_csv_cell(p.display_name.as_deref().unwrap_or("")),
        ])
        .map_err(|e| AppError::Internal(format!("csv write error: {e}")))?;
    }

    let bytes = wtr
        .into_inner()
        .map_err(|e| AppError::Internal(format!("csv flush error: {e}")))?;

    let safe_id: String = gjid
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let mut resp = (StatusCode::OK, bytes).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    if let Ok(cd) = HeaderValue::from_str(&format!(
        "attachment; filename=\"{safe_id}-participants.csv\""
    )) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
    }
    Ok(resp)
}

async fn mutate_participants(
    state: AppState,
    headers: HeaderMap,
    query: GroupDeviceQuery,
    req: GroupParticipantsRequest,
    action: ParticipantAction,
) -> ApiResult<Vec<ParticipantActionOutcome>> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let gjid = normalize_group_jid(&req.group_id)?;
    let participants: Vec<String> = req
        .participants
        .iter()
        .map(|p| normalize_jid(p))
        .collect::<Result<Vec<_>, _>>()?;
    if participants.is_empty() {
        return Err(ApiErrorResponse(AppError::InvalidRequest(
            "participants must not be empty".to_string(),
        )));
    }
    let out = client
        .update_group_participants(&gjid, participants, action)
        .await?;
    Ok(ApiJson::ok("group participants updated", out))
}

#[utoipa::path(
    post,
    path = "/group/participants",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = GroupParticipantsRequest,
    responses((status = 200, description = "Added participants", body = inline(ApiResponse<Vec<ParticipantActionOutcome>>)))
)]
pub async fn add_group_participants(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupDeviceQuery>,
    AppJson(req): AppJson<GroupParticipantsRequest>,
) -> ApiResult<Vec<ParticipantActionOutcome>> {
    mutate_participants(state, headers, query, req, ParticipantAction::Add).await
}

#[utoipa::path(
    post,
    path = "/group/participants/remove",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = GroupParticipantsRequest,
    responses((status = 200, description = "Removed participants", body = inline(ApiResponse<Vec<ParticipantActionOutcome>>)))
)]
pub async fn remove_group_participants(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupDeviceQuery>,
    AppJson(req): AppJson<GroupParticipantsRequest>,
) -> ApiResult<Vec<ParticipantActionOutcome>> {
    mutate_participants(state, headers, query, req, ParticipantAction::Remove).await
}

#[utoipa::path(
    post,
    path = "/group/participants/promote",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = GroupParticipantsRequest,
    responses((status = 200, description = "Promoted participants", body = inline(ApiResponse<Vec<ParticipantActionOutcome>>)))
)]
pub async fn promote_group_participants(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupDeviceQuery>,
    AppJson(req): AppJson<GroupParticipantsRequest>,
) -> ApiResult<Vec<ParticipantActionOutcome>> {
    mutate_participants(state, headers, query, req, ParticipantAction::Promote).await
}

#[utoipa::path(
    post,
    path = "/group/participants/demote",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = GroupParticipantsRequest,
    responses((status = 200, description = "Demoted participants", body = inline(ApiResponse<Vec<ParticipantActionOutcome>>)))
)]
pub async fn demote_group_participants(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupDeviceQuery>,
    AppJson(req): AppJson<GroupParticipantsRequest>,
) -> ApiResult<Vec<ParticipantActionOutcome>> {
    mutate_participants(state, headers, query, req, ParticipantAction::Demote).await
}

#[utoipa::path(
    post,
    path = "/group/join-with-link",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = GroupJoinLinkRequest,
    responses((status = 200, description = "Joined group", body = inline(ApiResponse<GroupJoinResponse>)))
)]
pub async fn join_group_with_link(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupDeviceQuery>,
    AppJson(req): AppJson<GroupJoinLinkRequest>,
) -> ApiResult<GroupJoinResponse> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let group_id = client.join_group_with_link(&req.link).await?;
    Ok(ApiJson::ok("joined group", GroupJoinResponse { group_id }))
}

#[utoipa::path(
    get,
    path = "/group/info-from-link",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupLinkQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Group info from invite link", body = inline(ApiResponse<GroupInfoResult>)))
)]
pub async fn group_info_from_link(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupLinkQuery>,
) -> ApiResult<GroupInfoResult> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let info = client.group_info_from_link(&query.link).await?;
    Ok(ApiJson::ok("group info from link fetched", info))
}

#[utoipa::path(
    get,
    path = "/group/participant-requests",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupPaginatedQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Pending group join requests", body = inline(ApiResponse<Paginated<JoinRequestEntry>>)))
)]
pub async fn group_participant_requests(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupPaginatedQuery>,
) -> ApiResult<Paginated<JoinRequestEntry>> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let gjid = normalize_group_jid(&query.group_id)?;
    let list = client.group_participant_requests(&gjid).await?;
    let (limit, offset) = PaginationQuery {
        limit: query.limit,
        offset: query.offset,
    }
    .normalized(50, 200);
    let total = list.len() as i64;
    let start = (offset as usize).min(list.len());
    let data = list.into_iter().skip(start).take(limit as usize).collect();
    Ok(ApiJson::ok(
        "group participant requests listed",
        Paginated::new(data, limit, offset, total),
    ))
}

#[utoipa::path(
    post,
    path = "/group/participant-requests/approve",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = GroupParticipantsRequest,
    responses((status = 200, description = "Approved join requests", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn approve_group_requests(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupDeviceQuery>,
    AppJson(req): AppJson<GroupParticipantsRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let gjid = normalize_group_jid(&req.group_id)?;
    let participants: Vec<String> = req
        .participants
        .iter()
        .map(|p| normalize_jid(p))
        .collect::<Result<Vec<_>, _>>()?;
    client
        .resolve_group_requests(&gjid, participants, true)
        .await?;
    Ok(ApiJson::empty("join requests approved"))
}

#[utoipa::path(
    post,
    path = "/group/participant-requests/reject",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = GroupParticipantsRequest,
    responses((status = 200, description = "Rejected join requests", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn reject_group_requests(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupDeviceQuery>,
    AppJson(req): AppJson<GroupParticipantsRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let gjid = normalize_group_jid(&req.group_id)?;
    let participants: Vec<String> = req
        .participants
        .iter()
        .map(|p| normalize_jid(p))
        .collect::<Result<Vec<_>, _>>()?;
    client
        .resolve_group_requests(&gjid, participants, false)
        .await?;
    Ok(ApiJson::empty("join requests rejected"))
}

#[utoipa::path(
    post,
    path = "/group/leave",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = GroupIdRequest,
    responses((status = 200, description = "Left group", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn leave_group(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupDeviceQuery>,
    AppJson(req): AppJson<GroupIdRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let gjid = normalize_group_jid(&req.group_id)?;
    client.leave_group(&gjid).await?;
    Ok(ApiJson::empty("left group"))
}

#[utoipa::path(
    post,
    path = "/group/photo",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body(content = GroupPhotoMultipartSchema, content_type = "multipart/form-data"),
    responses((status = 200, description = "Group photo updated", body = inline(ApiResponse<GroupPhotoResponse>)))
)]
pub async fn set_group_photo(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupDeviceQuery>,
    mut multipart: Multipart,
) -> ApiResult<GroupPhotoResponse> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let mut group_id = String::new();
    let mut photo_bytes: Option<Bytes> = None;

    while let Some(field) = multipart.next_field().await? {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "group_id" => group_id = field.text().await?,
            "photo" | "image" => {
                let bytes = field.bytes().await?;
                if bytes.len() > state.config.max_file_size {
                    return Err(ApiErrorResponse(AppError::PayloadTooLarge(format!(
                        "photo exceeds max_file_size ({} bytes)",
                        state.config.max_file_size
                    ))));
                }
                if !bytes.is_empty() {
                    photo_bytes = Some(bytes);
                }
            }
            _ => {}
        }
    }

    let gjid = normalize_group_jid(&group_id)?;
    let picture_id = client.set_group_photo(&gjid, photo_bytes).await?;
    Ok(ApiJson::ok(
        "group photo updated",
        GroupPhotoResponse {
            group_id: gjid,
            picture_id,
        },
    ))
}

#[utoipa::path(
    post,
    path = "/group/name",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = GroupNameRequest,
    responses((status = 200, description = "Group name updated", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn set_group_name(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupDeviceQuery>,
    AppJson(req): AppJson<GroupNameRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let gjid = normalize_group_jid(&req.group_id)?;
    client.set_group_name(&gjid, req.name.trim()).await?;
    Ok(ApiJson::empty("group name updated"))
}

#[utoipa::path(
    post,
    path = "/group/topic",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = GroupTopicRequest,
    responses((status = 200, description = "Group topic updated", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn set_group_topic(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupDeviceQuery>,
    AppJson(req): AppJson<GroupTopicRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let gjid = normalize_group_jid(&req.group_id)?;
    client.set_group_topic(&gjid, &req.topic).await?;
    Ok(ApiJson::empty("group topic updated"))
}

#[utoipa::path(
    post,
    path = "/group/locked",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = GroupLockedRequest,
    responses((status = 200, description = "Group locked mode updated", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn set_group_locked(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupDeviceQuery>,
    AppJson(req): AppJson<GroupLockedRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let gjid = normalize_group_jid(&req.group_id)?;
    client.set_group_locked(&gjid, req.locked).await?;
    Ok(ApiJson::empty("group locked setting updated"))
}

#[utoipa::path(
    post,
    path = "/group/announce",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = GroupAnnounceRequest,
    responses((status = 200, description = "Group announce mode updated", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn set_group_announce(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupDeviceQuery>,
    AppJson(req): AppJson<GroupAnnounceRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let gjid = normalize_group_jid(&req.group_id)?;
    client.set_group_announce(&gjid, req.announce).await?;
    Ok(ApiJson::empty("group announce setting updated"))
}

#[utoipa::path(
    get,
    path = "/group/invite-link",
    tag = "Group",
    security(("basic_auth" = [])),
    params(
        GroupInviteLinkQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Group invite link", body = inline(ApiResponse<GroupInviteLinkResponse>)))
)]
pub async fn group_invite_link(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<GroupInviteLinkQuery>,
) -> ApiResult<GroupInviteLinkResponse> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let gjid = normalize_group_jid(&query.group_id)?;
    let link = client
        .group_invite_link(&gjid, query.reset.unwrap_or(false))
        .await?;
    Ok(ApiJson::ok(
        "group invite link fetched",
        GroupInviteLinkResponse {
            group_id: gjid,
            invite_link: link.clone(),
            link,
        },
    ))
}
