use opentelemetry::trace::TracerProvider as _;
use tokio::io::AsyncReadExt as _;
use tokio::io::AsyncWriteExt as _;
use tracing_subscriber::layer::SubscriberExt as _;

const WEB: (&str, &str) = ("content-type", "application/grpc-web+proto");

const HEALTH: &str = "/grpc.health.v1.Health/Check";

const HOLD: &str = "/test.Gated/Hold";

const TRAILERS_FLAG: u8 = 0x80;

const HEAD_END: &[u8] = b"\r\n\r\n";

struct Answer {
    code: u16,
    headers: axum::http::HeaderMap,
    message: Option<Vec<u8>>,
    trailers: axum::http::HeaderMap,
}

impl Answer {
    fn status(&self) -> tonic::Status {
        tonic::Status::from_header_map(&self.headers)
            .or_else(|| tonic::Status::from_header_map(&self.trailers))
            .unwrap()
    }

    fn message<M: prost::Message + Default>(&self) -> M {
        M::decode(self.message.as_deref().unwrap()).unwrap()
    }
}

fn admin(name: &str) -> String {
    format!("/{}/{name}", database::queries::admin_logs::SERVICE)
}

fn address_of(url: &str) -> std::net::SocketAddr {
    url.strip_prefix("http://").unwrap().parse().unwrap()
}

fn header_map<'a>(lines: impl Iterator<Item = &'a str>) -> axum::http::HeaderMap {
    let header = |line: &str| {
        let (name, value) = line.split_once(':').unwrap();
        let name: axum::http::HeaderName = name.parse().unwrap();
        (name, value.trim().parse::<axum::http::HeaderValue>().unwrap())
    };
    lines.map(header).collect()
}

fn framed(message: &impl prost::Message) -> Vec<u8> {
    let length = u32::try_from(message.encoded_len()).unwrap();
    [&[0], &length.to_be_bytes()[..], &message.encode_to_vec()].concat()
}

fn post(path: &str, headers: &[(&str, &str)], message: &impl prost::Message) -> Vec<u8> {
    let body = framed(message);
    let mut head =
        format!("POST {path} HTTP/1.1\r\nhost: serialmint\r\ncontent-length: {}\r\n", body.len());
    for (name, value) in headers {
        head = format!("{head}{name}: {value}\r\n");
    }
    [format!("{head}\r\n").as_bytes(), &body].concat()
}

async fn read_through(stream: &mut tokio::net::TcpStream, end: &[u8]) -> String {
    let mut read = Vec::new();
    while !read.ends_with(end) {
        read.push(stream.read_u8().await.unwrap());
    }
    String::from_utf8(read).unwrap()
}

async fn body_of(stream: &mut tokio::net::TcpStream, headers: &axum::http::HeaderMap) -> Vec<u8> {
    if let Some(length) = headers.get("content-length") {
        let mut body = vec![0; length.to_str().unwrap().parse().unwrap()];
        stream.read_exact(&mut body).await.unwrap();
        return body;
    }
    assert_eq!(headers["transfer-encoding"], "chunked");
    let mut body = Vec::new();
    loop {
        let size = read_through(stream, b"\r\n").await;
        let size = usize::from_str_radix(size.trim_end(), 16).unwrap();
        let mut chunk = vec![0; size + 2];
        stream.read_exact(&mut chunk).await.unwrap();
        if size == 0 {
            return body;
        }
        body.extend_from_slice(&chunk[..size]);
    }
}

