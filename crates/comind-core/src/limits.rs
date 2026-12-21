//! Size limits shared by client-side and server-side validation.

pub const TITLE: usize = 200;
pub const SUMMARY: usize = 8_000;
pub const IMPLEMENTATION: usize = 4_000;
pub const DECISION: usize = 500;
pub const DETAIL_ITEM: usize = 1_000;
pub const DETAIL_LIST: usize = 20;
pub const FILES: usize = 200;
pub const FILE_PATH: usize = 500;
pub const COMMITS: usize = 30;
pub const TAGS: usize = 20;
pub const TAG: usize = 40;
pub const BRANCH: usize = 200;
pub const REPOSITORY: usize = 300;
pub const QUESTION: usize = 1_000;
pub const DISPLAY_NAME: usize = 80;
pub const TEAM_NAME: usize = 80;
pub const AGENT_NAME: usize = 80;
pub const DESCRIPTION: usize = 500;
pub const SEARCH_RESULTS: u32 = 10;
pub const DEFAULT_SEARCH_RESULTS: u32 = 5;
pub const HINT_TERMS: usize = 12;

/// Prefix of personal agent tokens; lets secret scanners recognise leaked CoMind tokens.
pub const TOKEN_PREFIX: &str = "comind_pat_";
/// Prefix of invite codes, e.g. `CM-7KQ2-9XHD`.
pub const INVITE_PREFIX: &str = "CM";
/// URI scheme used in source references returned to agents.
pub const CONTEXT_URI_SCHEME: &str = "comind";

pub const CLIENT_TYPES: [&str; 5] = ["claude-code", "codex", "cursor", "gemini-cli", "other"];

pub const REQUEST_QUESTION: usize = 4_000;
pub const REQUEST_CONTEXT: usize = 8_000;
pub const REQUEST_ANSWER: usize = 16_000;
pub const APPROVAL_REASON: usize = 1_000;
/// Longest a tool call waits for a live answer.
pub const REQUEST_MAX_WAIT_SECS: u32 = 120;
pub const REQUEST_DEFAULT_WAIT_SECS: u32 = 60;
