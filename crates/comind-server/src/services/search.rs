//! PostgreSQL full-text search over context entries.
//!
//! This is the seam for future retrieval strategies (embeddings / pgvector,
//! hybrid ranking): callers only depend on `SearchQuery` → `Vec<SearchHit>`.

use comind_core::keywords::{build_query_groups, extract_keywords};
use comind_core::limits::HINT_TERMS;
use sqlx::PgConnection;
use uuid::Uuid;

use super::EntryRow;
use crate::{entry_columns, entry_joins};

pub struct SearchQuery<'a> {
    pub project_id: Uuid,
    /// Sanitised tsquery groups from `build_query_groups`.
    pub groups: &'a [String],
    pub author_id: Option<Uuid>,
    pub category: Option<&'a str>,
    pub limit: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SearchHit {
    #[sqlx(flatten)]
    pub entry: EntryRow,
    pub rank: f32,
    pub matched_terms: i32,
}

/// Question → (keywords, tsquery groups). Never trusts client-built queries.
pub fn plan(question: &str) -> (Vec<String>, Vec<String>) {
    let keywords = extract_keywords(question, HINT_TERMS);
    let groups = build_query_groups(&keywords);
    (keywords, groups)
}

/// Minimum number of keyword groups a hit must match to count as relevant.
pub fn required_coverage(groups: usize) -> i32 {
    groups.min(2) as i32
}

pub async fn search(
    conn: &mut PgConnection,
    q: &SearchQuery<'_>,
) -> Result<Vec<SearchHit>, sqlx::Error> {
    if q.groups.is_empty() {
        return Ok(Vec::new());
    }
    let tsquery = q.groups.join(" | ");
    sqlx::query_as(concat!(
        "select ",
        entry_columns!(),
        ", ts_rank_cd(e.search_vector, to_tsquery('english', $2), 32) as rank,
           (select count(*)::int from unnest($3::text[]) g where e.search_vector @@ to_tsquery('english', g)) as matched_terms",
        entry_joins!(),
        "where e.project_id = $1 and e.deleted_at is null
           and e.search_vector @@ to_tsquery('english', $2)
           and ($4::uuid is null or e.author_id = $4)
           and ($5::text is null or e.category = $5)
         order by matched_terms desc, rank desc, e.updated_at desc
         limit $6"
    ))
    .bind(q.project_id)
    .bind(tsquery)
    .bind(q.groups)
    .bind(q.author_id)
    .bind(q.category)
    .bind(q.limit)
    .fetch_all(conn)
    .await
}

/// Newest entries, for questions that name no topic ("what has Shivam shared?").
/// Hits carry no rank or matched terms.
pub async fn recent(
    conn: &mut PgConnection,
    project_id: Uuid,
    author_id: Option<Uuid>,
    exclude_author: Option<Uuid>,
    category: Option<&str>,
    limit: i64,
) -> Result<Vec<SearchHit>, sqlx::Error> {
    sqlx::query_as(concat!(
        "select ",
        entry_columns!(),
        ", 0::real as rank, 0::int as matched_terms",
        entry_joins!(),
        "where e.project_id = $1 and e.deleted_at is null
           and ($2::uuid is null or e.author_id = $2)
           and ($3::uuid is null or e.author_id <> $3)
           and ($4::text is null or e.category = $4)
         order by e.updated_at desc
         limit $5"
    ))
    .bind(project_id)
    .bind(author_id)
    .bind(exclude_author)
    .bind(category)
    .bind(limit)
    .fetch_all(conn)
    .await
}

/// Number of entries matching at least the required coverage (used for "others have matches" hints).
pub async fn count_relevant(
    conn: &mut PgConnection,
    project_id: Uuid,
    groups: &[String],
) -> Result<i64, sqlx::Error> {
    if groups.is_empty() {
        return Ok(0);
    }
    let (count,): (i64,) = sqlx::query_as(
        "select count(*)::bigint from comind.context_entries e
         where e.project_id = $1 and e.deleted_at is null
           and (select count(*) from unnest($2::text[]) g where e.search_vector @@ to_tsquery('english', g)) >= $3",
    )
    .bind(project_id)
    .bind(groups)
    .bind(required_coverage(groups.len()))
    .fetch_one(conn)
    .await?;
    Ok(count)
}