async fn answer_on(stream: &mut tokio::net::TcpStream) -> Answer {
    let head = read_through(stream, HEAD_END).await;
    let mut lines = head.trim_end().split("\r\n");
    let code = lines.next().unwrap().strip_prefix("HTTP/1.1 ").unwrap();
    let code = code.split_once(' ').unwrap().0.parse().unwrap();
    let headers = header_map(lines);
    let body = body_of(stream, &headers).await;

    let (mut message, mut trailers) = (None, axum::http::HeaderMap::new());
    let mut rest = body.as_slice();
    while let Some((frame, after)) = rest.split_at_checked(5) {
        let length = u32::from_be_bytes(frame[1..].try_into().unwrap());
        let (payload, after) = after.split_at(usize::try_from(length).unwrap());
        if frame[0] == TRAILERS_FLAG {
            trailers = header_map(std::str::from_utf8(payload).unwrap().split_terminator("\r\n"));
        } else {
            assert_eq!((frame[0], &message), (0, &None));
            message = Some(payload.to_vec());
        }
        rest = after;
    }
    assert!(rest.is_empty(), "{rest:?}");
    Answer { code, headers, message, trailers }
}

async fn call_on(stream: &mut tokio::net::TcpStream, request: &[u8]) -> Answer {
    let answered = tokio::time::timeout(crate::serve::grpc_limit_tests::WAIT_MAX, async {
        stream.write_all(request).await.unwrap();
        answer_on(stream).await
    });
    answered.await.unwrap()
}

async fn call(address: std::net::SocketAddr, request: &[u8]) -> Answer {
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    call_on(&mut stream, request).await
}

fn health() -> tonic_health::pb::HealthCheckRequest {
    tonic_health::pb::HealthCheckRequest { service: String::new() }
}

#[tokio::test]
async fn a_browser_s_grpc_web_calls_sign_in_and_read_over_one_http_1_connection() {
    let served = crate::testing::Served::start_behind("127.0.0.1".parse().unwrap()).await.unwrap();
    let mut grpc = crate::serve::rest_keysets_tests::AdminClient::connect(served.admin_url.clone())
        .await
        .unwrap();
    let email = "admin@example.com";
    crate::serve::rest_keysets_tests::sign_in_and_change_password(&mut grpc, &served, email).await;

    let mut stream = tokio::net::TcpStream::connect(address_of(&served.admin_url)).await.unwrap();
    let sign_in = crate::proto::admin::SignInRequest {
        email: email.to_owned(),
        password: crate::serve::rest_keysets_tests::NEW.to_owned(),
        second_factor: Some(crate::proto::admin::sign_in_request::SecondFactor::None(())),
    };
    let forwarded = ("x-forwarded-for", "192.0.2.1, 198.51.100.4");
    let signed_in =
        call_on(&mut stream, &post(&admin("SignIn"), &[WEB, forwarded], &sign_in)).await;
    assert_eq!((signed_in.code, signed_in.status().code()), (200, tonic::Code::Ok));
    assert_eq!(signed_in.headers["content-type"], "application/grpc-web+proto");
    let token = signed_in.message::<crate::proto::admin::SignInResponse>().session_token;

    let bearer = format!("{}{token}", handlers::grpc::admin::BEARER);
    let headers = [WEB, ("authorization", bearer.as_str())];
    let request = crate::proto::admin::WhoAmIRequest {};
    let who = call_on(&mut stream, &post(&admin("WhoAmI"), &headers, &request)).await;
    assert_eq!((who.code, who.status().code()), (200, tonic::Code::Ok));
    let who = who.message::<crate::proto::admin::WhoAmIResponse>();
    assert!(!who.password_must_change);

    let look = served.look().await.unwrap();
    let last = "SELECT host(client_address) FROM admin_user_auth_attempts ORDER BY id DESC LIMIT 1";
    assert_eq!(look.query_one(last, &[]).await.unwrap().get::<_, String>(0), "198.51.100.4");
}

