use axum::extract::{Multipart, Query, State};
use axum::http::HeaderMap;
use bytes::Bytes;
use rust_wa_core::domain::{
    ApiResponse, AvatarResult, BusinessProfileResult, ContactEntry, GroupInfoResult,
    NewsletterInfoResult, Paginated, PaginationQuery, PhoneCheckResult, PrivacySettingsResult,
    UserInfoResult, normalize_jid,
};
use rust_wa_core::error::AppError;
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};

use crate::api::middleware::resolve_device;
use crate::api::response::{ApiErrorResponse, ApiJson, ApiResult, AppJson};
use crate::state::AppState;

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct UserPhoneQuery {
    pub device_id: Option<String>,
    pub phone: String,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct UserAvatarQuery {
    pub device_id: Option<String>,
    pub phone: String,
    pub is_preview: Option<bool>,
    pub is_community: Option<bool>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct UserDeviceQuery {
    pub device_id: Option<String>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct UserMyGroupsQuery {
    pub device_id: Option<String>,
    pub search: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub participants: Option<bool>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct UserSearchPaginatedQuery {
    pub device_id: Option<String>,
    pub search: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct UserPaginatedQuery {
    pub device_id: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct PushNameRequest {
    pub push_name: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UserTargetPhoneRequest {
    pub phone: String,
}

#[derive(Debug, ToSchema)]
#[allow(dead_code)]
pub struct SetAvatarMultipartSchema {
    #[schema(value_type = Option<String>, format = Binary)]
    pub avatar: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub image: Option<String>,
}

fn paginate_slice<T>(items: Vec<T>, limit: Option<i64>, offset: Option<i64>) -> Paginated<T> {
    let (lim, off) = PaginationQuery { limit, offset }.normalized(50, 500);
    let total = items.len() as i64;
    let start = (off as usize).min(items.len());
    let data = items.into_iter().skip(start).take(lim as usize).collect();
    Paginated::new(data, lim, off, total)
}

#[utoipa::path(
    get,
    path = "/user/info",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserPhoneQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "User profile info", body = inline(ApiResponse<UserInfoResult>)))
)]
pub async fn user_info(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserPhoneQuery>,
) -> ApiResult<UserInfoResult> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let jid = normalize_jid(&query.phone)?;
    let info = client.user_info(&jid).await?;
    Ok(ApiJson::ok("user info fetched", info))
}

#[utoipa::path(
    get,
    path = "/user/avatar",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserAvatarQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "User avatar info", body = inline(ApiResponse<AvatarResult>)))
)]
pub async fn user_avatar(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserAvatarQuery>,
) -> ApiResult<AvatarResult> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let jid = normalize_jid(&query.phone)?;
    let avatar = client
        .user_avatar(
            &jid,
            query.is_preview.unwrap_or(false),
            query.is_community.unwrap_or(false),
        )
        .await?;
    Ok(ApiJson::ok("user avatar fetched", avatar))
}

#[utoipa::path(
    post,
    path = "/user/avatar",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body(content = SetAvatarMultipartSchema, content_type = "multipart/form-data"),
    responses((status = 200, description = "Avatar updated", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn set_avatar(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserDeviceQuery>,
    mut multipart: Multipart,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let mut avatar_bytes: Option<Bytes> = None;

    while let Some(field) = multipart.next_field().await? {
        let name = field.name().unwrap_or("");
        if name == "avatar" || name == "image" {
            let bytes = field.bytes().await?;
            if bytes.len() > state.config.max_file_size {
                return Err(ApiErrorResponse(AppError::PayloadTooLarge(format!(
                    "avatar exceeds max_file_size ({} bytes)",
                    state.config.max_file_size
                ))));
            }
            if !bytes.is_empty() {
                avatar_bytes = Some(bytes);
            }
        }
    }

    let bytes = avatar_bytes
        .ok_or_else(|| AppError::InvalidRequest("multipart field 'avatar' is required".to_string()))?;
    client.set_avatar(bytes).await?;
    Ok(ApiJson::empty("avatar updated"))
}

#[utoipa::path(
    post,
    path = "/user/pushname",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = PushNameRequest,
    responses((status = 200, description = "Push name updated", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn set_push_name(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserDeviceQuery>,
    AppJson(req): AppJson<PushNameRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    if req.push_name.trim().is_empty() {
        return Err(ApiErrorResponse(AppError::InvalidRequest(
            "push_name must not be empty".to_string(),
        )));
    }
    client.set_push_name(req.push_name.trim()).await?;
    Ok(ApiJson::empty("push name updated"))
}

#[utoipa::path(
    get,
    path = "/user/my/privacy",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Account privacy settings", body = inline(ApiResponse<PrivacySettingsResult>)))
)]
pub async fn my_privacy(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserDeviceQuery>,
) -> ApiResult<PrivacySettingsResult> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let privacy = client.privacy_settings().await?;
    Ok(ApiJson::ok("privacy settings fetched", privacy))
}

#[utoipa::path(
    get,
    path = "/user/my/groups",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserMyGroupsQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Joined groups", body = inline(ApiResponse<Paginated<GroupInfoResult>>)))
)]
pub async fn my_groups(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserMyGroupsQuery>,
) -> ApiResult<Paginated<GroupInfoResult>> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let mut groups = client
        .list_joined_groups(query.participants.unwrap_or(false))
        .await?;
    if let Some(search) = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let needle = search.to_ascii_lowercase();
        groups.retain(|g| {
            g.name.to_ascii_lowercase().contains(&needle)
                || g.jid.to_ascii_lowercase().contains(&needle)
        });
    }
    let page = paginate_slice(groups, query.limit, query.offset);
    Ok(ApiJson::ok("joined groups listed", page))
}

