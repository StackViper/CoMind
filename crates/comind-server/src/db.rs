//! Connection pool, migrations and per-request authorization context.

use std::time::Duration;

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::config::Config;

pub type Tx = Transaction<'static, Postgres>;

/// Embedded migrations, applied in order. Tracked in `comind.schema_migrations`
/// (not `public`, so nothing leaks through the Supabase Data API).
const MIGRATIONS: &[(&str, &str)] = &[
    (
        "0001_init",
        include_str!("../../../migrations/0001_init.sql"),
    ),
    (
        "0002_member_removal",
        include_str!("../../../migrations/0002_member_removal.sql"),
    ),
    (
        "0003_agent_requests",
        include_str!("../../../migrations/0003_agent_requests.sql"),
    ),
];

pub async fn connect(cfg: &Config) -> anyhow::Result<PgPool> {
    let mut opts: PgConnectOptions = cfg.database_url.parse()?;
    if !cfg.statement_cache {
        opts = opts.statement_cache_capacity(0);
    }
    let pool = PgPoolOptions::new()
        .max_connections(cfg.db_max_connections)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(opts)
        .await?;
    Ok(pool)
}

/// Applies pending migrations under an advisory lock so concurrent instances don't race.
pub async fn migrate(pool: &PgPool) -> anyhow::Result<Vec<&'static str>> {
    let mut conn = pool.acquire().await?;
    sqlx::query("select pg_advisory_lock(7234001)")
        .execute(&mut *conn)
        .await?;
    let result = async {
        sqlx::raw_sql(
            "create schema if not exists comind;
             create table if not exists comind.schema_migrations (
               version text primary key,
               applied_at timestamptz not null default now()
             );",
        )
        .execute(&mut *conn)
        .await?;
        let mut applied = Vec::new();
        for (version, sql) in MIGRATIONS {
            let done: Option<(String,)> =
                sqlx::query_as("select version from comind.schema_migrations where version = $1")
                    .bind(*version)
                    .fetch_optional(&mut *conn)
                    .await?;
            if done.is_some() {
                continue;
            }
            let mut tx = sqlx::Connection::begin(&mut *conn).await?;
            sqlx::raw_sql(*sql).execute(&mut *tx).await?;
            sqlx::query("insert into comind.schema_migrations (version) values ($1)")
                .bind(*version)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            applied.push(*version);
        }
        anyhow::Ok(applied)
    }
    .await;
    sqlx::query("select pg_advisory_unlock(7234001)")
        .execute(&mut *conn)
        .await?;
    result
}

/// Opens a transaction that runs as `comind_app` on behalf of `user_id`, so
/// every statement inside it is subject to row-level security.
/// Dropping the transaction without committing rolls back and resets the role.
pub async fn user_tx(pool: &PgPool, user_id: Uuid) -> Result<Tx, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("select set_config('comind.user_id', $1, true)")
        .bind(user_id.to_string())
        .execute(&mut *tx)
        .await?;
    sqlx::query("set local role comind_app")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// A system transaction (table owner, bypasses RLS). Only for token lookup,
/// team bootstrap and invite redemption, where no user identity exists yet.
pub async fn system_tx(pool: &PgPool) -> Result<Tx, sqlx::Error> {
    pool.begin().await
}