#[tokio::test]
async fn a_refused_grpc_web_call_carries_its_code_message_and_details() {
    let served = crate::testing::Served::start().await.unwrap();
    let address = address_of(&served.admin_url);
    let mut grpc = crate::serve::rest_keysets_tests::AdminClient::connect(served.admin_url.clone())
        .await
        .unwrap();
    let email = "admin@example.com";
    let (token, _) =
        crate::serve::rest_keysets_tests::sign_in_and_change_password(&mut grpc, &served, email)
            .await;

    let request = crate::proto::admin::GetActivityRequest {};
    let unauthenticated = call(address, &post(&admin("GetActivity"), &[WEB], &request)).await;
    let bearer = format!("{}{token}", handlers::grpc::admin::BEARER);
    let headers = [WEB, ("authorization", bearer.as_str())];
    let forbidden = call(address, &post(&admin("GetActivity"), &headers, &request)).await;

    for (answer, code, message, reason) in [
        (
            unauthenticated,
            tonic::Code::Unauthenticated,
            handlers::grpc::admin::NO_SESSION,
            "NO_SESSION",
        ),
        (forbidden, tonic::Code::PermissionDenied, handlers::grpc::admin::FORBIDDEN, "FORBIDDEN"),
    ] {
        assert_eq!(answer.code, 200, "{reason}");
        assert_eq!(answer.message, None, "{reason}");
        let status = answer.status();
        assert_eq!((status.code(), status.message()), (code, message));
        let details = String::from_utf8_lossy(status.details()).into_owned();
        assert!(details.contains(reason), "{details}");
        assert!(details.contains("serialmint.admin.v1.AdminService"), "{details}");
        assert!(handlers::grpc::admin::refusal::Detail::of(&status).is_some(), "{status:?}");
    }
}

#[tokio::test]
async fn a_request_that_is_not_grpc_web_is_a_bad_request_over_http_1() {
    let served = crate::testing::Served::start().await.unwrap();
    let address = address_of(&served.admin_url);

    let grpc = post(HEALTH, &[("content-type", "application/grpc")], &health());
    assert_eq!(call(address, &grpc).await.code, 400);
    let page = b"GET / HTTP/1.1\r\nhost: serialmint\r\n\r\n";
    assert_eq!(call(address, page).await.code, 400);
}

#[tokio::test]
async fn the_public_listener_answers_no_http_1_request() {
    let served = crate::testing::Served::start().await.unwrap();
    let request = post(HEALTH, &[WEB], &health());
    assert_eq!(call(address_of(&served.admin_url), &request).await.code, 200);

    let mut public = tokio::net::TcpStream::connect(address_of(&served.grpc_url)).await.unwrap();
    public.write_all(&request).await.unwrap();
    let mut answered = Vec::new();
    let read = public.read_to_end(&mut answered);
    let read = tokio::time::timeout(crate::serve::grpc_limit_tests::WAIT_MAX, read).await.unwrap();
    crate::serve::grpc_limit_tests::assert_disconnected(read);
    assert!(!answered.starts_with(b"HTTP/1"), "{}", answered.escape_ascii());
}

#[tokio::test]
async fn a_grpc_web_call_is_traced_as_its_rpc_with_the_code_it_answered() {
    let spans = opentelemetry_sdk::trace::InMemorySpanExporter::default();
    let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder()
        .with_simple_exporter(spans.clone())
        .build();
    let layer = tracing_opentelemetry::layer().with_tracer(provider.tracer("test"));
    let subscriber = tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));
    let served = crate::testing::Served::start().await.unwrap();
    let address = address_of(&served.admin_url);

    let request = crate::proto::admin::WhoAmIRequest {};
    call(address, &post(HEALTH, &[WEB], &health())).await;
    call(address, &post(&admin("WhoAmI"), &[WEB], &request)).await;

    let code_of = |path: &str| {
        let spans = spans.get_finished_spans().unwrap();
        let span = spans.iter().find(|span| span.name == path[1..]).expect(path);
        let code = span
            .attributes
            .iter()
            .find(|attribute| attribute.key.as_str() == "rpc.response.status_code");
        code.unwrap().value.to_string()
    };
    assert_eq!(code_of(HEALTH), "OK");
    assert_eq!(code_of(&admin("WhoAmI")), "UNAUTHENTICATED");
    drop(subscriber);
}

const HANDSHAKE_WAIT: std::time::Duration = std::time::Duration::from_millis(600);

const IDLE_WAIT: std::time::Duration = std::time::Duration::from_millis(600);

