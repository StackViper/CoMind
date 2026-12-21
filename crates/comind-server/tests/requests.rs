//! Live requests between teammates' agents: answering, the approval gate,
//! isolation (service layer and raw SQL under RLS) and the event stream.

mod common;

use std::time::Duration;

use comind_core::{
    AnswerRequestInput, DecideRequestInput, ListRequestsInput, RequestBox, RequestStatus,
    RequestTeammateInput,
};
use comind_server::db::user_tx;
use comind_server::error::AppError;
use comind_server::services::requests;
use comind_server::services::watch::{WatchEvent, WatchFilter, Watcher};
use sqlx::PgPool;

fn ask(teammate: &str, question: &str, wait: u32) -> RequestTeammateInput {
    RequestTeammateInput {
        teammate: teammate.into(),
        question: question.into(),
        context: None,
        project_id: None,
        wait_seconds: Some(wait),
    }
}

fn reply(id: &str, answer: &str) -> AnswerRequestInput {
    AnswerRequestInput {
        request_id: id.into(),
        answer: answer.into(),
        needs_approval: false,
        approval_reason: None,
        decline: false,
    }
}

#[sqlx::test(migrations = false)]
async fn a_waiting_request_returns_the_live_answer(pool: PgPool) {
    let state = common::state(pool).await;
    let (alice, code) = common::create_team(&state, "Acme", "Alice", "api").await;
    let bob = common::join(&state, &code, "Bob").await;

    let sender_state = state.clone();
    let sender = bob.principal.clone();
    let waiting = tokio::spawn(async move {
        requests::create(
            &sender_state,
            &sender,
            ask(
                "alice",
                "Which bucket does the export job write to in staging?",
                10,
            ),
        )
        .await
    });

    // Alice's agent finds the request in her inbox and answers it.
    let mut inbox = Vec::new();
    for _ in 0..50 {
        inbox = requests::list(&state, &alice.principal, &ListRequestsInput::default())
            .await
            .unwrap();
        if !inbox.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].status, RequestStatus::Open);
    assert_eq!(inbox[0].from.label(), "bob");
    requests::answer(
        &state,
        &alice.principal,
        reply(
            &inbox[0].id,
            "acme-staging-exports; ask in #infra for write access.",
        ),
    )
    .await
    .unwrap();

    let answered = waiting.await.unwrap().unwrap();
    assert_eq!(answered.status, RequestStatus::Answered);
    assert_eq!(
        answered.answer.as_deref(),
        Some("acme-staging-exports; ask in #infra for write access.")
    );
    assert!(answered.answered_at.is_some());

    // A closed request cannot be answered again.
    let again = requests::answer(&state, &alice.principal, reply(&answered.id, "changed")).await;
    assert!(matches!(again, Err(AppError::Conflict(_))));
}

