-- CoMind 0002: removing team members (offboarding a person or a lost machine).
--
-- Owners and admins remove members, only owners remove admins, owners cannot be
-- removed and nobody removes themselves. Removal also drops the person's project
-- memberships in that team and, once they belong to no team at all, revokes
-- their agent tokens. Context they shared stays with the team.

create or replace function comind.is_team_owner(p_team_id uuid) returns boolean
language sql stable security definer set search_path = '' as $$
  select exists (
    select 1 from comind.team_members m
    where m.team_id = p_team_id and m.user_id = comind.current_user_id() and m.role = 'owner'
  )
$$;

-- Project access now also requires membership of the project's team, so a
-- project_members row can never outlive team membership.
create or replace function comind.is_project_member(p_project_id uuid) returns boolean
language sql stable security definer set search_path = '' as $$
  select exists (
    select 1
    from comind.project_members pm
    join comind.projects p on p.id = pm.project_id
    join comind.team_members tm on tm.team_id = p.team_id and tm.user_id = pm.user_id
    where pm.project_id = p_project_id and pm.user_id = comind.current_user_id()
  )
$$;

create or replace function comind.on_team_member_removed() returns trigger
language plpgsql security definer set search_path = '' as $$
begin
  delete from comind.project_members pm
  using comind.projects p
  where p.id = pm.project_id and p.team_id = old.team_id and pm.user_id = old.user_id;
  if not exists (select 1 from comind.team_members m where m.user_id = old.user_id) then
    update comind.agents set revoked_at = now() where user_id = old.user_id and revoked_at is null;
  end if;
  return old;
end;
$$;

create trigger team_members_removed after delete on comind.team_members
  for each row execute function comind.on_team_member_removed();

revoke all on function comind.is_team_owner(uuid) from public;
revoke all on function comind.on_team_member_removed() from public;
grant execute on function comind.is_team_owner(uuid) to comind_app;

create policy team_members_delete on comind.team_members for delete to comind_app
  using (
    user_id <> comind.current_user_id()
    and (
      (role = 'member' and comind.is_team_admin(team_id))
      or (role = 'admin' and comind.is_team_owner(team_id))
    )
  );
grant delete on comind.team_members to comind_app;
