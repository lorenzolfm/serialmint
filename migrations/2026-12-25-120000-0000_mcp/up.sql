ALTER TYPE admin_auth_kind ADD VALUE 'create_mcp_token';

ALTER DOMAIN admin_permission_method
  DROP CONSTRAINT admin_permission_method_of_a_permissioned_rpc;

ALTER DOMAIN admin_permission_method
  ADD CONSTRAINT admin_permission_method_of_a_permissioned_rpc CHECK (VALUE IN (
    '/cashu_mint.admin.v1.AdminService/GrantPermission',
    '/cashu_mint.admin.v1.AdminService/RevokePermission',
    '/cashu_mint.admin.v1.AdminService/ListPermissions',
    '/cashu_mint.admin.v1.AdminService/SetCronEnabled',
    '/cashu_mint.admin.v1.AdminService/ListCrons',
    '/cashu_mint.admin.v1.AdminService/RotateKeyset',
    '/cashu_mint.admin.v1.AdminService/ListPendingMelts',
    '/cashu_mint.admin.v1.AdminService/ReconcileStuckMelt',
    '/cashu_mint.admin.v1.AdminService/ListDeadMessages',
    '/cashu_mint.admin.v1.AdminService/ReviveMessage',
    '/cashu_mint.admin.v1.AdminService/DismissMessage',
    '/cashu_mint.admin.v1.AdminService/ListKeysets',
    '/cashu_mint.admin.v1.AdminService/ListAdminLogs',
    '/cashu_mint.admin.v1.AdminService/ListAdmins',
    '/cashu_mint.admin.v1.AdminService/ResolvePendingMelt',
    '/cashu_mint.admin.v1.AdminService/GetSolvency',
    '/cashu_mint.admin.v1.AdminService/GetControls',
    '/cashu_mint.admin.v1.AdminService/SetControls',
    '/cashu_mint.admin.v1.AdminService/GetActivity',
    '/cashu_mint.admin.v1.AdminService/CreateMcpToken',
    '/cashu_mint.admin.v1.AdminService/ListMcpTokens',
    '/cashu_mint.admin.v1.AdminService/RevokeMcpToken',
    '/serialmint.admin.v1.AdminService/GrantPermission',
    '/serialmint.admin.v1.AdminService/RevokePermission',
    '/serialmint.admin.v1.AdminService/ListPermissions',
    '/serialmint.admin.v1.AdminService/SetCronEnabled',
    '/serialmint.admin.v1.AdminService/ListCrons',
    '/serialmint.admin.v1.AdminService/RotateKeyset',
    '/serialmint.admin.v1.AdminService/ListPendingMelts',
    '/serialmint.admin.v1.AdminService/ReconcileStuckMelt',
    '/serialmint.admin.v1.AdminService/ListDeadMessages',
    '/serialmint.admin.v1.AdminService/ReviveMessage',
    '/serialmint.admin.v1.AdminService/DismissMessage',
    '/serialmint.admin.v1.AdminService/ListKeysets',
    '/serialmint.admin.v1.AdminService/ListAdminLogs',
    '/serialmint.admin.v1.AdminService/ListAdmins',
    '/serialmint.admin.v1.AdminService/ResolvePendingMelt',
    '/serialmint.admin.v1.AdminService/GetSolvency',
    '/serialmint.admin.v1.AdminService/GetControls',
    '/serialmint.admin.v1.AdminService/SetControls',
    '/serialmint.admin.v1.AdminService/GetActivity',
    '/serialmint.admin.v1.AdminService/CreateMcpToken',
    '/serialmint.admin.v1.AdminService/ListMcpTokens',
    '/serialmint.admin.v1.AdminService/RevokeMcpToken'
  ));

CREATE DOMAIN mcp_token_name AS TEXT CONSTRAINT mcp_token_name_of_1_to_64_plain_characters CHECK (
  VALUE ~ '^[A-Za-z0-9][A-Za-z0-9 ._-]{0,63}$'
);

CREATE TABLE mcp_tokens (
  id INT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  public_id uuidv7 NOT NULL CONSTRAINT mcp_tokens_public_id_unique UNIQUE,
  name mcp_token_name NOT NULL,
  token_sha256 sha256 CONSTRAINT mcp_tokens_token_sha256_unique UNIQUE,
  created_at TIMESTAMPTZ NOT NULL,
  created_by_admin_user_id INT NOT NULL REFERENCES admin_users (id) ON DELETE RESTRICT,
  expires_at TIMESTAMPTZ NOT NULL,
  revoked_at TIMESTAMPTZ,
  revoked_by_admin_user_id INT REFERENCES admin_users (id) ON DELETE RESTRICT,
  CONSTRAINT mcp_tokens_revoked_without_its_token CHECK (
    (revoked_at IS NULL) = (token_sha256 IS NOT NULL)
  ),
  CONSTRAINT mcp_tokens_revoked_by_an_admin CHECK (
    (revoked_at IS NULL) = (revoked_by_admin_user_id IS NULL)
  ),
  CONSTRAINT mcp_tokens_revoked_after_created CHECK (revoked_at >= created_at),
  CONSTRAINT mcp_tokens_expire_within_30_days CHECK (
    expires_at > created_at AND expires_at <= created_at + INTERVAL '720 hours'
  )
);

CREATE UNIQUE INDEX mcp_tokens_name_unique_among_unrevoked
  ON mcp_tokens (name) WHERE revoked_at IS NULL;

CREATE DOMAIN mcp_tool AS TEXT CONSTRAINT mcp_tool_of_1_to_64_lowercase_characters CHECK (
  VALUE ~ '^[a-z][a-z0-9_]{0,63}$'
);

CREATE TABLE mcp_calls (
  id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  mcp_token_id INT NOT NULL REFERENCES mcp_tokens (id) ON DELETE RESTRICT,
  tool mcp_tool NOT NULL,
  arguments sealed_admin_log NOT NULL,
  commit git_commit,
  trace_id trace_id,
  at TIMESTAMPTZ NOT NULL
);

CREATE INDEX mcp_calls_of_a_token ON mcp_calls (mcp_token_id, id);

CREATE TYPE mcp_call_outcome AS ENUM (
  'answered', 'invalid_arguments', 'refused', 'forbidden', 'failed'
);

CREATE TABLE mcp_call_answers (
  mcp_call_id BIGINT PRIMARY KEY REFERENCES mcp_calls (id) ON DELETE RESTRICT,
  outcome mcp_call_outcome NOT NULL
);

CREATE FUNCTION mcp_calls_kept() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'TRUNCATE' AND NOT EXISTS (SELECT FROM mcp_calls) THEN
    RETURN NULL;
  END IF;
  RAISE EXCEPTION 'an MCP call and its answer are never changed or deleted'
    USING ERRCODE = 'check_violation', CONSTRAINT = 'mcp_calls_kept';
END
$$;

CREATE TRIGGER mcp_calls_kept BEFORE UPDATE OR DELETE ON mcp_calls
  FOR EACH ROW EXECUTE FUNCTION mcp_calls_kept();

CREATE TRIGGER mcp_calls_kept_truncate BEFORE TRUNCATE ON mcp_calls
  FOR EACH STATEMENT EXECUTE FUNCTION mcp_calls_kept();

CREATE TRIGGER mcp_call_answers_kept BEFORE UPDATE OR DELETE ON mcp_call_answers
  FOR EACH ROW EXECUTE FUNCTION mcp_calls_kept();

CREATE TRIGGER mcp_call_answers_kept_truncate BEFORE TRUNCATE ON mcp_call_answers
  FOR EACH STATEMENT EXECUTE FUNCTION mcp_calls_kept();
