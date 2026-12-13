ALTER DOMAIN admin_permission_method
  DROP CONSTRAINT admin_permission_method_of_a_permissioned_rpc;

ALTER DOMAIN admin_permission_method
  ADD CONSTRAINT admin_permission_method_of_a_permissioned_rpc CHECK (VALUE IN (
    '/cashu_mint.admin.v1.AdminService/GrantPermission',
    '/cashu_mint.admin.v1.AdminService/RevokePermission',
    '/cashu_mint.admin.v1.AdminService/ListPermissions',
    '/cashu_mint.admin.v1.AdminService/SetCronEnabled',
    '/cashu_mint.admin.v1.AdminService/ListCrons',
    '/cashu_mint.admin.v1.AdminService/RotateKeyset'
  ));

DROP INDEX blind_signatures_melt_quote_id;

ALTER TABLE blind_signatures
  DROP CONSTRAINT blind_signatures_at_most_one_quote,
  DROP CONSTRAINT blind_signatures_blinded_message_fkey,
  DROP COLUMN melt_quote_id;

DROP INDEX proofs_melt_quote_id;

ALTER TABLE proofs
  DROP CONSTRAINT proofs_spent_or_pending,
  DROP COLUMN melt_quote_id;

DROP INDEX melt_change_outputs_keyset_id;

DROP TABLE melt_change_outputs;

DROP TABLE blinded_messages;

DROP INDEX melt_quotes_unpaid_expires_at;

DROP INDEX melt_quotes_pending_at;

DROP INDEX melt_quotes_active_payment_hash;

DROP TABLE melt_quotes;

DROP DOMAIN payment_preimage;
