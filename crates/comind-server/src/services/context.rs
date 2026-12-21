//! Sharing, searching and listing context entries.

use std::collections::HashMap;

use comind_core::keywords::{build_query_groups, is_browse_word, is_team_word};
use comind_core::secrets::redact_serde;
use comind_core::text::{sha256_hex, stable_json, title_key};
use comind_core::untrusted::detect_injection;
use comind_core::validate::{validate_draft, validate_query};
use comind_core::{
    AgentSeen, AskStatus, AskTeammateInput, AskTeammateResult, AuthorRef, ContextDraft,
    ContextEntryView, DigestResult, DigestTeammate, HintMatch, HintsResult, ListTeammatesResult,
    ShareContextInput, ShareContextResult, ShareStatus, TeamListing, TeamRef, TeammateView, YouRef,
    limits,
};
use serde_json::json;
use sqlx::PgConnection;
use sqlx::types::Json;
use uuid::Uuid;

use super::search::{self, SearchQuery, required_coverage};
use super::{EntryRow, ProjectRow, audit, entry_uri, iso, resolve_project};
use crate::app::AppState;
use crate::auth::Principal;
use crate::db::user_tx;
use crate::error::{AppError, AppResult};
use crate::events::ContextEvent;
use crate::ratelimit::HOUR;
use crate::{entry_columns, entry_joins};

/// Updates to an entry with the same author + title within this window replace it instead of adding a new one.
const UPDATE_WINDOW_DAYS: i32 = 30;

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}

/// Merges two lists, newest first, without duplicates, capped at `max`.
fn merge(newer: &[String], older: &[String], max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in newer.iter().chain(older) {
        if !out.contains(v) {
            out.push(v.clone());
        }
    }
    out.truncate(max);
    out
}

fn content_hash(project_id: Uuid, d: &ContextDraft) -> String {
    let mut files = d.files.clone();
    files.sort();
    let mut commits = d.commits.clone();
    commits.sort();
    let mut tags = d.tags.clone();
    tags.sort();
    let canonical = json!({
        "project": project_id,
        "title": d.title.to_lowercase(),
        "summary": d.summary,
        "category": d.category.as_str(),
        "details": d.details,
        "files": files,
        "commits": commits,
        "tags": tags,
        "branch": d.branch,
        "repository": d.repository,
    });
    sha256_hex(stable_json(&canonical).as_bytes())
}

fn injection_reasons(d: &ContextDraft) -> Vec<String> {
    let text = format!(
        "{}\n{}\n{}\n{}",
        d.title,
        d.summary,
        stable_json(&d.details),
        d.tags.join(" ")
    );
    detect_injection(&text)
}

#[derive(sqlx::FromRow)]
struct Existing {
    id: Uuid,
    version: i32,
    files: Vec<String>,
    commits: Vec<String>,
    tags: Vec<String>,
}

