-- Each column of key_checks of its class's domain, as samples' are, in place of a CHECK of its own
-- on the column: so its class is its type, which diesel prints, and which db::types::SealedBytea of
-- that class and no other reads. The row that a boot wrote is of each class already, as the CHECKs
-- held it, so it converts as it is.
ALTER TABLE key_checks
  DROP CONSTRAINT key_checks_sensitive,
  DROP CONSTRAINT key_checks_regular,
  ALTER COLUMN sensitive TYPE sealed_sensitive USING sensitive::bytea::sealed_sensitive,
  ALTER COLUMN regular TYPE sealed_regular USING regular::bytea::sealed_regular;