#[sqlx::test(migrations = false)]
async fn held_answers_reach_the_sender_only_after_the_owner_approves(pool: PgPool) {
    let state = common::state(pool).await;
    let (alice, code) = common::create_team(&state, "Acme", "Alice", "api").await;
    let bob = common::join(&state, &code, "Bob").await;

    let sent = requests::create(
        &state,
        &bob.principal,
        ask("alice", "Can I get prod DB read access?", 0),
    )
    .await
    .unwrap();
    assert_eq!(sent.status, RequestStatus::Open);

    let mut held = reply(&sent.id, "Yes: I'll add you to the prod-readonly group.");
    held.needs_approval = true;
    held.approval_reason = Some("grants production access".into());
    requests::answer(&state, &alice.principal, held)
        .await
        .unwrap();

    // The sender sees that it is waiting, but not the draft or the reason.
    let bob_view = requests::get(&state, &bob.principal, &sent.id)
        .await
        .unwrap();
    assert_eq!(bob_view.status, RequestStatus::PendingApproval);
    assert!(
        bob_view.draft.is_none() && bob_view.answer.is_none() && bob_view.approval_reason.is_none()
    );
    let alice_view = requests::get(&state, &alice.principal, &sent.id)
        .await
        .unwrap();
    assert_eq!(
        alice_view.draft.as_deref(),
        Some("Yes: I'll add you to the prod-readonly group.")
    );
    assert_eq!(
        alice_view.approval_reason.as_deref(),
        Some("grants production access")
    );

    // The agent cannot release its own held answer; only the owner's decision can.
    let bypass =
        requests::answer(&state, &alice.principal, reply(&sent.id, "approved myself")).await;
    assert!(matches!(bypass, Err(AppError::Conflict(_))));
    // The sender cannot decide on someone else's answer.
    let not_yours = requests::decide(
        &state,
        &bob.principal,
        &sent.id,
        DecideRequestInput {
            approve: true,
            message: None,
        },
    )
    .await;
    assert!(matches!(not_yours, Err(AppError::Forbidden(_))));

    let approved = requests::decide(
        &state,
        &alice.principal,
        &sent.id,
        DecideRequestInput {
            approve: true,
            message: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(approved.status, RequestStatus::Answered);
    let bob_view = requests::get(&state, &bob.principal, &sent.id)
        .await
        .unwrap();
    assert_eq!(
        bob_view.answer.as_deref(),
        Some("Yes: I'll add you to the prod-readonly group.")
    );

    // Denial path: the sender gets the owner's message, never the draft.
    let second = requests::create(
        &state,
        &bob.principal,
        ask("alice", "And the billing dashboard?", 0),
    )
    .await
    .unwrap();
    let mut held = reply(&second.id, "draft that must not leak");
    held.needs_approval = true;
    requests::answer(&state, &alice.principal, held)
        .await
        .unwrap();
    requests::decide(
        &state,
        &alice.principal,
        &second.id,
        DecideRequestInput {
            approve: false,
            message: Some("Not this quarter.".into()),
        },
    )
    .await
    .unwrap();
    let denied = requests::get(&state, &bob.principal, &second.id)
        .await
        .unwrap();
    assert_eq!(denied.status, RequestStatus::Declined);
    assert_eq!(denied.answer.as_deref(), Some("Not this quarter."));
}

#[sqlx::test(migrations = false)]
async fn requests_stay_between_the_two_people_involved(pool: PgPool) {
    let state = common::state(pool.clone()).await;
    let (alice, code) = common::create_team(&state, "Acme", "Alice", "api").await;
    let bob = common::join(&state, &code, "Bob").await;
    let carol_code = common::team_only_invite(&state, &alice.principal).await;
    let carol = common::join(&state, &carol_code, "Carol").await;
    let (mallory, _) = common::create_team(&state, "Evil Corp", "Mallory", "api").await;

    let key = format!("AKIA{}", "IOSFODNN7EXAMPLE");
    let sent = requests::create(
        &state,
        &bob.principal,
        ask("alice", &format!("Is {key} still the deploy key?"), 0),
    )
    .await
    .unwrap();
    assert!(
        !sent.question.contains(&key),
        "secrets are redacted before storage"
    );

    // Another team cannot reach Alice, and nobody can message themselves.
    let outsider = requests::create(&state, &mallory.principal, ask("alice", "hi", 0)).await;
    assert!(matches!(outsider, Err(AppError::NotFound(_))));
    let to_self = requests::create(&state, &alice.principal, ask("alice", "hi", 0)).await;
    assert!(matches!(to_self, Err(AppError::BadRequest(..))));

    // Only sender and recipient can read it; only the recipient can answer.
    for stranger in [&carol.principal, &mallory.principal] {
        let seen = requests::get(&state, stranger, &sent.id).await;
        assert!(matches!(seen, Err(AppError::NotFound(_))));
    }
    let by_sender = requests::answer(&state, &bob.principal, reply(&sent.id, "self-answer")).await;
    assert!(matches!(by_sender, Err(AppError::Forbidden(_))));
    let sent_box = requests::list(
        &state,
        &bob.principal,
        &ListRequestsInput {
            r#box: RequestBox::Sent,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(sent_box.len(), 1);

    // The database enforces the same without the service layer.
    let mut tx = user_tx(&pool, carol.principal.user_id).await.unwrap();
    let (n,): (i64,) = sqlx::query_as("select count(*) from comind.agent_requests")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n, 0, "a teammate not involved sees nothing");
    drop(tx);

    let mut tx = user_tx(&pool, bob.principal.user_id).await.unwrap();
    let rows =
        sqlx::query("update comind.agent_requests set status = 'answered', answer = 'forged'")
            .execute(&mut *tx)
            .await
            .unwrap();
    assert_eq!(
        rows.rows_affected(),
        0,
        "the sender cannot answer their own request"
    );
    drop(tx);

    let mut tx = user_tx(&pool, alice.principal.user_id).await.unwrap();
    let rewrite = sqlx::query("update comind.agent_requests set question = 'rewritten'")
        .execute(&mut *tx)
        .await;
    assert!(
        rewrite.is_err(),
        "the recipient cannot rewrite the question"
    );
    drop(tx);

    let mut tx = user_tx(&pool, mallory.principal.user_id).await.unwrap();
    let forged = sqlx::query(
        "insert into comind.agent_requests (team_id, from_user, to_user, question)
         values ($1, $2, $3, 'x')",
    )
    .bind(uuid::Uuid::parse_str(&alice.auth.membership.team.id).unwrap())
    .bind(mallory.principal.user_id)
    .bind(alice.principal.user_id)
    .execute(&mut *tx)
    .await;
    assert!(
        forged.is_err(),
        "an outsider cannot insert into another team"
    );
}

#[sqlx::test(migrations = false)]
async fn the_event_stream_delivers_requests_only_to_the_people_involved(pool: PgPool) {
    let state = common::state(pool).await;
    let (alice, code) = common::create_team(&state, "Acme", "Alice", "api").await;
    let bob = common::join(&state, &code, "Bob").await;
    let carol = common::join(&state, &code, "Carol").await;

    let filter = |p| WatchFilter {
        project_id: None,
        include_mine: false,
        requests_only: p,
    };
    let mut alice_feed =
        Watcher::open(state.clone(), alice.principal.clone(), filter(true)).unwrap();
    let mut carol_feed =
        Watcher::open(state.clone(), carol.principal.clone(), filter(false)).unwrap();
    let mut bob_feed = Watcher::open(state.clone(), bob.principal.clone(), filter(true)).unwrap();

    let sent = requests::create(
        &state,
        &bob.principal,
        ask("alice", "Where is the feature flag config?", 0),
    )
    .await
    .unwrap();

    let event = tokio::time::timeout(Duration::from_secs(5), alice_feed.next())
        .await
        .expect("alice is told")
        .expect("stream open");
    match event {
        WatchEvent::RequestCreated { request } => {
            assert_eq!(request.id, sent.id);
            assert_eq!(request.question, "Where is the feature flag config?");
        }
        other => panic!("unexpected event {other:?}"),
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(300), carol_feed.next())
            .await
            .is_err(),
        "a teammate not involved hears nothing"
    );

    requests::answer(
        &state,
        &alice.principal,
        reply(&sent.id, "config/flags.yaml"),
    )
    .await
    .unwrap();
    let event = tokio::time::timeout(Duration::from_secs(5), bob_feed.next())
        .await
        .expect("bob is told")
        .expect("stream open");
    match event {
        WatchEvent::RequestUpdated { request } => {
            assert_eq!(request.status, RequestStatus::Answered);
            assert_eq!(request.answer.as_deref(), Some("config/flags.yaml"));
        }
        other => panic!("unexpected event {other:?}"),
    }
}

#[sqlx::test(migrations = false)]
async fn requests_from_someone_who_left_stay_visible_and_decidable(pool: PgPool) {
    let state = common::state(pool).await;
    let (alice, code) = common::create_team(&state, "Acme", "Alice", "api").await;
    let bob = common::join(&state, &code, "Bob").await;

    let sent = requests::create(
        &state,
        &bob.principal,
        ask("alice", "Can I get prod access?", 0),
    )
    .await
    .unwrap();
    let mut held = reply(&sent.id, "draft");
    held.needs_approval = true;
    requests::answer(&state, &alice.principal, held)
        .await
        .unwrap();

    comind_server::services::teams::remove_member(&state, &alice.principal, None, "bob")
        .await
        .unwrap();

    let inbox = requests::list(&state, &alice.principal, &ListRequestsInput::default())
        .await
        .unwrap();
    assert_eq!(inbox.len(), 1, "the request survives the sender leaving");
    assert_eq!(inbox[0].from.display_name, "former teammate");
    let denied = requests::decide(
        &state,
        &alice.principal,
        &sent.id,
        DecideRequestInput {
            approve: false,
            message: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(denied.status, RequestStatus::Declined);
}