pub async fn share(
    state: &AppState,
    p: &Principal,
    input: ShareContextInput,
) -> AppResult<ShareContextResult> {
    state.limiter.check(
        &format!("share:{}", p.agent_id),
        state.config.limits.share_per_hour,
        HOUR,
    )?;
    let draft = validate_draft(&input.entry)?;
    let (mut draft, report) = redact_serde(&draft).map_err(|e| AppError::Internal(e.into()))?;
    // Redaction markers can lengthen text slightly; keep within column limits.
    draft.title = truncate(&draft.title, limits::TITLE);
    draft.summary = truncate(&draft.summary, limits::SUMMARY);
    let flag_reasons = injection_reasons(&draft);

    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let project = resolve_project(&mut tx, p, &input.project_id, true).await?;
    let result = |status, id: Uuid, version| ShareContextResult {
        status,
        entry_id: id.to_string(),
        uri: entry_uri(&project.team_slug, &project.slug, id),
        version,
        project: project.to_ref(),
        redactions: report.count,
        redaction_types: report.types_vec(),
        flagged: !flag_reasons.is_empty(),
        flag_reasons: flag_reasons.clone(),
    };

    let hash = content_hash(project.id, &draft);
    let duplicate: Option<(Uuid, i32)> = sqlx::query_as(
        "select id, version from comind.context_entries where project_id = $1 and content_hash = $2 and deleted_at is null",
    )
    .bind(project.id)
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((id, version)) = duplicate {
        audit(
            &mut tx,
            Some(project.team_id),
            Some(p.user_id),
            Some(p.agent_id),
            "context.duplicate",
            Some("context_entry"),
            Some(id),
            json!({}),
        )
        .await?;
        tx.commit().await?;
        return Ok(result(ShareStatus::Duplicate, id, version));
    }

    let key = title_key(&draft.title);
    let details = Json(draft.details.clone().unwrap_or_default());
    let existing: Option<Existing> = sqlx::query_as(
        "select id, version, files, commits, tags from comind.context_entries
         where project_id = $1 and author_id = $2 and title_key = $3 and deleted_at is null
           and updated_at > now() - make_interval(days => $4)
         order by updated_at desc limit 1 for update",
    )
    .bind(project.id)
    .bind(p.user_id)
    .bind(&key)
    .bind(UPDATE_WINDOW_DAYS)
    .fetch_optional(&mut *tx)
    .await?;

    let (status, id, version) = if let Some(old) = existing {
        let merged = ContextDraft {
            files: merge(&draft.files, &old.files, limits::FILES),
            commits: merge(&draft.commits, &old.commits, limits::COMMITS),
            tags: merge(&draft.tags, &old.tags, limits::TAGS),
            ..draft.clone()
        };
        let (version,): (i32,) = sqlx::query_as(
            "update comind.context_entries set
               title = $2, summary = $3, category = $4, details = $5, files = $6, branch = $7, commits = $8, tags = $9,
               repository = $10, content_hash = $11, title_key = $12, version = version + 1,
               redaction_count = redaction_count + $13, flagged = $14, flag_reasons = $15, agent_id = $16
             where id = $1 returning version",
        )
        .bind(old.id)
        .bind(&merged.title)
        .bind(&merged.summary)
        .bind(merged.category.as_str())
        .bind(&details)
        .bind(&merged.files)
        .bind(&merged.branch)
        .bind(&merged.commits)
        .bind(&merged.tags)
        .bind(&merged.repository)
        .bind(content_hash(project.id, &merged))
        .bind(&key)
        .bind(report.count as i32)
        .bind(!flag_reasons.is_empty())
        .bind(&flag_reasons)
        .bind(p.agent_id)
        .fetch_one(&mut *tx)
        .await?;
        debug_assert!(version > old.version);
        (ShareStatus::Updated, old.id, version)
    } else {
        let inserted: Option<(Uuid, i32)> = sqlx::query_as(
            "insert into comind.context_entries
               (team_id, project_id, author_id, agent_id, title, summary, category, details, files, branch, commits, tags,
                repository, content_hash, title_key, redaction_count, flagged, flag_reasons)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18)
             on conflict (project_id, content_hash) where deleted_at is null do nothing
             returning id, version",
        )
        .bind(project.team_id)
        .bind(project.id)
        .bind(p.user_id)
        .bind(p.agent_id)
        .bind(&draft.title)
        .bind(&draft.summary)
        .bind(draft.category.as_str())
        .bind(&details)
        .bind(&draft.files)
        .bind(&draft.branch)
        .bind(&draft.commits)
        .bind(&draft.tags)
        .bind(&draft.repository)
        .bind(&hash)
        .bind(&key)
        .bind(report.count as i32)
        .bind(!flag_reasons.is_empty())
        .bind(&flag_reasons)
        .fetch_optional(&mut *tx)
        .await?;
        match inserted {
            Some((id, version)) => (ShareStatus::Created, id, version),
            // A concurrent identical share won the race.
            None => {
                let (id, version): (Uuid, i32) = sqlx::query_as(
                    "select id, version from comind.context_entries where project_id = $1 and content_hash = $2 and deleted_at is null",
                )
                .bind(project.id)
                .bind(&hash)
                .fetch_one(&mut *tx)
                .await?;
                (ShareStatus::Duplicate, id, version)
            }
        }
    };

    let action = match status {
        ShareStatus::Created => "context.created",
        ShareStatus::Updated => "context.updated",
        ShareStatus::Duplicate => "context.duplicate",
        ShareStatus::Unknown => unreachable!("only clients read statuses they do not know"),
    };
    audit(
        &mut tx,
        Some(project.team_id),
        Some(p.user_id),
        Some(p.agent_id),
        action,
        Some("context_entry"),
        Some(id),
        json!({"version": version, "redactions": report.count, "flagged": !flag_reasons.is_empty(), "files": draft.files.len()}),
    )
    .await?;
    tx.commit().await?;

    match status {
        ShareStatus::Created => state.events.publish(ContextEvent::Created {
            entry_id: id,
            project_id: project.id,
            team_id: project.team_id,
            author_id: p.user_id,
        }),
        ShareStatus::Updated => state.events.publish(ContextEvent::Updated {
            entry_id: id,
            project_id: project.id,
            team_id: project.team_id,
            author_id: p.user_id,
            version,
        }),
        ShareStatus::Duplicate | ShareStatus::Unknown => {}
    }
    Ok(result(status, id, version))
}

