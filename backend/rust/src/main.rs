use std::net::SocketAddr;

use rust_backend::build_router;
use rust_backend::config::Config;
use rust_backend::db;
use rust_backend::state::AppState;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "rust_backend=info,tower_http=info".into()),
        )
        .init();

    let config = Config::from_env();
    let port = config.port;
    let upload_dir = config.upload_dir.clone();

    let pool = match db::connect(&config.database_url).await {
        Ok(pool) => pool,
        Err(error) => {
            eprintln!("Failed to connect to database: {error}");
            std::process::exit(1);
        }
    };

    if let Err(error) = db::init_schema(&pool).await {
        eprintln!("Failed to initialize database schema: {error}");
        std::process::exit(1);
    }

    if let Err(error) = db::seed::seed(&pool).await {
        eprintln!("Failed to seed database: {error}");
        std::process::exit(1);
    }

    if let Err(error) = tokio::fs::create_dir_all(&upload_dir).await {
        tracing::warn!(%error, dir = %upload_dir.display(), "Could not create upload directory");
    }

    let state = AppState::new(pool, config);
    let app = build_router(state);

    let address = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = match tokio::net::TcpListener::bind(address).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("Failed to bind {address}: {error}");
            std::process::exit(1);
        }
    };

    tracing::info!("Rust backend listening on http://localhost:{port}");
    if let Err(error) = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    {
        eprintln!("Server error: {error}");
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(%error, "Failed to listen for Ctrl+C");
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => tracing::error!(%error, "Failed to listen for SIGTERM"),
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }

    tracing::info!("Shutdown signal received, stopping server");
}
