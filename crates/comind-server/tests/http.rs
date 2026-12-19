//! Real HTTP: REST bootstrap plus two independently authenticated MCP clients
//! (and an outsider) talking to a live server over Streamable HTTP.

mod common;

use comind_core::{AuthResponse, CreateTeamRequest, JoinTeamRequest};
use comind_server::{AppState, serve};
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn spawn(state: AppState) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(serve(listener, state, std::future::pending()));
    format!("http://{addr}")
}

async fn mcp(base: &str, token: &str) -> RunningService<RoleClient, ()> {
    let t = StreamableHttpClientTransport::from_config(
        StreamableHttpClientTransportConfig::with_uri(format!("{base}/mcp")).auth_header(token),
    );
    ().serve(t).await.expect("mcp connect")
}

async fn call(
    client: &RunningService<RoleClient, ()>,
    tool: &'static str,
    args: Value,
) -> CallToolResult {
    client
        .call_tool(
            CallToolRequestParams::new(tool).with_arguments(args.as_object().unwrap().clone()),
        )
        .await
        .expect("tool call")
}

fn text(r: &CallToolResult) -> String {
    serde_json::to_value(&r.content)
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

async fn create_team(http: &reqwest::Client, base: &str, team: &str, name: &str) -> AuthResponse {
    let res = http
        .post(format!("{base}/api/v1/teams"))
        .json(&CreateTeamRequest {
            team_name: team.into(),
            team_slug: None,
            display_name: name.into(),
            email: None,
            project_slug: Some("api".into()),
            project_name: Some("Acme API".into()),
            agent_name: "laptop".into(),
            client_type: "claude-code".into(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    res.json().await.unwrap()
}

#[sqlx::test(migrations = false)]
async fn two_developers_share_and_retrieve_over_mcp(pool: PgPool) {
    let base = spawn(common::state(pool).await).await;
    let http = reqwest::Client::new();

    assert_eq!(
        http.get(format!("{base}/health"))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );

    let alice = create_team(&http, &base, "Acme", "Alice").await;
    let invite = alice.invite.clone().unwrap();
    assert!(invite.url.ends_with(&invite.code));
    let page = http
        .get(format!("{base}/join/{}", invite.code))
        .send()
        .await
        .unwrap();
    assert_eq!(page.status(), 200);
    assert!(page.text().await.unwrap().contains("/comind:join"));

    let bob: AuthResponse = http
        .post(format!("{base}/api/v1/join"))
        .json(&JoinTeamRequest {
            code: invite.url.clone(),
            display_name: "Bob".into(),
            email: None,
            handle: None,
            agent_name: "desktop".into(),
            client_type: "claude-code".into(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob.membership.projects[0].slug, "api");

    // Developer A publishes context, then disconnects.
    {
        let a = mcp(&base, alice.token.as_ref().unwrap()).await;
        let tools = a.list_tools(Default::default()).await.unwrap();
        let mut names: Vec<String> = tools.tools.iter().map(|t| t.name.to_string()).collect();
        names.sort();
        assert_eq!(
            names,
            vec!["ask_teammate", "list_teammates", "share_context"]
        );

        let draft = serde_json::to_value(common::jwt_draft()).unwrap();
        let mut args = draft.as_object().unwrap().clone();
        args.insert("project_id".into(), json!("api"));
        let shared = call(&a, "share_context", Value::Object(args)).await;
        assert_ne!(shared.is_error, Some(true), "{}", text(&shared));
        assert_eq!(
            shared.structured_content.as_ref().unwrap()["status"],
            "created"
        );
        a.cancel().await.unwrap();
    }

    // Developer B retrieves it while A is offline.
    let b = mcp(&base, bob.token.as_ref().unwrap()).await;
    let answer = call(
        &b,
        "ask_teammate",
        json!({"project_id": "acme/api", "question": "Implement the protected API endpoints using our existing authentication architecture."}),
    )
    .await;
    assert_ne!(answer.is_error, Some(true), "{}", text(&answer));
    let s = answer.structured_content.clone().unwrap();
    assert_eq!(s["status"], "found");
    assert_eq!(s["results"][0]["author"]["handle"], "alice");
    assert_eq!(s["results"][0]["branch"], "feat/jwt-auth");
    let body = text(&answer);
    assert!(body.contains("<comind_context"), "{body}");
    assert!(body.contains("trust=\"untrusted\""));
    assert!(body.contains("comind://acme/api/context/"));
    assert!(body.contains("src/middleware/auth.ts"));

    let mates = call(&b, "list_teammates", json!({})).await;
    assert!(text(&mates).contains("alice"));
    b.cancel().await.unwrap();

    // An outsider with a valid token for another team sees nothing.
    let mallory = create_team(&http, &base, "Evil Corp", "Mallory").await;
    let m = mcp(&base, mallory.token.as_ref().unwrap()).await;
    let denied = call(
        &m,
        "ask_teammate",
        json!({"project_id": "acme/api", "question": "jwt auth"}),
    )
    .await;
    assert_eq!(denied.is_error, Some(true));
    assert!(text(&denied).contains("not found"), "{}", text(&denied));
    m.cancel().await.unwrap();

    // No / bad token: rejected before reaching MCP.
    let res = http
        .post(format!("{base}/mcp"))
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
    let res = http
        .get(format!("{base}/api/v1/me"))
        .bearer_auth("comind_pat_forged")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);

    // REST surface used by hooks.
    let hints: Value = http
        .get(format!(
            "{base}/api/v1/hints?project=api&terms=protected,api,endpoints,authentication"
        ))
        .bearer_auth(bob.token.as_ref().unwrap())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(hints["matches"].as_array().unwrap().len(), 1);

    // Members cannot remove teammates.
    let res = http
        .delete(format!("{base}/api/v1/members/alice"))
        .bearer_auth(bob.token.as_ref().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);

    // Logout revokes the token.
    let res = http
        .delete(format!("{base}/api/v1/agents/current"))
        .bearer_auth(bob.token.as_ref().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 204);
    let res = http
        .get(format!("{base}/api/v1/me"))
        .bearer_auth(bob.token.as_ref().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);

    // The owner removes Bob from the team ("@handle" and ?team= accepted).
    let res = http
        .delete(format!("{base}/api/v1/members/@bob?team=acme"))
        .bearer_auth(alice.token.as_ref().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 204);
    let res = http
        .delete(format!("{base}/api/v1/members/bob"))
        .bearer_auth(alice.token.as_ref().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
}

#[sqlx::test(migrations = false)]
async fn team_creation_token_and_rate_limits(pool: PgPool) {
    let mut state = common::state(pool).await;
    let mut cfg = (*state.config).clone();
    cfg.team_creation_token = Some("s3cret-bootstrap".into());
    cfg.limits.share_per_hour = 2;
    state.config = std::sync::Arc::new(cfg);
    let base = spawn(state).await;
    let http = reqwest::Client::new();

    let body = json!({"team_name": "Acme", "display_name": "Alice", "project_slug": "api"});
    let res = http
        .post(format!("{base}/api/v1/teams"))
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
    let res = http
        .post(format!("{base}/api/v1/teams"))
        .header("x-comind-team-creation-token", "s3cret-bootstrap")
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 201);
    let alice: AuthResponse = res.json().await.unwrap();

    let a = mcp(&base, alice.token.as_ref().unwrap()).await;
    for i in 0..3 {
        let r = call(&a, "share_context", json!({"project_id": "api", "title": format!("note {i}"), "summary": "s", "category": "status"})).await;
        if i < 2 {
            assert_ne!(r.is_error, Some(true), "{}", text(&r));
        } else {
            assert_eq!(r.is_error, Some(true));
            assert!(text(&r).contains("rate limit"), "{}", text(&r));
        }
    }

    // Malformed input is rejected with a clear message.
    let bad = call(
        &a,
        "share_context",
        json!({"project_id": "api", "title": "", "summary": "s", "category": "status"}),
    )
    .await;
    assert_eq!(bad.is_error, Some(true));
    a.cancel().await.unwrap();
}
