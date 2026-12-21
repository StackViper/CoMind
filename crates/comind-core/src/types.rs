//! Wire types shared by the server, the CLI/hooks and the local MCP bridge.
//!
//! Tool inputs derive `JsonSchema` so the MCP tool definitions are generated
//! from the same structs that validate the calls.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Kind of shared context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Feature,
    Architecture,
    Decision,
    Bugfix,
    Api,
    Refactor,
    Finding,
    Status,
    #[serde(other)]
    Other,
}

impl Category {
    pub const ALL: [Category; 9] = [
        Category::Feature,
        Category::Architecture,
        Category::Decision,
        Category::Bugfix,
        Category::Api,
        Category::Refactor,
        Category::Finding,
        Category::Status,
        Category::Other,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Category::Feature => "feature",
            Category::Architecture => "architecture",
            Category::Decision => "decision",
            Category::Bugfix => "bugfix",
            Category::Api => "api",
            Category::Refactor => "refactor",
            Category::Finding => "finding",
            Category::Status => "status",
            Category::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Category {
        Category::ALL
            .into_iter()
            .find(|c| c.as_str() == s)
            .unwrap_or(Category::Other)
    }
}

/// An architectural decision and why it was made.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Decision {
    pub decision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
}

/// Optional structured sections of a context entry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ContextDetails {
    /// How it works: key modules, data flow, important functions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implementation: Option<String>,
    /// Architectural decisions and the reasoning behind them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<Decision>,
    /// Bugs identified and how they were resolved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bugs_fixed: Vec<String>,
    /// Added or changed endpoints, function signatures, schemas, env var NAMES (never values).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub api_changes: Vec<String>,
    /// Known limitations or caveats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limitations: Vec<String>,
    /// Follow-ups that are not done yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_work: Vec<String>,
    /// Important technical findings or gotchas.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<String>,
}

impl ContextDetails {
    pub fn is_empty(&self) -> bool {
        self == &ContextDetails::default()
    }
}

/// The content of a context entry, independent of which project it targets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ContextDraft {
    /// Short, specific title, e.g. "JWT auth middleware with refresh-token rotation".
    pub title: String,
    /// Concise summary of what was done and why. No secrets, no raw conversation.
    pub summary: String,
    /// Kind of context.
    pub category: Category,
    /// Repository-relative paths of relevant files.
    #[serde(default)]
    pub files: Vec<String>,
    /// Git branch the work lives on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Relevant commit SHAs.
    #[serde(default)]
    pub commits: Vec<String>,
    /// Search tags, e.g. ["auth", "jwt", "middleware"].
    #[serde(default)]
    pub tags: Vec<String>,
    /// Optional structured sections (decisions, API changes, limitations, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<ContextDetails>,
    /// Normalized repository URL without credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
}

/// Server-side `share_context` input: the project is mandatory.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ShareContextInput {
    /// Project slug, "team/project", or project id.
    pub project_id: String,
    #[serde(flatten)]
    pub entry: ContextDraft,
}

/// Local-bridge `share_context` input: project, branch, commits and repository are auto-detected.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BridgeShareContextInput {
    /// Optional. Auto-detected from .comind.json or the linked repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(flatten)]
    pub entry: ContextDraft,
}

/// Server-side `ask_teammate` input.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AskTeammateInput {
    /// Project slug, "team/project", or project id.
    pub project_id: String,
    #[serde(flatten)]
    pub query: AskQuery,
}

/// Local-bridge `ask_teammate` input.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct BridgeAskTeammateInput {
    /// Optional. Auto-detected from the repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(flatten)]
    pub query: AskQuery,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AskQuery {
    /// Teammate handle, name or user id. Omit or use "*" to search everyone on the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub teammate: Option<String>,
    /// A specific question, e.g. "How is JWT verification wired into the routes and where is the secret configured?"
    pub question: String,
    /// Optional category filter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<Category>,
    /// Maximum number of entries to return (1-10, default 5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ListTeammatesInput {
    /// Optional project to restrict the listing to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
}

// ---------------------------------------------------------------------------
// Outputs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectRef {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub team_slug: String,
}

