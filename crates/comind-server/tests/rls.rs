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

/// Raw-SQL removal of `user`'s team memberships, acting as `actor`; returns rows removed.
async fn remove(pool: &PgPool, actor: Uuid, user: Uuid) -> u64 {
    let mut tx = user_tx(pool, actor).await.unwrap();
    let n = sqlx::query("delete from comind.team_members where user_id = $1")
        .bind(user)
        .execute(&mut *tx)
        .await
        .unwrap()
        .rows_affected();
    tx.commit().await.unwrap();
    n
}

#[sqlx::test(migrations = false)]
async fn member_removal_rules_and_access_cutoff(pool: PgPool) {
    let state = common::state(pool.clone()).await;
    let (alice, code) = common::create_team(&state, "Acme", "Alice", "api").await; // owner
    let bob = common::join(&state, &code, "Bob").await; // member
    let admin_code = common::invite(&state, &alice.principal, &["api"], "admin").await;
    let carol = common::join(&state, &admin_code, "Carol").await; // admin
    let dave = common::join(&state, &admin_code, "Dave").await; // admin
    context::share(
        &state,
        &alice.principal,
        common::share_input("acme/api", common::jwt_draft()),
    )
    .await
    .unwrap();
    let a = alice.principal.user_id;
    let b = bob.principal.user_id;
    let c = carol.principal.user_id;
    let d = dave.principal.user_id;

    // Members remove nobody; admins remove neither owners, other admins nor themselves.
    assert_eq!(remove(&pool, b, c).await, 0);
    assert_eq!(remove(&pool, c, a).await, 0);
    assert_eq!(remove(&pool, c, d).await, 0);
    assert_eq!(remove(&pool, c, c).await, 0);
    assert_eq!(remove(&pool, a, a).await, 0);

    // An admin removes a member: project access goes with it, and since Bob is in
    // no other team, so does his token. The context stays with the team.
    let entries = "select count(*)::bigint from comind.context_entries";
    assert_eq!(count(&pool, b, entries).await, 1);
    assert_eq!(remove(&pool, c, b).await, 1);
    assert_eq!(count(&pool, b, entries).await, 0);
    assert_eq!(count(&pool, a, entries).await, 1);
    let (left,): (i64,) =
        sqlx::query_as("select count(*)::bigint from comind.project_members where user_id = $1")
            .bind(b)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(left, 0);
    assert!(
        comind_server::auth::authenticate(&state, &bob.token)
            .await
            .is_err(),
        "token revoked once the user is in no team"
    );

    // A project_members row without team membership grants nothing.
    sqlx::query(
        "insert into comind.project_members (project_id, user_id) select id, $1 from comind.projects",
    )
    .bind(b)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(count(&pool, b, entries).await, 0);

    // The owner removes an admin who also belongs to another team: access to Acme
    // ends but the token keeps working for the other team.
    let (_, other_code) = common::create_team(&state, "Other", "Olga", "web").await;
    comind_server::services::teams::join_team(
        &state,
        comind_core::JoinTeamRequest {
            code: other_code,
            display_name: "Dave".into(),
            email: None,
            handle: None,
            agent_name: "Dave-desktop".into(),
            client_type: "claude-code".into(),
        },
        Some(dave.principal.clone()),
    )
    .await
    .unwrap();
    assert_eq!(remove(&pool, a, d).await, 1);
    assert_eq!(count(&pool, d, entries).await, 0);
    assert!(
        comind_server::auth::authenticate(&state, &dave.token)
            .await
            .is_ok()
    );

    // Deleting a user outright still cascades cleanly through the trigger.
    sqlx::query("delete from comind.users where id = $1")
        .bind(c)
        .execute(&pool)
        .await
        .unwrap();
}
