pub mod api;
pub mod mcp;
pub mod state;
pub mod ui_embed;

pub use api::build_router;
pub use api::openapi::ApiDoc;
pub use mcp::{WhatsAppMcpServer, create_mcp_http_service, run_mcp_stdio};
pub use state::{AppMetricsCounters, AppState};
