//! The exporter's HTTP client: hyper's, run on the process's runtime.
//!
//! The SDK exports each batch from a thread of its own, which runs no runtime, and hyper's client
//! needs one, to drive its connections and its timeout. So each request is spawned onto the
//! process's, and the thread waits for it.
//!
//! It puts the headers on each request itself, last, as the exporter's builder lays those of the
//! process environment over any that it is given, and would turn each back into text that is no
//! longer marked sensitive. So what goes is what the settings parsed.

use std::time::Duration;

use async_trait::async_trait;
use opentelemetry::{Context, context::FutureExt as _};
use opentelemetry_http::{Bytes, HttpClient, HttpError, Request, Response, hyper::HyperClient};
use tokio::runtime::Handle;

use crate::Headers;

/// Sends each export request on `runtime`, with `headers`, and gives up on one after `timeout`, its
/// response's body included.
#[derive(Debug)]
pub(crate) struct OnRuntime {
    runtime: Handle,
    inner: HyperClient,
    headers: Headers,
}

impl OnRuntime {
    pub(crate) fn new(runtime: Handle, timeout: Duration, headers: Headers) -> Self {
        Self { runtime, inner: HyperClient::with_default_connector(timeout, None), headers }
    }
}

#[async_trait]
impl HttpClient for OnRuntime {
    /// With telemetry suppressed, as the SDK's thread has it, so that nothing that the request does
    /// records a span or a log, which would be exported in turn.
    async fn send_bytes(&self, mut request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        for (name, value) in self.headers.iter() {
            request.headers_mut().insert(name.clone(), value.clone());
        }
        let inner = self.inner.clone();
        let suppressed = Context::current().with_telemetry_suppressed();
        let sent = async move { inner.send_bytes(request).await }.with_context(suppressed);
        self.runtime.spawn(sent).await?
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read as _, Write as _},
        net::TcpListener,
        thread,
        time::Duration,
    };

    use opentelemetry_http::{Bytes, HttpClient as _, Request};

    use super::OnRuntime;

    /// From a thread of its own, on a runtime with no drivers, where hyper's client couldn't run,
    /// as the SDK's threads have none: the request runs on the process's runtime, and its response
    /// is the server's. The headers of the settings go on it, in place of any of the same name.
    #[test]
    fn a_request_runs_on_the_runtime_and_gives_the_servers_response() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\nexport") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            stream.write_all(b"HTTP/1.1 202 Accepted\r\ncontent-length: 2\r\n\r\nok").unwrap();
            String::from_utf8(request).unwrap()
        });

        let process = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let headers = "authorization=Basic%20hunter2,x-scope-orgid=tenant".parse().unwrap();
        let client = OnRuntime::new(process.handle().clone(), Duration::from_secs(10), headers);
        assert!(!format!("{client:?}").contains("hunter2"));
        let request = Request::post(format!("http://{address}/v1/logs"))
            .header("authorization", "Basic from-the-environment")
            .header("content-length", "6")
            .body(Bytes::from_static(b"export"))
            .unwrap();
        let bare = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let response = thread::spawn(move || bare.block_on(client.send_bytes(request)))
            .join()
            .unwrap()
            .unwrap();

        assert_eq!(response.status(), 202);
        assert_eq!(response.body().as_ref(), b"ok");
        let sent = server.join().unwrap();
        assert!(sent.starts_with("POST /v1/logs HTTP/1.1\r\n"), "{sent}");
        assert!(sent.contains("\r\nauthorization: Basic hunter2\r\n"), "{sent}");
        assert!(sent.contains("\r\nx-scope-orgid: tenant\r\n"), "{sent}");
        assert!(!sent.contains("from-the-environment"), "{sent}");
    }
}
