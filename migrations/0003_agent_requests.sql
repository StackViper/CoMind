-- CoMind 0003: live requests between teammates' agents.
--
-- A developer's agent asks a teammate's agent something directly. The
-- teammate's watcher (or the teammate) answers, holds the answer for its
-- owner's approval, or declines. Only the two people involved can see a
-- request, and only the recipient can answer it.

create or replace function comind.is_user_in_team(p_user_id uuid, p_team_id uuid) returns boolean
language sql stable security definer set search_path = '' as $$
  select exists (
    select 1 from comind.team_members m
    where m.team_id = p_team_id and m.user_id = p_user_id
  )
$$;

create table comind.agent_requests (
  id uuid primary key default gen_random_uuid(),
  team_id uuid not null references comind.teams (id) on delete cascade,
  project_id uuid references comind.projects (id) on delete set null,
  from_user uuid not null references comind.users (id) on delete cascade,
  from_agent uuid references comind.agents (id) on delete set null,
  to_user uuid not null references comind.users (id) on delete cascade,
  question text not null check (char_length(question) between 1 and 4000),
  context text check (context is null or char_length(context) <= 8000),
  status text not null default 'open'
    check (status in ('open', 'pending_approval', 'answered', 'declined')),
  -- An answer held for the recipient's approval; never shown to the sender.
  draft text check (draft is null or char_length(draft) <= 16000),
  approval_reason text check (approval_reason is null or char_length(approval_reason) <= 1000),
  answer text check (answer is null or char_length(answer) <= 16000),
  answered_by_agent uuid references comind.agents (id) on delete set null,
  redaction_count integer not null default 0,
  flagged boolean not null default false,
  flag_reasons text[] not null default '{}',
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  answered_at timestamptz,
  check (from_user <> to_user)
);
create index agent_requests_inbox_idx on comind.agent_requests (to_user, status, created_at desc);
create index agent_requests_sent_idx on comind.agent_requests (from_user, created_at desc);
create trigger agent_requests_updated_at before update on comind.agent_requests
  for each row execute function comind.set_updated_at();

revoke all on function comind.is_user_in_team(uuid, uuid) from public;
grant execute on function comind.is_user_in_team(uuid, uuid) to comind_app;

alter table comind.agent_requests enable row level security;

create policy requests_select on comind.agent_requests for select to comind_app
  using ((from_user = comind.current_user_id() or to_user = comind.current_user_id())
         and comind.is_team_member(team_id));
create policy requests_insert on comind.agent_requests for insert to comind_app
  with check (from_user = comind.current_user_id()
              and comind.is_team_member(team_id)
              and comind.is_user_in_team(to_user, team_id)
              and (project_id is null
                   or (comind.is_project_member(project_id) and comind.project_team(project_id) = team_id)));
create policy requests_update on comind.agent_requests for update to comind_app
  using (to_user = comind.current_user_id() and comind.is_team_member(team_id))
  with check (to_user = comind.current_user_id() and comind.is_team_member(team_id));

grant select on comind.agent_requests to comind_app;
grant insert (team_id, project_id, from_user, from_agent, to_user, question, context,
              redaction_count, flagged, flag_reasons)
  on comind.agent_requests to comind_app;
-- Recipients change only the answer side; the question, sender and team stay fixed.
grant update (status, draft, approval_reason, answer, answered_by_agent, answered_at,
              redaction_count, flagged, flag_reasons)
  on comind.agent_requests to comind_app;
