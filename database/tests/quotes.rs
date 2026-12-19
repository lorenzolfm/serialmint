const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

#[tokio::test]
async fn open_quotes_are_counted_by_kind_and_state_and_finished_ones_are_left_out() {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    let pool = database::testing::pool(
        test_database.url(),
        std::num::NonZeroU16::MIN,
        CONNECTION_WAIT_MAX,
    )
    .unwrap();
    let count = || pool.read(database::queries::quotes::count_open);

    let none = count().await.unwrap();
    assert_eq!(
        (none.mint_unpaid, none.mint_paid, none.melt_unpaid, none.melt_pending),
        (0, 0, 0, 0)
    );

    client
        .batch_execute(
            "INSERT INTO mint_quotes (
               quote_sha256, unit, amount, created_at, expires_at, updated_at, request,
               payment_hash, amount_paid, amount_issued, paid_at, issued_at
             )
             SELECT pg_catalog.sha256(('mint' || n)::bytea), 'sat', 100, now(),
               now() + INTERVAL '1 hour', now(), 'lnbc1n1p0test',
               pg_catalog.sha256(('mint hash' || n)::bytea), paid, issued,
               CASE WHEN paid > 0 THEN now() END,
               CASE WHEN paid > 0 AND issued = paid THEN now() END
             FROM (VALUES
               (1, 0, 0),
               (2, 100, 0), (3, 100, 40),
               (4, 100, 100), (5, 100, 100), (6, 100, 100), (7, 100, 100), (8, 100, 100)
             ) AS quotes (n, paid, issued);
             INSERT INTO melt_quotes (
               quote_sha256, unit, amount, fee_reserve, request, payment_hash, created_at,
               expires_at, pending_at, pay_message_id, paid_at, fee_paid, preimage,
               state_version, request_digest
             )
             SELECT pg_catalog.sha256(('melt' || n)::bytea), 'sat', 100, 2, 'lnbc1n1p0test',
               pg_catalog.sha256(('melt hash' || n)::bytea), now(), now() + INTERVAL '1 hour',
               CASE WHEN state <> 'unpaid' THEN now() END,
               CASE WHEN state = 'pending' THEN n END,
               CASE WHEN state = 'paid' THEN now() END,
               CASE WHEN state = 'paid' THEN 1 END,
               CASE WHEN state = 'paid' THEN pg_catalog.sha256('preimage') END,
               0,
               CASE WHEN state <> 'unpaid' THEN pg_catalog.sha256('request') END
             FROM (
               SELECT n, CASE WHEN n <= 3 THEN 'unpaid' WHEN n <= 7 THEN 'pending' ELSE 'paid' END
               FROM generate_series(1, 13) AS n
             ) AS quotes (n, state);",
        )
        .await
        .unwrap();

    let open = count().await.unwrap();
    assert_eq!(
        (open.mint_unpaid, open.mint_paid, open.melt_unpaid, open.melt_pending),
        (1, 2, 3, 4)
    );
}
