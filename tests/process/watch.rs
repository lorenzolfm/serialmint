use std::time::Duration;

use tokio::time::{Instant, timeout};
use tonic::{Code, Streaming, transport::Channel};

use super::{
    WAIT_MAX,
    booted::{Booted, rest, sample_json},
    proto::{
        ArchiveSampleRequest, WatchSampleRequest, WatchSampleResponse,
        samples_service_client::SamplesServiceClient,
    },
};

async fn create(booted: &Booted, text: &str) -> String {
    let created = rest(booted.rest_address, "POST", "/samples", &[], &sample_json(text)).await;
    assert!(created.starts_with("HTTP/1.1 201 Created\r\n"), "{created}");
    let location = created.lines().find_map(|line| line.strip_prefix("location: ")).unwrap();
    location.strip_prefix("/samples/").unwrap().to_owned()
}

async fn watch(channel: Channel, public_id: &str) -> Streaming<WatchSampleResponse> {
    let request = WatchSampleRequest { public_id: public_id.to_owned() };
    let watch = SamplesServiceClient::new(channel).watch_sample(request).await.unwrap();
    let mut watch = watch.into_inner();
    let first = timeout(WAIT_MAX, watch.message()).await.unwrap().unwrap();
    assert_eq!(first, Some(WatchSampleResponse { archived_at: None }));
    watch
}

async fn archive(channel: Channel, public_id: &str) -> prost_types::Timestamp {
    let request = ArchiveSampleRequest { public_id: public_id.to_owned() };
    let archived = SamplesServiceClient::new(channel).archive_sample(request).await.unwrap();
    archived.into_inner().sample.unwrap().archived_at.unwrap()
}

async fn archived_then_ended(
    watch: &mut Streaming<WatchSampleResponse>,
    at: prost_types::Timestamp,
) {
    let last = timeout(WAIT_MAX, watch.message()).await.unwrap().unwrap();
    assert_eq!(last, Some(WatchSampleResponse { archived_at: Some(at) }));
    assert_eq!(timeout(WAIT_MAX, watch.message()).await.unwrap().unwrap(), None);
}

#[tokio::test]
async fn a_change_through_either_pod_reaches_the_watches_on_both() {
    let test_database = database::testing::test_database().await;
    let mut first = Booted::start("watch_first_pod", test_database.url(), &[]).await;
    let mut second = Booted::start("watch_second_pod", test_database.url(), &[]).await;
    let (first_channel, second_channel) = (first.channel().await, second.channel().await);
    let by_first = create(&first, "archived-through-the-first").await;
    let by_second = create(&second, "archived-through-the-second").await;

    for (public_id, through) in [(&by_first, &first_channel), (&by_second, &second_channel)] {
        let mut on_first = watch(first_channel.clone(), public_id).await;
        let mut on_second = watch(second_channel.clone(), public_id).await;
        let archived_at = Instant::now();
        let at = archive(through.clone(), public_id).await;
        archived_then_ended(&mut on_first, at).await;
        archived_then_ended(&mut on_second, at).await;
        assert!(archived_at.elapsed() < Duration::from_secs(1), "{:?}", archived_at.elapsed());
    }

    first.terminate().await.well();
    second.terminate().await.well();
}

#[tokio::test]
async fn each_watch_ends_unavailable_at_the_stop_and_the_exit_is_0() {
    let window = Duration::from_secs(1);
    let environment = [("DRAIN_SECONDS", "1")];
    let mut booted = Booted::start_on_its_own("each_watch_at_the_stop", &environment).await;
    let channel = booted.channel().await;
    let mut watches = Vec::new();
    for text in ["first-watched", "second-watched"] {
        let public_id = create(&booted, text).await;
        watches.push(watch(channel.clone(), &public_id).await);
    }

    let signalled = booted.signal("TERM").await;
    for watch in &mut watches {
        let ended = timeout(WAIT_MAX, watch.message()).await.unwrap().unwrap_err();
        assert_eq!(ended.code(), Code::Unavailable, "{ended:?}");
        assert_eq!(ended.message(), "the server is stopping: open the watch again");
    }
    assert!(signalled.elapsed() >= window, "{:?}", signalled.elapsed());

    let ended = booted.ended(signalled).await;
    ended.well();
    assert!(ended.took < window + Duration::from_secs(2), "{:?}", ended.took);
}