impl ProjectRef {
    pub fn qualified(&self) -> String {
        format!("{}/{}", self.team_slug, self.slug)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuthorRef {
    pub user_id: String,
    pub handle: Option<String>,
    pub display_name: String,
}

impl AuthorRef {
    pub fn label(&self) -> &str {
        self.handle.as_deref().unwrap_or(&self.display_name)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentRef {
    pub name: String,
    pub client_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextEntryView {
    pub id: String,
    pub uri: String,
    pub project: ProjectRef,
    pub title: String,
    pub summary: String,
    pub category: String,
    pub details: ContextDetails,
    pub files: Vec<String>,
    pub branch: Option<String>,
    pub commits: Vec<String>,
    pub tags: Vec<String>,
    pub repository: Option<String>,
    pub author: AuthorRef,
    pub agent: Option<AgentRef>,
    pub version: i32,
    pub created_at: String,
    pub updated_at: String,
    pub flagged: bool,
    pub flag_reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relevance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_terms: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShareStatus {
    Created,
    Updated,
    Duplicate,
    /// A status added by a newer server; older clients still read the result.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShareContextResult {
    pub status: ShareStatus,
    pub entry_id: String,
    pub uri: String,
    pub version: i32,
    pub project: ProjectRef,
    pub redactions: u32,
    pub redaction_types: Vec<String>,
    pub flagged: bool,
    pub flag_reasons: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskStatus {
    Found,
    Partial,
    NotFound,
    /// The question named no topic ("what has Alice shared?"); results are
    /// the most recent entries, not search matches.
    Recent,
    /// A status added by a newer server; older clients still read the result.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AskTeammateResult {
    pub status: AskStatus,
    pub question: String,
    pub project: ProjectRef,
    pub teammate: Option<AuthorRef>,
    pub search_terms: Vec<String>,
    pub results: Vec<ContextEntryView>,
    /// When a teammate filter found nothing, how many entries by others matched.
    pub other_teammate_matches: i64,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSeen {
    pub name: String,
    pub client_type: String,
    pub last_seen_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeammateView {
    pub user_id: String,
    pub handle: String,
    pub display_name: String,
    pub role: String,
    pub is_you: bool,
    pub projects: Vec<String>,
    pub agents: Vec<AgentSeen>,
    pub context_entries: i64,
    pub last_shared_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamRef {
    pub id: String,
    pub slug: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamListing {
    pub team: TeamRef,
    pub role: String,
    pub projects: Vec<ProjectRef>,
    pub teammates: Vec<TeammateView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YouRef {
    pub user_id: String,
    pub display_name: String,
    pub agent: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListTeammatesResult {
    pub you: YouRef,
    pub teams: Vec<TeamListing>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HintMatch {
    pub id: String,
    pub uri: String,
    pub title: String,
    pub category: String,
    pub tags: Vec<String>,
    pub author: AuthorRef,
    pub updated_at: String,
    pub matched_terms: i32,
    pub relevance: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HintsResult {
    pub project: ProjectRef,
    pub terms: Vec<String>,
    pub matches: Vec<HintMatch>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DigestTeammate {
    pub handle: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DigestResult {
    pub project: ProjectRef,
    pub you: AuthorRef,
    pub teammates: Vec<DigestTeammate>,
    pub recent: Vec<HintMatch>,
    pub total_entries: i64,
}

// ---------------------------------------------------------------------------
// REST bodies
// ---------------------------------------------------------------------------

fn default_agent_name() -> String {
    "claude-code".into()
}

fn default_client_type() -> String {
    "claude-code".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateTeamRequest {
    pub team_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_slug: Option<String>,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default = "default_agent_name")]
    pub agent_name: String,
    #[serde(default = "default_client_type")]
    pub client_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinTeamRequest {
    pub code: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    #[serde(default = "default_agent_name")]
    pub agent_name: String,
    #[serde(default = "default_client_type")]
    pub client_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserView {
    pub id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentView {
    pub id: String,
    pub name: String,
    pub client_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InviteView {
    pub code: String,
    pub url: String,
    pub team_slug: String,
    pub projects: Vec<String>,
    pub role: String,
    pub max_uses: i32,
    pub expires_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MembershipView {
    pub team: TeamRef,
    pub role: String,
    pub handle: String,
    pub projects: Vec<ProjectRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthResponse {
    /// Present only when a new agent token was issued. Shown once; store it securely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    pub user: UserView,
    pub agent: AgentView,
    pub membership: MembershipView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<InviteView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeResponse {
    pub user: UserView,
    pub agent: AgentView,
    pub memberships: Vec<MembershipView>,
}

fn default_invite_role() -> String {
    "member".into()
}

fn default_max_uses() -> i32 {
    10
}

fn default_expiry_hours() -> i64 {
    24 * 7
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateInviteRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    #[serde(default)]
    pub projects: Vec<String>,
    #[serde(default = "default_invite_role")]
    pub role: String,
    #[serde(default = "default_max_uses")]
    pub max_uses: i32,
    #[serde(default = "default_expiry_hours")]
    pub expires_in_hours: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateProjectRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    pub slug: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

fn default_project_role() -> String {
    "member".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddProjectMemberRequest {
    pub project: String,
    pub handle: String,
    #[serde(default = "default_project_role")]
    pub role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectsResponse {
    pub projects: Vec<ProjectRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextListResponse {
    pub entries: Vec<ContextEntryView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorDetail {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: ErrorDetail,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
}

// ---------------------------------------------------------------------------
// Live requests between teammates' agents
// ---------------------------------------------------------------------------

/// Where a live request stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RequestStatus {
    /// Waiting for the teammate's agent.
    Open,
    /// The teammate's agent drafted an answer that its owner must approve.
    PendingApproval,
    Answered,
    Declined,
    /// A status added by a newer server.
    #[serde(other)]
    Unknown,
}

impl RequestStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            RequestStatus::Open => "open",
            RequestStatus::PendingApproval => "pending_approval",
            RequestStatus::Answered => "answered",
            RequestStatus::Declined => "declined",
            RequestStatus::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> RequestStatus {
        match s {
            "open" => RequestStatus::Open,
            "pending_approval" => RequestStatus::PendingApproval,
            "answered" => RequestStatus::Answered,
            "declined" => RequestStatus::Declined,
            _ => RequestStatus::Unknown,
        }
    }

    /// No further answer will arrive.
    pub fn is_final(self) -> bool {
        matches!(self, RequestStatus::Answered | RequestStatus::Declined)
    }
}

/// `request_teammate` input.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RequestTeammateInput {
    /// The teammate's handle, as `list_teammates` shows it (e.g. "kamal").
    pub teammate: String,
    /// What you need, specific and self-contained, e.g. "Which S3 bucket does the export job write to in staging, and
    /// who can grant me write access?" Never ask for secret values; ask how to get access instead.
    pub question: String,
    /// Optional background: what you are doing and what you already checked. No secrets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// Optional project slug, "team/project" or id. Picks the team when you belong to several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Seconds to wait for the answer before returning (0-120, default 60). If it is not answered in time, call
    /// `check_request` later with the returned request id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_seconds: Option<u32>,
}

/// `check_request` input.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CheckRequestInput {
    /// The request id returned by `request_teammate` or shown in your inbox.
    pub request_id: String,
    /// Seconds to wait for an answer (0-120, default 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_seconds: Option<u32>,
}

/// `answer_request` input (used by the recipient's agent).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AnswerRequestInput {
    pub request_id: String,
    /// The answer for the teammate. Never include secret values.
    pub answer: String,
    /// Hold the answer for your owner's approval instead of sending it.
    #[serde(default)]
    pub needs_approval: bool,
    /// Why approval is needed (shown to your owner), when `needs_approval` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_reason: Option<String>,
    /// Decline the request; `answer` says why.
    #[serde(default)]
    pub decline: bool,
}

/// Which requests to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RequestBox {
    /// Requests sent to you.
    #[default]
    Inbox,
    /// Requests you sent.
    Sent,
}

/// `list_requests` input.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ListRequestsInput {
    #[serde(default)]
    pub r#box: RequestBox,
    /// Only requests with this status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<RequestStatus>,
    /// Maximum number of requests (1-50, default 20).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// The owner's decision on an answer held for approval (REST and CLI only, never an MCP tool).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecideRequestInput {
    pub approve: bool,
    /// Replaces the drafted answer when approving, or explains a denial.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestView {
    pub id: String,
    pub team: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub from: AuthorRef,
    pub to: AuthorRef,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    pub status: RequestStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// Only the recipient sees a draft held for approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_reason: Option<String>,
    pub flagged: bool,
    #[serde(default)]
    pub flag_reasons: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestListResponse {
    pub requests: Vec<RequestView>,
}
