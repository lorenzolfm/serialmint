DROP FUNCTION admin_activity(TIMESTAMPTZ, INTEGER, TIMESTAMPTZ);

CREATE FUNCTION mints_by_day(first_day TIMESTAMPTZ, days INTEGER) RETURNS BIGINT[]
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT ARRAY(
      SELECT (
        SELECT COUNT(*)
        FROM mint_quotes
        WHERE unit = 'sat'
          AND issued_at >= first_day + make_interval(hours => 24 * day)
          AND issued_at < first_day + make_interval(hours => 24 * (day + 1))
      )
      FROM generate_series(0, days - 1) AS day
      ORDER BY day
    );
  $$;

CREATE FUNCTION minted_satoshis_by_day(first_day TIMESTAMPTZ, days INTEGER) RETURNS BIGINT[]
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT ARRAY(
      SELECT (
        SELECT COALESCE(SUM(amount_issued), 0)::BIGINT
        FROM mint_quotes
        WHERE unit = 'sat'
          AND issued_at >= first_day + make_interval(hours => 24 * day)
          AND issued_at < first_day + make_interval(hours => 24 * (day + 1))
      )
      FROM generate_series(0, days - 1) AS day
      ORDER BY day
    );
  $$;

CREATE FUNCTION melts_by_day(first_day TIMESTAMPTZ, days INTEGER) RETURNS BIGINT[]
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT ARRAY(
      SELECT (
        SELECT COUNT(*)
        FROM melt_quotes
        WHERE unit = 'sat'
          AND paid_at >= first_day + make_interval(hours => 24 * day)
          AND paid_at < first_day + make_interval(hours => 24 * (day + 1))
      )
      FROM generate_series(0, days - 1) AS day
      ORDER BY day
    );
  $$;

CREATE FUNCTION melted_satoshis_by_day(first_day TIMESTAMPTZ, days INTEGER) RETURNS BIGINT[]
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT ARRAY(
      SELECT (
        SELECT COALESCE(SUM(amount), 0)::BIGINT
        FROM melt_quotes
        WHERE unit = 'sat'
          AND paid_at >= first_day + make_interval(hours => 24 * day)
          AND paid_at < first_day + make_interval(hours => 24 * (day + 1))
      )
      FROM generate_series(0, days - 1) AS day
      ORDER BY day
    );
  $$;

CREATE FUNCTION melt_fees_satoshis_by_day(first_day TIMESTAMPTZ, days INTEGER) RETURNS BIGINT[]
  LANGUAGE SQL STABLE STRICT AS $$
    SELECT ARRAY(
      SELECT (
        SELECT COALESCE(SUM(fee_paid), 0)::BIGINT
        FROM melt_quotes
        WHERE unit = 'sat'
          AND paid_at >= first_day + make_interval(hours => 24 * day)
          AND paid_at < first_day + make_interval(hours => 24 * (day + 1))
      )
      FROM generate_series(0, days - 1) AS day
      ORDER BY day
    );
  $$;
