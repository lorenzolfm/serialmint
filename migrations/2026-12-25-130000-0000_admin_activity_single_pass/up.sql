DROP FUNCTION melt_fees_satoshis_by_day(TIMESTAMPTZ, INTEGER);
DROP FUNCTION melted_satoshis_by_day(TIMESTAMPTZ, INTEGER);
DROP FUNCTION melts_by_day(TIMESTAMPTZ, INTEGER);
DROP FUNCTION minted_satoshis_by_day(TIMESTAMPTZ, INTEGER);
DROP FUNCTION mints_by_day(TIMESTAMPTZ, INTEGER);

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
        COUNT(*)::BIGINT AS mints,
        COALESCE(SUM(amount_issued), 0)::BIGINT AS minted_satoshis
      FROM mint_quotes
      WHERE unit = 'sat'
        AND issued_at >= first_day
        AND issued_at < first_day + make_interval(hours => 24 * days)
      GROUP BY 1
    ),
    mint_arrays AS (
      SELECT
        COALESCE(
          ARRAY_AGG(COALESCE(mint_days.mints, 0) ORDER BY series.day),
          ARRAY[]::BIGINT[]
        ) AS mints,
        COALESCE(
          ARRAY_AGG(COALESCE(mint_days.minted_satoshis, 0) ORDER BY series.day),
          ARRAY[]::BIGINT[]
        ) AS minted_satoshis
      FROM series
      LEFT JOIN mint_days USING (day)
    ),
    melt_days AS (
      SELECT
        FLOOR(EXTRACT(EPOCH FROM (paid_at - first_day)) / 86400)::INTEGER AS day,
        COUNT(*)::BIGINT AS melts,
        COALESCE(SUM(amount), 0)::BIGINT AS melted_satoshis,
        COALESCE(SUM(fee_paid), 0)::BIGINT AS melt_fees_satoshis
      FROM melt_quotes
      WHERE unit = 'sat'
        AND paid_at >= first_day
        AND paid_at < first_day + make_interval(hours => 24 * days)
      GROUP BY 1
    ),
    melt_arrays AS (
      SELECT
        COALESCE(
          ARRAY_AGG(COALESCE(melt_days.melts, 0) ORDER BY series.day),
          ARRAY[]::BIGINT[]
        ) AS melts,
        COALESCE(
          ARRAY_AGG(COALESCE(melt_days.melted_satoshis, 0) ORDER BY series.day),
          ARRAY[]::BIGINT[]
        ) AS melted_satoshis,
        COALESCE(
          ARRAY_AGG(COALESCE(melt_days.melt_fees_satoshis, 0) ORDER BY series.day),
          ARRAY[]::BIGINT[]
        ) AS melt_fees_satoshis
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
