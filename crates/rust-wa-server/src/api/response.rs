use axum::Json;
use axum::extract::multipart::MultipartError;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, OptionalFromRequest, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use rust_wa_core::domain::ApiResponse;
use rust_wa_core::error::{AppError, ErrorResponseBody};
use serde::Serialize;
use serde::de::DeserializeOwned;

pub type ApiResult<T> = Result<ApiJson<T>, ApiErrorResponse>;

pub struct AppJson<T>(pub T);

fn map_json_rejection(rej: JsonRejection) -> ApiErrorResponse {
    match rej {
        JsonRejection::BytesRejection(b) if b.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            ApiErrorResponse(AppError::PayloadTooLarge(b.body_text()))
        }
        other => ApiErrorResponse(AppError::InvalidRequest(other.body_text())),
    }
}

impl<S, T> FromRequest<S> for AppJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = ApiErrorResponse;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match <Json<T> as FromRequest<S>>::from_request(req, state).await {
            Ok(Json(val)) => Ok(Self(val)),
            Err(rej) => Err(map_json_rejection(rej)),
        }
    }
}

impl<S, T> OptionalFromRequest<S> for AppJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned,
{
    type Rejection = ApiErrorResponse;

    async fn from_request(req: Request, state: &S) -> Result<Option<Self>, Self::Rejection> {
        match <Json<T> as OptionalFromRequest<S>>::from_request(req, state).await {
            Ok(Some(Json(val))) => Ok(Some(Self(val))),
            Ok(None) => Ok(None),
            Err(rej) => Err(map_json_rejection(rej)),
        }
    }
}

pub struct ApiJson<T>(pub ApiResponse<T>);

impl<T: Serialize> ApiJson<T> {
    pub fn ok(message: impl Into<String>, results: T) -> Self {
        Self(ApiResponse::ok(message, results))
    }
}

impl ApiJson<serde_json::Value> {
    pub fn empty(message: impl Into<String>) -> Self {
        Self(ApiResponse::ok(message, serde_json::json!({})))
    }
}

impl<T: Serialize> IntoResponse for ApiJson<T> {
    fn into_response(self) -> Response {
        (StatusCode::OK, Json(self.0)).into_response()
    }
}

#[derive(Debug)]
pub struct ApiErrorResponse(pub AppError);

impl From<AppError> for ApiErrorResponse {
    fn from(err: AppError) -> Self {
        Self(err)
    }
}

impl From<sqlx::Error> for ApiErrorResponse {
    fn from(err: sqlx::Error) -> Self {
        Self(AppError::from(err))
    }
}

impl From<serde_json::Error> for ApiErrorResponse {
    fn from(err: serde_json::Error) -> Self {
        Self(AppError::from(err))
    }
}

impl From<MultipartError> for ApiErrorResponse {
    fn from(err: MultipartError) -> Self {
        if err.status() == StatusCode::PAYLOAD_TOO_LARGE {
            Self(AppError::PayloadTooLarge(err.body_text()))
        } else {
            Self(AppError::InvalidRequest(format!("multipart error: {}", err.body_text())))
        }
    }
}

impl IntoResponse for ApiErrorResponse {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.0.status_code_u16())
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let body: ErrorResponseBody = self.0.to_error_response();
        (status, Json(body)).into_response()
    }
}
