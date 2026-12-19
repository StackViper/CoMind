//! Database-level isolation: these tests bypass the service layer and issue raw
//! SQL as `comind_app`, proving RLS policies and column grants hold on their own.

mod common;

use comind_server::db::user_tx;
use comind_server::services::context;
use sqlx::PgPool;
use uuid::Uuid;

async fn count(pool: &PgPool, user: Uuid, sql: &'static str) -> i64 {
    let mut tx = user_tx(pool, user).await.unwrap();
    let (n,): (i64,) = sqlx::query_as(sql).fetch_one(&mut *tx).await.unwrap();
    n
}

#[sqlx::test(migrations = false)]
async fn outsiders_and_non_members_cannot_see_or_write_context(pool: PgPool) {
    let state = common::state(pool.clone()).await;
    let (alice, code) = common::create_team(&state, "Acme", "Alice", "api").await;
    let bob = common::join(&state, &code, "Bob").await;
    let (mallory, _) = common::create_team(&state, "Evil Corp", "Mallory", "api").await;
    let carol_code = common::team_only_invite(&state, &alice.principal).await;
    let carol = common::join(&state, &carol_code, "Carol").await; // in team Acme, not in project api

    context::share(
        &state,
        &alice.principal,
        common::share_input("acme/api", common::jwt_draft()),
    )
    .await
    .unwrap();

    let entries = "select count(*)::bigint from comind.context_entries";
    assert_eq!(count(&pool, alice.principal.user_id, entries).await, 1);
    assert_eq!(count(&pool, bob.principal.user_id, entries).await, 1);
    assert_eq!(
        count(&pool, mallory.principal.user_id, entries).await,
        0,
        "other team must see nothing"
    );
    assert_eq!(
        count(&pool, carol.principal.user_id, entries).await,
        0,
        "team member outside the project must see nothing"
    );

    // Team visibility.
    assert_eq!(
        count(
            &pool,
            mallory.principal.user_id,
            "select count(*)::bigint from comind.teams"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            mallory.principal.user_id,
            "select count(*)::bigint from comind.team_members"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            mallory.principal.user_id,
            "select count(*)::bigint from comind.users"
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &pool,
            carol.principal.user_id,
            "select count(*)::bigint from comind.users"
        )
        .await,
        3
    );

    // Mallory cannot insert into Acme's project even with hand-written SQL.
    let project_id: Uuid = alice.auth.membership.projects[0].id.parse().unwrap();
    let team_id: Uuid = alice.auth.membership.team.id.parse().unwrap();
    let mut tx = user_tx(&pool, mallory.principal.user_id).await.unwrap();
    let err = sqlx::query(
        "insert into comind.context_entries (team_id, project_id, author_id, title, summary, category, content_hash, title_key)
         values ($1, $2, $3, 'x', 'y', 'other', 'h', 'x')",
    )
    .bind(team_id)
    .bind(project_id)
    .bind(mallory.principal.user_id)
    .execute(&mut *tx)
    .await
    .unwrap_err();
    assert_eq!(
        err.as_database_error().unwrap().code().as_deref(),
        Some("42501")
    );
    drop(tx);

    // Bob cannot forge authorship.
    let mut tx = user_tx(&pool, bob.principal.user_id).await.unwrap();
    let err = sqlx::query(
        "insert into comind.context_entries (team_id, project_id, author_id, title, summary, category, content_hash, title_key)
         values ($1, $2, $3, 'x', 'y', 'other', 'h2', 'x')",
    )
    .bind(team_id)
    .bind(project_id)
    .bind(alice.principal.user_id)
    .execute(&mut *tx)
    .await
    .unwrap_err();
    assert_eq!(
        err.as_database_error().unwrap().code().as_deref(),
        Some("42501")
    );
    drop(tx);

    // Bob cannot rewrite Alice's entry.
    let mut tx = user_tx(&pool, bob.principal.user_id).await.unwrap();
    let updated = sqlx::query("update comind.context_entries set title = 'pwned'")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(updated.rows_affected(), 0);
}

#[sqlx::test(migrations = false)]
async fn token_hashes_are_not_readable_by_request_code(pool: PgPool) {
    let state = common::state(pool.clone()).await;
    let (alice, _) = common::create_team(&state, "Acme", "Alice", "api").await;
    let mut tx = user_tx(&pool, alice.principal.user_id).await.unwrap();
    let err = sqlx::query("select token_hash from comind.agents")
        .fetch_all(&mut *tx)
        .await
        .unwrap_err();
    assert_eq!(
        err.as_database_error().unwrap().code().as_deref(),
        Some("42501")
    );
}

#[sqlx::test(migrations = false)]
async fn without_identity_nothing_is_visible(pool: PgPool) {
    let state = common::state(pool.clone()).await;
    let (alice, _) = common::create_team(&state, "Acme", "Alice", "api").await;
    context::share(
        &state,
        &alice.principal,
        common::share_input("api", common::jwt_draft()),
    )
    .await
    .unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("set local role comind_app")
        .execute(&mut *tx)
        .await
        .unwrap();
    let (n,): (i64,) = sqlx::query_as("select count(*)::bigint from comind.context_entries")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[sqlx::test(migrations = false)]
async fn migrations_are_idempotent(pool: PgPool) {
    comind_server::db::migrate(&pool).await.unwrap();
    let again = comind_server::db::migrate(&pool).await.unwrap();
    assert!(again.is_empty());
}
