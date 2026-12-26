CREATE FUNCTION admin_activity(
  first_day TIMESTAMPTZ,
  days INTEGER,
  errors_since TIMESTAMPTZ
) RETURNS BIGINT[]
  LANGUAGE SQL STABLE STRICT AS $$
    WITH series AS (
      SELECT day
      FROM generate_series(0, days - 1) AS day
    ),
    mint_days AS (
      SELECT
        FLOOR(EXTRACT(EPOCH FROM (issued_at - first_day)) / 86400)::INTEGER AS day,
        COUNT(*) AS mints,
        SUM(amount_issued)::BIGINT AS minted_satoshis
      FROM mint_quotes
      WHERE unit = 'sat'
        AND issued_at >= first_day
        AND issued_at < first_day + make_interval(hours => 24 * days)
      GROUP BY 1
    ),
    mint_arrays AS (
      SELECT
        ARRAY_AGG(COALESCE(mints, 0) ORDER BY day) AS mints,
        ARRAY_AGG(COALESCE(minted_satoshis, 0) ORDER BY day) AS minted_satoshis
      FROM series
      LEFT JOIN mint_days USING (day)
    ),
    melt_days AS (
      SELECT
        FLOOR(EXTRACT(EPOCH FROM (paid_at - first_day)) / 86400)::INTEGER AS day,
        COUNT(*) AS melts,
        SUM(amount)::BIGINT AS melted_satoshis,
        SUM(fee_paid)::BIGINT AS melt_fees_satoshis
      FROM melt_quotes
      WHERE unit = 'sat'
        AND paid_at >= first_day
        AND paid_at < first_day + make_interval(hours => 24 * days)
      GROUP BY 1
    ),
    melt_arrays AS (
      SELECT
        ARRAY_AGG(COALESCE(melts, 0) ORDER BY day) AS melts,
        ARRAY_AGG(COALESCE(melted_satoshis, 0) ORDER BY day) AS melted_satoshis,
        ARRAY_AGG(COALESCE(melt_fees_satoshis, 0) ORDER BY day) AS melt_fees_satoshis
      FROM series
      LEFT JOIN melt_days USING (day)
    )
    SELECT
      mint_arrays.mints
      || mint_arrays.minted_satoshis
      || melt_arrays.melts
      || melt_arrays.melted_satoshis
      || melt_arrays.melt_fees_satoshis
      || ARRAY[
        (
          SELECT COUNT(*)
          FROM cron_runs
          WHERE finished_at > errors_since
            AND outcome IN ('failure', 'abandoned')
        ),
        (
          SELECT COUNT(*)
          FROM outbox
          WHERE dead_at IS NOT NULL
        ),
        (
          SELECT COUNT(*)
          FROM melt_quotes
          WHERE created_at > errors_since
            AND payment_unavailable_version = state_version
        )
      ]
    FROM mint_arrays, melt_arrays;
  $$;