#[derive(sqlx::FromRow)]
struct MemberRow {
    user_id: Uuid,
    handle: String,
    display_name: String,
}

async fn team_members(
    conn: &mut PgConnection,
    team_id: Uuid,
) -> Result<Vec<MemberRow>, sqlx::Error> {
    sqlx::query_as(
        "select m.user_id, m.handle, u.display_name from comind.team_members m join comind.users u on u.id = m.user_id
         where m.team_id = $1 order by m.handle",
    )
    .bind(team_id)
    .fetch_all(conn)
    .await
}

/// Matches a teammate by handle, user id, full display name or unique first name (case-insensitive).
fn find_teammate<'a>(members: &'a [MemberRow], who: &str) -> Option<&'a MemberRow> {
    let w = who.trim().trim_start_matches('@').to_lowercase();
    if let Some(m) = members
        .iter()
        .find(|m| m.handle == w || m.user_id.to_string() == w || m.display_name.to_lowercase() == w)
    {
        return Some(m);
    }
    let mut first = members
        .iter()
        .filter(|m| m.display_name.to_lowercase().split_whitespace().next() == Some(w.as_str()));
    match (first.next(), first.next()) {
        (Some(m), None) => Some(m),
        _ => None,
    }
}

/// Splits question keywords into the teammates they name (by handle or any
/// part of their name) and the words that describe a topic. Words like
/// "shared" or "latest" are neither.
fn split_question<'a>(
    members: &'a [MemberRow],
    keywords: &[String],
) -> (Vec<&'a MemberRow>, Vec<String>) {
    let mut named: Vec<&MemberRow> = Vec::new();
    let mut topic = Vec::new();
    for k in keywords {
        let mut is_name = false;
        for m in members.iter().filter(|m| {
            m.handle == *k
                || m.display_name
                    .to_lowercase()
                    .split_whitespace()
                    .any(|t| t == k)
        }) {
            is_name = true;
            if !named.iter().any(|n| n.user_id == m.user_id) {
                named.push(m);
            }
        }
        if !is_name && !is_browse_word(k) {
            topic.push(k.clone());
        }
    }
    (named, topic)
}

fn view_with_score(hit: search::SearchHit) -> ContextEntryView {
    let mut view = hit.entry.into_view();
    view.relevance = Some(((hit.rank as f64) * 1000.0).round() / 1000.0);
    view.matched_terms = Some(hit.matched_terms);
    view
}

