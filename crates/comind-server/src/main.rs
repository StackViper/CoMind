use anyhow::Context;
use comind_server::{AppState, Config, db, serve};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let json_logs = std::env::var("LOG_FORMAT").is_ok_and(|v| v == "json");
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,tower_http=info,sqlx=warn"));
    if json_logs {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .json()
            .init();
    } else {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    }

    let config = Config::from_env()?;
    let pool = db::connect(&config)
        .await
        .context("connecting to DATABASE_URL")?;

    if std::env::args().nth(1).as_deref() == Some("migrate") {
        let applied = db::migrate(&pool).await?;
        println!("applied migrations: {applied:?}");
        return Ok(());
    }
    if config.run_migrations {
        let applied = db::migrate(&pool).await.context("running migrations")?;
        if !applied.is_empty() {
            tracing::info!(?applied, "applied migrations");
        }
    }

    let addr = format!("{}:{}", config.host, config.port);
    let listener = TcpListener::bind(&addr)
        .await
        .with_context(|| format!("binding {addr}"))?;
    tracing::info!(%addr, public_url = %config.public_url, "CoMind server listening");
    if config.team_creation_token.is_none() {
        tracing::warn!(
            "TEAM_CREATION_TOKEN is not set: anyone who can reach this server can create a team"
        );
    }
    serve(listener, AppState::new(pool, config), shutdown_signal()).await?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = terminate => {} }
    tracing::info!("shutting down");
}