const CUT_OFF_WITHIN: std::time::Duration = std::time::Duration::from_millis(1200);

const LONG_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

type Server = (std::net::SocketAddr, stop::Drain, stop::Tasks);

async fn start(
    routes: tonic::service::Routes,
    handshake: std::time::Duration,
    idle: std::time::Duration,
) -> Server {
    let limits = crate::serve::grpc_limit_tests::test_limits_with(1, 1, handshake, idle, 8);
    let clients = crate::serve::Clients::GrpcAndGrpcWeb;
    crate::serve::grpc_limit_tests::start_server_for(clients, routes, limits).await
}

async fn closes_within_a_wait(stream: &mut tokio::net::TcpStream, wait: std::time::Duration) {
    let started = tokio::time::Instant::now();
    let mut rest = Vec::new();
    let read = tokio::time::timeout(LONG_WAIT, stream.read_to_end(&mut rest)).await.unwrap();
    crate::serve::grpc_limit_tests::assert_disconnected(read);
    assert!(rest.is_empty(), "{}", rest.escape_ascii());
    assert!(started.elapsed() >= wait * 4 / 5, "{:?}", started.elapsed());
    assert!(started.elapsed() < CUT_OFF_WITHIN, "{:?}", started.elapsed());
}

#[tokio::test]
async fn an_http_1_request_shorter_than_the_preface_is_cut_off_past_the_handshake_wait() {
    for trickled in ["GET / HTTP/1.1\r\n", "POST / HTTP/1"] {
        assert!(trickled.len() < 24);
        let (address, _drain, _tasks) =
            start(tonic::service::Routes::default(), HANDSHAKE_WAIT, LONG_WAIT).await;
        let stream = tokio::net::TcpStream::connect(address).await.unwrap();
        let (mut read, mut write) = stream.into_split();
        let trickle = tokio::spawn(async move {
            for byte in trickled.bytes() {
                if write.write_all(&[byte]).await.is_err() {
                    break;
                }
                tokio::time::sleep(HANDSHAKE_WAIT / 32).await;
            }
            write
        });

        let started = tokio::time::Instant::now();
        let mut answered = Vec::new();
        let ended = tokio::time::timeout(LONG_WAIT, read.read_to_end(&mut answered)).await.unwrap();
        crate::serve::grpc_limit_tests::assert_disconnected(ended);
        assert!(started.elapsed() >= HANDSHAKE_WAIT * 4 / 5, "{:?}", started.elapsed());
        assert!(started.elapsed() < CUT_OFF_WITHIN, "{:?}", started.elapsed());
        drop(trickle.await.unwrap());
        crate::serve::grpc_limit_tests::assert_permit_is_released(address).await;
    }
}

#[tokio::test]
async fn a_whole_http_1_request_shorter_than_the_preface_holds_its_connection_no_longer() {
    let (address, _drain, _tasks) =
        start(tonic::service::Routes::default(), HANDSHAKE_WAIT, LONG_WAIT).await;
    let request = b"GET / HTTP/1.1\r\n\r\n";
    assert!(request.len() < 24);
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();

    assert_eq!(call_on(&mut stream, request).await.code, 400);
    closes_within_a_wait(&mut stream, HANDSHAKE_WAIT).await;
    crate::serve::grpc_limit_tests::assert_permit_is_released(address).await;
}

#[tokio::test]
async fn an_http_1_connection_kept_alive_with_no_call_is_cut_off_past_the_idle_wait() {
    let (address, _drain, _tasks) =
        start(tonic::service::Routes::default(), LONG_WAIT, IDLE_WAIT).await;
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();

    for _ in 0..4 {
        let answer = call_on(&mut stream, &post(HEALTH, &[WEB], &health())).await;
        assert_eq!(answer.status().code(), tonic::Code::Ok);
        tokio::time::sleep(IDLE_WAIT / 2).await;
    }
    let answer = call_on(&mut stream, &post(HEALTH, &[WEB], &health())).await;
    assert_eq!(answer.status().code(), tonic::Code::Ok);

    closes_within_a_wait(&mut stream, IDLE_WAIT).await;
    crate::serve::grpc_limit_tests::assert_permit_is_released(address).await;
}

