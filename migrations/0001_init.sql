-- CoMind initial schema.
--
-- Everything lives in the `comind` schema, which is not exposed through the
-- Supabase Data API. Authenticated server requests run inside a transaction
-- that executes `SET LOCAL ROLE comind_app` and sets `comind.user_id`, so the
-- row-level security policies below enforce team and project isolation in the
-- database itself.

create schema if not exists comind;

-- ---------------------------------------------------------------------------
-- Role used for every authenticated request
-- ---------------------------------------------------------------------------
do $$
begin
  create role comind_app nologin;
exception
  when duplicate_object or unique_violation then null;
end
$$;

do $$
begin
  execute format('grant comind_app to %I', current_user);
exception
  when others then raise notice 'could not grant comind_app to %: %', current_user, sqlerrm;
end
$$;

grant usage on schema comind to comind_app;
revoke all on schema comind from public;

do $$
begin
  if exists (select 1 from pg_roles where rolname = 'anon') then
    execute 'revoke all on schema comind from anon';
  end if;
  if exists (select 1 from pg_roles where rolname = 'authenticated') then
    execute 'revoke all on schema comind from authenticated';
  end if;
end
$$;

-- ---------------------------------------------------------------------------
-- Tables
-- ---------------------------------------------------------------------------
create table comind.users (
  id uuid primary key default gen_random_uuid(),
  display_name text not null check (char_length(display_name) between 1 and 80),
  email text check (email is null or char_length(email) <= 200),
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table comind.teams (
  id uuid primary key default gen_random_uuid(),
  name text not null check (char_length(name) between 1 and 80),
  slug text not null unique check (slug ~ '^[a-z0-9]([a-z0-9-]{0,62}[a-z0-9])?$'),
  created_by uuid references comind.users (id) on delete set null,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);

create table comind.team_members (
  team_id uuid not null references comind.teams (id) on delete cascade,
  user_id uuid not null references comind.users (id) on delete cascade,
  role text not null default 'member' check (role in ('owner', 'admin', 'member')),
  handle text not null check (handle ~ '^[a-z0-9]([a-z0-9-]{0,62}[a-z0-9])?$'),
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  primary key (team_id, user_id),
  unique (team_id, handle)
);
create index team_members_user_idx on comind.team_members (user_id);

create table comind.projects (
  id uuid primary key default gen_random_uuid(),
  team_id uuid not null references comind.teams (id) on delete cascade,
  slug text not null check (slug ~ '^[a-z0-9]([a-z0-9-]{0,62}[a-z0-9])?$'),
  name text not null check (char_length(name) between 1 and 80),
  description text check (description is null or char_length(description) <= 500),
  created_by uuid references comind.users (id) on delete set null,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  unique (team_id, slug),
  unique (id, team_id)
);

create table comind.project_members (
  project_id uuid not null references comind.projects (id) on delete cascade,
  user_id uuid not null references comind.users (id) on delete cascade,
  role text not null default 'member' check (role in ('maintainer', 'member')),
  added_by uuid references comind.users (id) on delete set null,
  created_at timestamptz not null default now(),
  primary key (project_id, user_id)
);
create index project_members_user_idx on comind.project_members (user_id);

-- One registration per agent install. Only the SHA-256 of the token is stored.
create table comind.agents (
  id uuid primary key default gen_random_uuid(),
  user_id uuid not null references comind.users (id) on delete cascade,
  name text not null check (char_length(name) between 1 and 80),
  client_type text not null check (client_type in ('claude-code', 'codex', 'cursor', 'gemini-cli', 'other')),
  token_hash text not null unique,
  token_prefix text not null,
  last_seen_at timestamptz,
  revoked_at timestamptz,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now()
);
create index agents_user_idx on comind.agents (user_id);

create table comind.invite_codes (
  id uuid primary key default gen_random_uuid(),
  team_id uuid not null references comind.teams (id) on delete cascade,
  code_hash text not null unique,
  project_ids uuid[] not null default '{}',
  role text not null default 'member' check (role in ('admin', 'member')),
  max_uses integer not null default 10 check (max_uses between 1 and 1000),
  use_count integer not null default 0 check (use_count >= 0),
  expires_at timestamptz not null,
  revoked_at timestamptz,
  created_by uuid references comind.users (id) on delete set null,
  created_at timestamptz not null default now()
);
create index invite_codes_team_idx on comind.invite_codes (team_id);

create table comind.context_entries (
  id uuid primary key default gen_random_uuid(),
  team_id uuid not null,
  project_id uuid not null,
  author_id uuid not null references comind.users (id) on delete cascade,
  agent_id uuid references comind.agents (id) on delete set null,
  title text not null check (char_length(title) between 1 and 200),
  summary text not null check (char_length(summary) between 1 and 8000),
  category text not null check (category in ('feature', 'architecture', 'decision', 'bugfix', 'api', 'refactor', 'finding', 'status', 'other')),
  details jsonb not null default '{}'::jsonb,
  files text[] not null default '{}',
  branch text check (branch is null or char_length(branch) <= 200),
  commits text[] not null default '{}',
  tags text[] not null default '{}',
  repository text check (repository is null or char_length(repository) <= 300),
  content_hash text not null,
  title_key text not null,
  version integer not null default 1 check (version >= 1),
  redaction_count integer not null default 0,
  flagged boolean not null default false,
  flag_reasons text[] not null default '{}',
  search_vector tsvector,
  created_at timestamptz not null default now(),
  updated_at timestamptz not null default now(),
  deleted_at timestamptz,
  -- Composite key guarantees an entry's team always matches its project's team.
  foreign key (project_id, team_id) references comind.projects (id, team_id) on delete cascade
);
create unique index context_entries_project_hash_uq on comind.context_entries (project_id, content_hash) where deleted_at is null;
create index context_entries_search_idx on comind.context_entries using gin (search_vector);
create index context_entries_recent_idx on comind.context_entries (project_id, updated_at desc) where deleted_at is null;
create index context_entries_title_idx on comind.context_entries (project_id, author_id, title_key) where deleted_at is null;
create index context_entries_tags_idx on comind.context_entries using gin (tags);

-- Audit trail. Never stores raw questions, prompts or secrets.
create table comind.audit_logs (
  id bigint generated always as identity primary key,
  team_id uuid references comind.teams (id) on delete cascade,
  actor_user_id uuid references comind.users (id) on delete set null,
  agent_id uuid references comind.agents (id) on delete set null,
  action text not null,
  target_type text,
  target_id uuid,
  metadata jsonb not null default '{}'::jsonb,
  created_at timestamptz not null default now()
);
create index audit_logs_team_idx on comind.audit_logs (team_id, created_at desc);

-- ---------------------------------------------------------------------------
-- Triggers
-- ---------------------------------------------------------------------------
create or replace function comind.set_updated_at() returns trigger
language plpgsql set search_path = '' as $$
begin
  new.updated_at := now();
  return new;
end
$$;

create trigger users_updated_at before update on comind.users for each row execute function comind.set_updated_at();
create trigger teams_updated_at before update on comind.teams for each row execute function comind.set_updated_at();
create trigger team_members_updated_at before update on comind.team_members for each row execute function comind.set_updated_at();
create trigger projects_updated_at before update on comind.projects for each row execute function comind.set_updated_at();
create trigger agents_updated_at before update on comind.agents for each row execute function comind.set_updated_at();
create trigger context_entries_updated_at before update on comind.context_entries for each row execute function comind.set_updated_at();

-- Weighted search document: title and tags > summary > details > file paths.
create or replace function comind.context_entries_search_vector() returns trigger
language plpgsql set search_path = '' as $$
begin
  new.search_vector :=
    setweight(to_tsvector('english'::regconfig, coalesce(new.title, '')), 'A') ||
    setweight(to_tsvector('english'::regconfig, array_to_string(new.tags, ' ') || ' ' || new.category), 'A') ||
    setweight(to_tsvector('english'::regconfig, coalesce(new.summary, '')), 'B') ||
    setweight(to_tsvector('english'::regconfig, coalesce((
      select string_agg(v #>> '{}', ' ')
      from jsonb_path_query(new.details, 'strict $.**') as v
      where jsonb_typeof(v) = 'string'
    ), '')), 'C') ||
    setweight(to_tsvector('english'::regconfig, regexp_replace(array_to_string(new.files, ' '), '[/._-]+', ' ', 'g')), 'D');
  return new;
end
$$;

create trigger context_entries_search before insert or update of title, summary, tags, category, details, files
  on comind.context_entries for each row execute function comind.context_entries_search_vector();

-- ---------------------------------------------------------------------------
-- Authorization helpers (SECURITY DEFINER so policies can consult membership
-- tables without recursing into their own RLS).
-- ---------------------------------------------------------------------------
create or replace function comind.current_user_id() returns uuid
language sql stable set search_path = '' as $$
  select nullif(current_setting('comind.user_id', true), '')::uuid
$$;

create or replace function comind.is_team_member(p_team_id uuid) returns boolean
language sql stable security definer set search_path = '' as $$
  select exists (
    select 1 from comind.team_members m
    where m.team_id = p_team_id and m.user_id = comind.current_user_id()
  )
$$;

create or replace function comind.is_team_admin(p_team_id uuid) returns boolean
language sql stable security definer set search_path = '' as $$
  select exists (
    select 1 from comind.team_members m
    where m.team_id = p_team_id and m.user_id = comind.current_user_id() and m.role in ('owner', 'admin')
  )
$$;

create or replace function comind.project_team(p_project_id uuid) returns uuid
language sql stable security definer set search_path = '' as $$
  select p.team_id from comind.projects p where p.id = p_project_id
$$;

create or replace function comind.is_project_member(p_project_id uuid) returns boolean
language sql stable security definer set search_path = '' as $$
  select exists (
    select 1 from comind.project_members pm
    where pm.project_id = p_project_id and pm.user_id = comind.current_user_id()
  )
$$;

-- Team owners/admins, project maintainers and the project's creator may manage membership.
create or replace function comind.can_manage_project(p_project_id uuid) returns boolean
language sql stable security definer set search_path = '' as $$
  select exists (
    select 1
    from comind.projects p
    join comind.team_members tm on tm.team_id = p.team_id and tm.user_id = comind.current_user_id()
    left join comind.project_members pm on pm.project_id = p.id and pm.user_id = tm.user_id
    where p.id = p_project_id
      and (tm.role in ('owner', 'admin') or pm.role = 'maintainer' or p.created_by = tm.user_id)
  )
$$;

create or replace function comind.shares_team_with(p_user_id uuid) returns boolean
language sql stable security definer set search_path = '' as $$
  select exists (
    select 1
    from comind.team_members a
    join comind.team_members b on a.team_id = b.team_id
    where a.user_id = comind.current_user_id() and b.user_id = p_user_id
  )
$$;

create or replace function comind.is_user_in_project_team(p_user_id uuid, p_project_id uuid) returns boolean
language sql stable security definer set search_path = '' as $$
  select exists (
    select 1
    from comind.projects p
    join comind.team_members m on m.team_id = p.team_id
    where p.id = p_project_id and m.user_id = p_user_id
  )
$$;

revoke all on all functions in schema comind from public;
grant execute on all functions in schema comind to comind_app;

-- ---------------------------------------------------------------------------
-- Row-level security
-- ---------------------------------------------------------------------------
alter table comind.users enable row level security;
alter table comind.teams enable row level security;
alter table comind.team_members enable row level security;
alter table comind.projects enable row level security;
alter table comind.project_members enable row level security;
alter table comind.agents enable row level security;
alter table comind.invite_codes enable row level security;
alter table comind.context_entries enable row level security;
alter table comind.audit_logs enable row level security;

create policy users_select on comind.users for select to comind_app
  using (id = comind.current_user_id() or comind.shares_team_with(id));
create policy users_update on comind.users for update to comind_app
  using (id = comind.current_user_id()) with check (id = comind.current_user_id());

create policy teams_select on comind.teams for select to comind_app
  using (comind.is_team_member(id));

create policy team_members_select on comind.team_members for select to comind_app
  using (comind.is_team_member(team_id));

create policy projects_select on comind.projects for select to comind_app
  using (comind.is_project_member(id) or comind.is_team_admin(team_id) or created_by = comind.current_user_id());
create policy projects_insert on comind.projects for insert to comind_app
  with check (comind.is_team_member(team_id) and created_by = comind.current_user_id());

create policy project_members_select on comind.project_members for select to comind_app
  using (comind.is_project_member(project_id) or comind.is_team_admin(comind.project_team(project_id)));
create policy project_members_insert on comind.project_members for insert to comind_app
  with check (comind.can_manage_project(project_id) and comind.is_user_in_project_team(user_id, project_id));
create policy project_members_delete on comind.project_members for delete to comind_app
  using (comind.can_manage_project(project_id));

create policy agents_select on comind.agents for select to comind_app
  using (user_id = comind.current_user_id() or comind.shares_team_with(user_id));
create policy agents_update on comind.agents for update to comind_app
  using (user_id = comind.current_user_id()) with check (user_id = comind.current_user_id());

create policy invites_select on comind.invite_codes for select to comind_app
  using (comind.is_team_admin(team_id));
create policy invites_insert on comind.invite_codes for insert to comind_app
  with check (comind.is_team_admin(team_id) and created_by = comind.current_user_id());
create policy invites_update on comind.invite_codes for update to comind_app
  using (comind.is_team_admin(team_id)) with check (comind.is_team_admin(team_id));

create policy context_select on comind.context_entries for select to comind_app
  using (comind.is_project_member(project_id));
create policy context_insert on comind.context_entries for insert to comind_app
  with check (author_id = comind.current_user_id() and comind.is_project_member(project_id));
create policy context_update on comind.context_entries for update to comind_app
  using ((author_id = comind.current_user_id() and comind.is_project_member(project_id)) or comind.is_team_admin(team_id))
  with check ((author_id = comind.current_user_id() and comind.is_project_member(project_id)) or comind.is_team_admin(team_id));

create policy audit_insert on comind.audit_logs for insert to comind_app
  with check (actor_user_id = comind.current_user_id() and (team_id is null or comind.is_team_member(team_id)));
create policy audit_select on comind.audit_logs for select to comind_app
  using (comind.is_team_admin(team_id) or actor_user_id = comind.current_user_id());

-- ---------------------------------------------------------------------------
-- Privileges for comind_app (column-level where it matters)
-- ---------------------------------------------------------------------------
grant select on comind.users to comind_app;
grant update (display_name, email) on comind.users to comind_app;
grant select on comind.teams, comind.team_members to comind_app;
grant select, insert on comind.projects to comind_app;
grant select, insert, delete on comind.project_members to comind_app;
-- token_hash / token_prefix are deliberately not readable by request code.
grant select (id, user_id, name, client_type, last_seen_at, revoked_at, created_at, updated_at) on comind.agents to comind_app;
grant update (revoked_at, last_seen_at) on comind.agents to comind_app;
grant select, insert on comind.invite_codes to comind_app;
grant update (revoked_at) on comind.invite_codes to comind_app;
grant select, insert on comind.context_entries to comind_app;
grant update (title, summary, category, details, files, branch, commits, tags, repository, content_hash, title_key,
              version, redaction_count, flagged, flag_reasons, agent_id, deleted_at)
  on comind.context_entries to comind_app;
grant select, insert on comind.audit_logs to comind_app;
grant usage on all sequences in schema comind to comind_app;
