ALTER DOMAIN bolt11
  DROP CONSTRAINT bolt11_format;

ALTER DOMAIN bolt11
  ADD CONSTRAINT bolt11_format CHECK (
    VALUE ~ '^ln(bcrt|tbs|bc|tb|sb)([0-9]+[munp]?)?1[02-9ac-hj-np-z]+$'
    AND octet_length(VALUE) <= 4096
  );
