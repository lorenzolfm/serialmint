CREATE INDEX admin_user_permissions_by_admin_user
  ON admin_user_permissions (admin_user_id, id);

CREATE INDEX admin_user_permissions_unrevoked_by_admin_user
  ON admin_user_permissions (admin_user_id, id) WHERE revoked_at IS NULL;
