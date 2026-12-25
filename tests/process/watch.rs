const QUOTE: &str = r#"{"amount":8,"unit":"sat"}"#;

const OPENED_WITHIN: std::time::Duration = std::time::Duration::from_millis(300);

async fn look(database_url: &str) -> tokio_postgres::Client {
    let (client, connection) =
        tokio_postgres::connect(database_url, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(connection);
    client
}

fn quote(address: std::net::SocketAddr) -> tokio::task::JoinHandle<String> {
    tokio::spawn(async move {
        crate::booted::rest(address, "POST", "/v1/mint/quote/bolt11", &[], QUOTE).await
    })
}

async fn quoted(look: &tokio_postgres::Client, count: usize) -> String {
    let digests = "SELECT encode(quote_sha256, 'hex') FROM mint_quotes ORDER BY id";
    let waited = tokio::time::timeout(crate::WAIT_MAX, async {
        loop {
            let rows = look.query(digests, &[]).await.unwrap();
            if rows.len() == count {
                return rows[count - 1].get(0);
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    let digest = waited.await.unwrap();
    tokio::time::sleep(OPENED_WITHIN).await;
    digest
}

#[tokio::test]
async fn an_invoice_recorded_elsewhere_reaches_the_quote_waiting_on_either_pod() {
    let test_database = database::testing::test_database().await;
    let first = crate::booted::Booted::start("watch_first_pod", test_database.url(), &[]).await;
    let second = crate::booted::Booted::start("watch_second_pod", test_database.url(), &[]).await;
    let look = look(test_database.url()).await;

    for (count, pod) in [(1, &first), (2, &second)] {
        let waiting = quote(pod.rest_address);
        let digest = quoted(&look, count).await;
        let index = u8::try_from(count).unwrap();
        let recorded_at = tokio::time::Instant::now();
        crate::booted::record_invoice(test_database.url(), &digest, index).await;
        let response = waiting.await.unwrap();
        assert!(
            recorded_at.elapsed() < std::time::Duration::from_secs(1),
            "{:?}",
            recorded_at.elapsed()
        );
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        let body = crate::booted::body(&response);
        assert_eq!(body["state"], "UNPAID", "{body}");
        assert!(body["request"].as_str().unwrap().starts_with("lnbcrt8n1p0fake"), "{body}");
    }

    first.terminate().await.well();
    second.terminate().await.well();
}

#[tokio::test]
async fn each_watch_ends_at_the_stop_and_the_exit_is_0() {
    let window = std::time::Duration::from_secs(1);
    let environment = [("DRAIN_SECONDS", "1")];
    let test_database = database::testing::test_database().await;
    let booted =
        crate::booted::Booted::start("each_watch_at_the_stop", test_database.url(), &environment)
            .await;
    let look = look(test_database.url()).await;
    let mut waiting = Vec::new();
    for count in [1, 2] {
        waiting.push(quote(booted.rest_address));
        quoted(&look, count).await;
    }

    let signalled = booted.signal("TERM").await;
    for waiting in waiting {
        let response = waiting.await.unwrap();
        assert!(response.starts_with("HTTP/1.1 503 Service Unavailable\r\n"), "{response}");
        assert!(response.contains("invoice was not created in time, try again"), "{response}");
    }
    let ended_at = signalled.elapsed();
    assert!(ended_at >= window, "{ended_at:?}");
    assert!(ended_at < window + crate::booted::EXIT_AFTER_DRAIN_MAX, "{ended_at:?}");

    let ended = booted.ended(signalled).await;
    ended.well();
    assert!(ended.took < window + crate::booted::EXIT_AFTER_DRAIN_MAX, "{:?}", ended.took);
}
