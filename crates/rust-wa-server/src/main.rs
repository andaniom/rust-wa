use std::sync::Arc;

use rust_wa_core::config::Config;
use rust_wa_core::db::pool::create_pool;
use rust_wa_whatsapp::{DeviceManager, WhatsAppRustBackend};
use rust_wa_workers::{BlastWorker, IdempotencyPruner, ScheduleWorker, WebhookDispatcher, WsHub};
use rust_wa_server::{AppState, build_router, run_mcp_stdio};
use tokio::net::TcpListener;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = Arc::new(Config::from_env_and_cli());

    let env_filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(config.rust_log.as_str()));
    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_writer(std::io::stderr)
        .init();

    if let Err(err) = config.validate_startup_auth() {
        error!(error = %err, "startup security policy check failed");
        return Err(err.into());
    }

    let db_target = config.effective_database_target();
    let pool = create_pool(&db_target).await?;

    let backend = Arc::new(WhatsAppRustBackend::with_options(
        Some(pool.clone()),
        config.max_file_size,
        config.allow_private_urls,
    ));
    let device_manager = DeviceManager::new(pool.clone(), Arc::clone(&config), backend);
    device_manager.boot().await?;

    let ws_hub = WsHub::new();
    let webhook_dispatcher = WebhookDispatcher::new(pool.clone(), Arc::clone(&config));
    let blast_worker = BlastWorker::new(pool.clone(), Arc::clone(&config), device_manager.clone());
    let schedule_worker =
        ScheduleWorker::new(pool.clone(), Arc::clone(&config), device_manager.clone());
    let idempotency_pruner = IdempotencyPruner::new(pool.clone());

    if let Err(err) = blast_worker.recover_on_startup().await {
        warn!(error = %err, "blast startup recovery failed");
    }
    if let Err(err) = schedule_worker.recover_on_startup().await {
        warn!(error = %err, "schedule startup recovery failed");
    }

    let state = AppState::new(
        Arc::clone(&config),
        pool,
        device_manager.clone(),
        ws_hub.clone(),
        webhook_dispatcher.clone(),
        blast_worker.clone(),
        schedule_worker.clone(),
    );

    if config.mcp_stdio {
        info!("starting rust-wa in MCP stdio mode");
        let res = run_mcp_stdio(state).await;
        device_manager.shutdown_all().await;
        return res;
    }

    let (ws_handle, ws_stop) = ws_hub.spawn(device_manager.subscribe_events());
    let (wh_handle, wh_stop) = webhook_dispatcher.spawn(device_manager.subscribe_events());
    let (blast_handle, blast_stop) = blast_worker.spawn();
    let (sched_handle, sched_stop) = schedule_worker.spawn();
    let (prune_handle, prune_stop) = idempotency_pruner.spawn();

    let bind_addr = format!("{}:{}", config.host, config.port);
    let listener = TcpListener::bind(&bind_addr).await?;
    info!(addr = %bind_addr, "rust-wa server listening");

    let app = build_router(state);
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    info!("shutdown signal received; stopping workers and device sessions");
    let _ = ws_stop.send(true);
    let _ = wh_stop.send(true);
    let _ = blast_stop.send(true);
    let _ = sched_stop.send(true);
    let _ = prune_stop.send(true);

    let _ = ws_handle.await;
    let _ = wh_handle.await;
    let _ = blast_handle.await;
    let _ = sched_handle.await;
    let _ = prune_handle.await;

    device_manager.shutdown_all().await;
    info!("rust-wa shutdown complete");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