#[utoipa::path(
    get,
    path = "/user/my/newsletters",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserPaginatedQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Followed newsletters", body = inline(ApiResponse<Paginated<NewsletterInfoResult>>)))
)]
pub async fn my_newsletters(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserPaginatedQuery>,
) -> ApiResult<Paginated<NewsletterInfoResult>> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let list = client.list_newsletters().await?;
    let page = paginate_slice(list, query.limit, query.offset);
    Ok(ApiJson::ok("newsletters listed", page))
}

#[utoipa::path(
    get,
    path = "/user/my/contacts",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserPaginatedQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Contacts list", body = inline(ApiResponse<Paginated<ContactEntry>>)))
)]
pub async fn my_contacts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserPaginatedQuery>,
) -> ApiResult<Paginated<ContactEntry>> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let contacts = client.list_contacts().await?;
    let page = paginate_slice(contacts, query.limit, query.offset);
    Ok(ApiJson::ok("contacts listed", page))
}

#[utoipa::path(
    get,
    path = "/user/my/contacts/detailed",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserSearchPaginatedQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Filtered detailed contacts", body = inline(ApiResponse<Paginated<ContactEntry>>)))
)]
pub async fn my_contacts_detailed(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserSearchPaginatedQuery>,
) -> ApiResult<Paginated<ContactEntry>> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let mut contacts = client.list_contacts().await?;
    if let Some(search) = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let needle = search.to_ascii_lowercase();
        contacts.retain(|c| {
            c.jid.to_ascii_lowercase().contains(&needle)
                || c.name
                    .as_deref()
                    .is_some_and(|n| n.to_ascii_lowercase().contains(&needle))
                || c.push_name
                    .as_deref()
                    .is_some_and(|n| n.to_ascii_lowercase().contains(&needle))
                || c.phone
                    .as_deref()
                    .is_some_and(|p| p.to_ascii_lowercase().contains(&needle))
        });
    }
    let page = paginate_slice(contacts, query.limit, query.offset);
    Ok(ApiJson::ok("detailed contacts listed", page))
}

#[utoipa::path(
    get,
    path = "/user/my/blocklist",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserPaginatedQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Blocked JIDs", body = inline(ApiResponse<Paginated<String>>)))
)]
pub async fn my_blocklist(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserPaginatedQuery>,
) -> ApiResult<Paginated<String>> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let list = client.list_blocklist().await?;
    let page = paginate_slice(list, query.limit, query.offset);
    Ok(ApiJson::ok("blocklist fetched", page))
}

#[utoipa::path(
    post,
    path = "/user/block",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = UserTargetPhoneRequest,
    responses((status = 200, description = "User blocked", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn block_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserDeviceQuery>,
    AppJson(req): AppJson<UserTargetPhoneRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let jid = normalize_jid(&req.phone)?;
    client.set_block(&jid, true).await?;
    Ok(ApiJson::empty("user blocked"))
}

#[utoipa::path(
    post,
    path = "/user/unblock",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = UserTargetPhoneRequest,
    responses((status = 200, description = "User unblocked", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn unblock_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserDeviceQuery>,
    AppJson(req): AppJson<UserTargetPhoneRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let jid = normalize_jid(&req.phone)?;
    client.set_block(&jid, false).await?;
    Ok(ApiJson::empty("user unblocked"))
}

#[utoipa::path(
    get,
    path = "/user/check",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserPhoneQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Check if phone numbers are on WhatsApp", body = inline(ApiResponse<Vec<PhoneCheckResult>>)))
)]
pub async fn check_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserPhoneQuery>,
) -> ApiResult<Vec<PhoneCheckResult>> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let phones: Vec<String> = query
        .phone
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect();
    if phones.is_empty() {
        return Err(ApiErrorResponse(AppError::InvalidRequest(
            "phone query parameter must contain at least one phone number".to_string(),
        )));
    }
    let res = client.check_phones(phones).await?;
    Ok(ApiJson::ok("phone check complete", res))
}

#[utoipa::path(
    get,
    path = "/user/business-profile",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserPhoneQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Business profile info", body = inline(ApiResponse<BusinessProfileResult>)))
)]
pub async fn business_profile(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserPhoneQuery>,
) -> ApiResult<BusinessProfileResult> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let jid = normalize_jid(&query.phone)?;
    let profile = client.business_profile(&jid).await?;
    Ok(ApiJson::ok("business profile fetched", profile))
}

#[utoipa::path(
    post,
    path = "/user/presence/subscribe",
    tag = "User",
    security(("basic_auth" = [])),
    params(
        UserDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = UserTargetPhoneRequest,
    responses((status = 200, description = "Subscribed to presence", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn subscribe_presence(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<UserDeviceQuery>,
    AppJson(req): AppJson<UserTargetPhoneRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let jid = normalize_jid(&req.phone)?;
    client.subscribe_presence(&jid).await?;
    Ok(ApiJson::empty("presence subscription added"))
}
