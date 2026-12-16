pub mod middleware;
pub mod openapi;
pub mod response;
pub mod routes;

use axum::Router;
use axum::http::{HeaderName, header};
use axum::middleware as axum_mw;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

use crate::api::middleware::{basic_auth_middleware, metrics_middleware};
use crate::api::openapi::ApiDoc;
use crate::mcp::create_mcp_http_service;
use crate::state::AppState;
use crate::ui_embed::serve_spa_or_asset;

pub fn build_router(state: AppState) -> Router {
    let cors = CorsLayer::permissive().expose_headers([
        HeaderName::from_static("x-device-id"),
        HeaderName::from_static("idempotency-key"),
        header::AUTHORIZATION,
        header::CONTENT_TYPE,
    ]);

    let swagger = SwaggerUi::new("/swagger-ui").url("/openapi.json", ApiDoc::openapi());
    let mcp_service = create_mcp_http_service(state.clone());

    Router::new()
        .merge(routes::api_routes(&state))
        .merge(swagger)
        .nest_service("/mcp", mcp_service)
        .fallback(serve_spa_or_asset)
        .with_state(state.clone())
        .layer(axum_mw::from_fn_with_state(
            state.clone(),
            basic_auth_middleware,
        ))
        .layer(axum_mw::from_fn_with_state(state, metrics_middleware))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
}