pub async fn ask(
    state: &AppState,
    p: &Principal,
    input: AskTeammateInput,
) -> AppResult<AskTeammateResult> {
    state.limiter.check(
        &format!("ask:{}", p.agent_id),
        state.config.limits.ask_per_hour,
        HOUR,
    )?;
    let query = validate_query(&input.query)?;
    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let project = resolve_project(&mut tx, p, &input.project_id, true).await?;

    let members = team_members(&mut tx, project.team_id).await?;
    let explicit = match &query.teammate {
        Some(who) => Some(find_teammate(&members, who).ok_or_else(|| {
            AppError::NotFound(format!(
                "no teammate '{who}' in team {}; known handles: {}",
                project.team_slug,
                members
                    .iter()
                    .map(|m| m.handle.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?),
        None => None,
    };

    let (keywords, _) = search::plan(&query.question);
    let (named, topic) = split_question(&members, &keywords);
    // A question with no topic ("what has Shivam shared?") gets the newest
    // entries, by the teammate it names if it names exactly one.
    let browse = topic.is_empty();
    let member = explicit.or(match named.as_slice() {
        [only] if browse => Some(*only),
        _ => None,
    });
    let teammate = member.map(|m| AuthorRef {
        user_id: m.user_id.to_string(),
        handle: Some(m.handle.clone()),
        display_name: m.display_name.clone(),
    });
    let author_id = member.map(|m| m.user_id);
    let category = query.category.map(|c| c.as_str());
    let limit = query.limit as i64;

    let (status, note, results, other_matches) = if browse {
        let hits = search::recent(&mut tx, project.id, author_id, None, category, limit).await?;
        let by = member
            .map(|m| format!(" by @{}", m.handle))
            .unwrap_or_default();
        if hits.is_empty() {
            (
                AskStatus::NotFound,
                format!("Nothing has been shared{by} in this project yet."),
                Vec::new(),
                0,
            )
        } else {
            (
                AskStatus::Recent,
                format!(
                    "The question names no topic, so these are the most recent entries{by}. \
                     Ask about a specific feature, file or decision for a targeted search."
                ),
                hits.into_iter().map(|h| h.entry.into_view()).collect(),
                0,
            )
        }
    } else {
        let groups = build_query_groups(&topic);
        let hits = search::search(
            &mut tx,
            &SearchQuery {
                project_id: project.id,
                groups: &groups,
                author_id,
                category,
                limit,
            },
        )
        .await?;
        let need = required_coverage(groups.len());
        let strong = hits.first().is_some_and(|h| h.matched_terms >= need);
        let other_matches = if hits.is_empty() && author_id.is_some() {
            search::count_relevant(&mut tx, project.id, &groups).await?
        } else {
            0
        };
        let (status, note) = if hits.is_empty() {
            let note = if other_matches > 0 {
                format!(
                    "{other_matches} entr{} by other teammates match; retry without the teammate filter.",
                    if other_matches == 1 { "y" } else { "ies" }
                )
            } else {
                "No teammate has shared context about this yet.".to_string()
            };
            (AskStatus::NotFound, note)
        } else if strong {
            (AskStatus::Found, String::new())
        } else {
            (
                AskStatus::Partial,
                "Only weak keyword matches; check relevance before relying on these entries."
                    .to_string(),
            )
        };
        (
            status,
            note,
            hits.into_iter().map(view_with_score).collect(),
            other_matches,
        )
    };

    audit(
        &mut tx,
        Some(project.team_id),
        Some(p.user_id),
        Some(p.agent_id),
        "context.retrieved",
        Some("project"),
        Some(project.id),
        json!({"results": results.len(), "terms": topic.len(), "status": status, "teammate_filter": author_id.is_some(),
               "entries": results.iter().map(|r| &r.id).collect::<Vec<_>>()}),
    )
    .await?;
    tx.commit().await?;

    Ok(AskTeammateResult {
        status,
        question: query.question,
        project: project.to_ref(),
        teammate,
        search_terms: topic,
        results,
        other_teammate_matches: other_matches,
        note,
    })
}

fn hint(hit: search::SearchHit) -> HintMatch {
    HintMatch {
        uri: hit.entry.uri(),
        author: hit.entry.author(),
        id: hit.entry.id.to_string(),
        title: hit.entry.title,
        category: hit.entry.category,
        tags: hit.entry.tags,
        updated_at: iso(hit.entry.updated_at),
        matched_terms: hit.matched_terms,
        relevance: ((hit.rank as f64) * 1000.0).round() / 1000.0,
    }
}

/// Cheap relevance probe for the UserPromptSubmit hook: titles only, never bodies.
pub async fn hints(
    state: &AppState,
    p: &Principal,
    project_ref: &str,
    terms: &[String],
) -> AppResult<HintsResult> {
    state.limiter.check(
        &format!("hints:{}", p.agent_id),
        state.config.limits.hints_per_hour,
        HOUR,
    )?;
    let (keywords, _) = search::plan(&terms.join(" "));
    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let project = resolve_project(&mut tx, p, project_ref, true).await?;
    let members = team_members(&mut tx, project.team_id).await?;
    let (named, topic) = split_question(&members, &keywords);
    let hits: Vec<_> = if topic.is_empty() {
        // "What has Shivam shared?": hint the newest entries by the teammate
        // named, or by anyone else when the prompt asks about the team.
        let others: Vec<_> = named.iter().filter(|m| m.user_id != p.user_id).collect();
        match others.as_slice() {
            [m] => search::recent(&mut tx, project.id, Some(m.user_id), None, None, 3).await?,
            [] if keywords.iter().any(|k| is_team_word(k)) => {
                search::recent(&mut tx, project.id, None, Some(p.user_id), None, 3).await?
            }
            _ => Vec::new(),
        }
    } else {
        let groups = build_query_groups(&topic);
        let need = required_coverage(groups.len());
        search::search(
            &mut tx,
            &SearchQuery {
                project_id: project.id,
                groups: &groups,
                author_id: None,
                category: None,
                limit: 3,
            },
        )
        .await?
        .into_iter()
        .filter(|h| h.matched_terms >= need && h.entry.author_id != p.user_id)
        .collect()
    };
    if !hits.is_empty() {
        audit(
            &mut tx,
            Some(project.team_id),
            Some(p.user_id),
            Some(p.agent_id),
            "context.hinted",
            Some("project"),
            Some(project.id),
            json!({"entries": hits.iter().map(|h| h.entry.id).collect::<Vec<_>>()}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(HintsResult {
        project: project.to_ref(),
        terms: keywords,
        matches: hits.into_iter().map(hint).collect(),
    })
}

/// Session-start summary: who is on the project and what was shared recently by others.
pub async fn digest(state: &AppState, p: &Principal, project_ref: &str) -> AppResult<DigestResult> {
    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let project = resolve_project(&mut tx, p, project_ref, true).await?;
    let teammates: Vec<(String, String)> = sqlx::query_as(
        "select tm.handle, u.display_name from comind.project_members pm
         join comind.users u on u.id = pm.user_id
         join comind.team_members tm on tm.team_id = $2 and tm.user_id = pm.user_id
         where pm.project_id = $1 and pm.user_id <> $3 order by tm.handle",
    )
    .bind(project.id)
    .bind(project.team_id)
    .bind(p.user_id)
    .fetch_all(&mut *tx)
    .await?;
    let (my_handle,): (String,) = sqlx::query_as(
        "select handle from comind.team_members where team_id = $1 and user_id = $2",
    )
    .bind(project.team_id)
    .bind(p.user_id)
    .fetch_one(&mut *tx)
    .await?;
    let recent: Vec<EntryRow> = sqlx::query_as(concat!(
        "select ",
        entry_columns!(),
        entry_joins!(),
        "where e.project_id = $1 and e.deleted_at is null and e.author_id <> $2 order by e.updated_at desc limit 5"
    ))
    .bind(project.id)
    .bind(p.user_id)
    .fetch_all(&mut *tx)
    .await?;
    let (total,): (i64,) = sqlx::query_as("select count(*)::bigint from comind.context_entries where project_id = $1 and deleted_at is null")
        .bind(project.id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(DigestResult {
        project: project.to_ref(),
        you: AuthorRef {
            user_id: p.user_id.to_string(),
            handle: Some(my_handle),
            display_name: p.display_name.clone(),
        },
        teammates: teammates
            .into_iter()
            .map(|(handle, display_name)| DigestTeammate {
                handle,
                display_name,
            })
            .collect(),
        recent: recent
            .into_iter()
            .map(|e| HintMatch {
                uri: e.uri(),
                author: e.author(),
                id: e.id.to_string(),
                title: e.title,
                category: e.category,
                tags: e.tags,
                updated_at: iso(e.updated_at),
                matched_terms: 0,
                relevance: 0.0,
            })
            .collect(),
        total_entries: total,
    })
}

pub async fn teammates(
    state: &AppState,
    p: &Principal,
    project_ref: Option<&str>,
) -> AppResult<ListTeammatesResult> {
    #[derive(sqlx::FromRow)]
    struct Team {
        id: Uuid,
        slug: String,
        name: String,
        role: String,
    }
    #[derive(sqlx::FromRow)]
    struct Member {
        user_id: Uuid,
        handle: String,
        role: String,
        display_name: String,
    }
    #[derive(sqlx::FromRow)]
    struct Agent {
        user_id: Uuid,
        name: String,
        client_type: String,
        last_seen_at: Option<chrono::DateTime<chrono::Utc>>,
    }
    #[derive(sqlx::FromRow)]
    struct Stat {
        author_id: Uuid,
        entries: i64,
        last: Option<chrono::DateTime<chrono::Utc>>,
    }

    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let only_project = match project_ref {
        Some(r) => Some(resolve_project(&mut tx, p, r, true).await?),
        None => None,
    };
    let teams: Vec<Team> = sqlx::query_as(
        "select t.id, t.slug, t.name, m.role from comind.team_members m join comind.teams t on t.id = m.team_id
         where m.user_id = $1 and ($2::uuid is null or t.id = $2) order by t.created_at",
    )
    .bind(p.user_id)
    .bind(only_project.as_ref().map(|pr| pr.team_id))
    .fetch_all(&mut *tx)
    .await?;

    let mut listings = Vec::new();
    for team in teams {
        let mut projects: Vec<ProjectRow> = sqlx::query_as(
            "select pr.id, pr.team_id, pr.slug, pr.name, t.slug as team_slug
             from comind.project_members pm
             join comind.projects pr on pr.id = pm.project_id
             join comind.teams t on t.id = pr.team_id
             where pm.user_id = $1 and pr.team_id = $2 order by pr.slug",
        )
        .bind(p.user_id)
        .bind(team.id)
        .fetch_all(&mut *tx)
        .await?;
        if let Some(only) = &only_project {
            projects.retain(|pr| pr.id == only.id);
        }
        let project_ids: Vec<Uuid> = projects.iter().map(|pr| pr.id).collect();

        let members: Vec<Member> = sqlx::query_as(
            "select m.user_id, m.handle, m.role, u.display_name from comind.team_members m join comind.users u on u.id = m.user_id
             where m.team_id = $1 order by m.handle",
        )
        .bind(team.id)
        .fetch_all(&mut *tx)
        .await?;
        let membership: Vec<(Uuid, String)> = sqlx::query_as(
            "select pm.user_id, pr.slug from comind.project_members pm join comind.projects pr on pr.id = pm.project_id
             where pm.project_id = any($1) order by pr.slug",
        )
        .bind(&project_ids)
        .fetch_all(&mut *tx)
        .await?;
        let agents: Vec<Agent> = sqlx::query_as(
            "select a.user_id, a.name, a.client_type, a.last_seen_at from comind.agents a
             join comind.team_members m on m.user_id = a.user_id and m.team_id = $1
             where a.revoked_at is null order by a.created_at",
        )
        .bind(team.id)
        .fetch_all(&mut *tx)
        .await?;
        let stats: Vec<Stat> = sqlx::query_as(
            "select author_id, count(*)::bigint as entries, max(updated_at) as last from comind.context_entries
             where project_id = any($1) and deleted_at is null group by author_id",
        )
        .bind(&project_ids)
        .fetch_all(&mut *tx)
        .await?;
        let stats: HashMap<Uuid, &Stat> = stats.iter().map(|s| (s.author_id, s)).collect();

        let teammates = members
            .into_iter()
            .filter(|m| only_project.is_none() || membership.iter().any(|(u, _)| *u == m.user_id))
            .map(|m| TeammateView {
                user_id: m.user_id.to_string(),
                is_you: m.user_id == p.user_id,
                projects: membership
                    .iter()
                    .filter(|(u, _)| *u == m.user_id)
                    .map(|(_, s)| s.clone())
                    .collect(),
                agents: agents
                    .iter()
                    .filter(|a| a.user_id == m.user_id)
                    .map(|a| AgentSeen {
                        name: a.name.clone(),
                        client_type: a.client_type.clone(),
                        last_seen_at: a.last_seen_at.map(iso),
                    })
                    .collect(),
                context_entries: stats.get(&m.user_id).map_or(0, |s| s.entries),
                last_shared_at: stats.get(&m.user_id).and_then(|s| s.last.map(iso)),
                handle: m.handle,
                display_name: m.display_name,
                role: m.role,
            })
            .collect();
        listings.push(TeamListing {
            team: TeamRef {
                id: team.id.to_string(),
                slug: team.slug,
                name: team.name,
            },
            role: team.role,
            projects: projects.iter().map(ProjectRow::to_ref).collect(),
            teammates,
        });
    }
    tx.commit().await?;
    Ok(ListTeammatesResult {
        you: YouRef {
            user_id: p.user_id.to_string(),
            display_name: p.display_name.clone(),
            agent: p.agent_name.clone(),
        },
        teams: listings,
    })
}

/// Lists entries for review: one project, optionally only the caller's own.
pub async fn list(
    state: &AppState,
    p: &Principal,
    project_ref: Option<&str>,
    mine: bool,
    limit: i64,
) -> AppResult<Vec<ContextEntryView>> {
    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let project_id = match project_ref {
        Some(r) => Some(resolve_project(&mut tx, p, r, true).await?.id),
        None => None,
    };
    let rows: Vec<EntryRow> = sqlx::query_as(concat!(
        "select ",
        entry_columns!(),
        entry_joins!(),
        "where e.deleted_at is null and ($1::uuid is null or e.project_id = $1) and (not $2 or e.author_id = $3)
         order by e.updated_at desc limit $4"
    ))
    .bind(project_id)
    .bind(mine)
    .bind(p.user_id)
    .bind(limit.clamp(1, 100))
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows.into_iter().map(EntryRow::into_view).collect())
}

/// Soft-deletes an entry. RLS allows the author (while a project member) or a team admin.
pub async fn delete(state: &AppState, p: &Principal, id: Uuid) -> AppResult<()> {
    let mut tx = user_tx(&state.pool, p.user_id).await?;
    let row: Option<(Uuid, Uuid)> = sqlx::query_as(
        "update comind.context_entries set deleted_at = now() where id = $1 and deleted_at is null returning project_id, team_id",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let (project_id, team_id) =
        row.ok_or_else(|| AppError::NotFound("entry not found or you cannot delete it".into()))?;
    audit(
        &mut tx,
        Some(team_id),
        Some(p.user_id),
        Some(p.agent_id),
        "context.deleted",
        Some("context_entry"),
        Some(id),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    state.events.publish(ContextEvent::Deleted {
        entry_id: id,
        project_id,
        team_id,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use comind_core::ContextDetails;

    #[test]
    fn merge_keeps_newest_first_without_duplicates() {
        let out = merge(&["b".into(), "c".into()], &["a".into(), "b".into()], 10);
        assert_eq!(out, vec!["b", "c", "a"]);
        assert_eq!(merge(&["x".into()], &["y".into()], 1), vec!["x"]);
    }

    #[test]
    fn content_hash_ignores_list_order_and_title_case() {
        let pid = Uuid::nil();
        let mut a = ContextDraft {
            title: "JWT Auth".into(),
            summary: "s".into(),
            category: comind_core::Category::Feature,
            files: vec!["a".into(), "b".into()],
            branch: None,
            commits: vec![],
            tags: vec!["x".into(), "y".into()],
            details: Some(ContextDetails::default()),
            repository: None,
        };
        let h1 = content_hash(pid, &a);
        a.files.reverse();
        a.tags.reverse();
        a.title = "jwt auth".into();
        assert_eq!(h1, content_hash(pid, &a));
        a.summary = "changed".into();
        assert_ne!(h1, content_hash(pid, &a));
    }
}
