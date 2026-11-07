//! `Ping`, wire to domain and back.

use scaffold::features;

use crate::proto;

pub(super) fn ping() -> proto::PingResponse {
    proto::PingResponse { message: features::ping::ping().to_owned() }
}

#[cfg(test)]
mod tests {
    use std::future;

    use tokio::net::TcpListener;

    use crate::{grpc, proto::scaffold_client::ScaffoldClient};

    #[tokio::test]
    async fn answers_a_real_client_over_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async { grpc::serve(listener, future::pending()).await.unwrap() });

        let mut client = ScaffoldClient::connect(format!("http://{address}")).await.unwrap();
        let response = client.ping(()).await.unwrap().into_inner();

        assert_eq!(response.message, "pong");
    }
}
