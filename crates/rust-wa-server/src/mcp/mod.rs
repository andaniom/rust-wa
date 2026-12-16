pub mod schemas;
pub mod tools;

use std::sync::Arc;

use rmcp::ServiceExt;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};

use crate::state::AppState;
pub use tools::WhatsAppMcpServer;

pub fn create_mcp_http_service(
    state: AppState,
) -> StreamableHttpService<WhatsAppMcpServer, LocalSessionManager> {
    let mut cfg = StreamableHttpServerConfig::default();
    if !state.config.is_loopback_host() {
        cfg = cfg.disable_allowed_hosts();
    }

    StreamableHttpService::new(
        move || Ok(WhatsAppMcpServer::new(state.clone())),
        Arc::new(LocalSessionManager::default()),
        cfg,
    )
}

pub async fn run_mcp_stdio(state: AppState) -> anyhow::Result<()> {
    let server = WhatsAppMcpServer::new(state);
    let running = server.serve(rmcp::transport::stdio()).await?;
    let _ = running.waiting().await?;
    Ok(())
}