#[tokio::test]
async fn an_http_1_client_that_trickles_its_head_or_its_body_is_cut_off_past_the_idle_wait() {
    let whole = post(HEALTH, &[WEB], &health());
    let head = whole.windows(4).position(|bytes| bytes == HEAD_END).unwrap() + 4;
    for sent in [30, head] {
        let (address, _drain, _tasks) =
            start(tonic::service::Routes::default(), LONG_WAIT, IDLE_WAIT).await;
        let stream = tokio::net::TcpStream::connect(address).await.unwrap();
        let (mut read, mut write) = stream.into_split();
        let started = tokio::time::Instant::now();
        write.write_all(&whole[..sent]).await.unwrap();
        let rest: Vec<u8> = whole[sent..whole.len() - 1].to_vec();
        let trickle = tokio::spawn(async move {
            for byte in rest {
                if write.write_all(&[byte]).await.is_err() {
                    break;
                }
                tokio::time::sleep(IDLE_WAIT / 6).await;
            }
            write
        });

        let mut answered = Vec::new();
        let ended = tokio::time::timeout(LONG_WAIT, read.read_to_end(&mut answered)).await.unwrap();
        crate::serve::grpc_limit_tests::assert_disconnected(ended);
        assert!(started.elapsed() >= IDLE_WAIT, "{sent}: {:?}", started.elapsed());
        assert!(started.elapsed() < CUT_OFF_WITHIN, "{sent}: {:?}", started.elapsed());
        drop(trickle.await.unwrap());
        crate::serve::grpc_limit_tests::assert_permit_is_released(address).await;
    }
}

#[tokio::test]
async fn a_grpc_web_call_in_service_outlives_the_idle_wait_and_knows_its_peer() {
    let state = crate::serve::grpc_limit_tests::GatedState::new();
    let gated =
        crate::serve::grpc_limit_tests::GatedService { state: std::sync::Arc::clone(&state) };
    let (address, _drain, _tasks) =
        start(tonic::service::Routes::new(gated), LONG_WAIT, IDLE_WAIT).await;
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();

    stream.write_all(&post(HOLD, &[WEB], &())).await.unwrap();
    crate::serve::grpc_limit_tests::wait_until_held(&state).await;
    tokio::time::sleep(IDLE_WAIT * 2).await;
    state.released.store(true, std::sync::atomic::Ordering::SeqCst);
    state.release.notify_waiters();

    let answer = answer_on(&mut stream).await;
    assert_eq!(answer.status().code(), tonic::Code::Ok);
    assert_eq!(state.peer_matched.load(std::sync::atomic::Ordering::SeqCst), 1);
    closes_within_a_wait(&mut stream, IDLE_WAIT).await;
}

#[tokio::test]
async fn a_grpc_web_call_past_the_rpc_timeout_is_answered_with_an_error() {
    let state = crate::serve::grpc_limit_tests::GatedState::new();
    let gated =
        crate::serve::grpc_limit_tests::GatedService { state: std::sync::Arc::clone(&state) };
    let limits = crate::serve::GrpcLimits {
        rpc_timeout: std::time::Duration::from_millis(300),
        ..crate::serve::grpc_limit_tests::test_limits_with(1, 1, LONG_WAIT, LONG_WAIT, 8)
    };
    let (address, _drain, _tasks) = crate::serve::grpc_limit_tests::start_server_for(
        crate::serve::Clients::GrpcAndGrpcWeb,
        tonic::service::Routes::new(gated),
        limits,
    )
    .await;

    let answer = call(address, &post(HOLD, &[WEB], &())).await;

    assert_eq!(answer.code, 200);
    let status = answer.status();
    assert_ne!(status.code(), tonic::Code::Ok, "{status:?}");
    assert_eq!(status.message(), "Timeout expired", "{status:?}");
}
