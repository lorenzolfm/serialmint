//! `Ping`, wire to domain and back.

use scaffold::features;

use crate::proto;

pub(super) fn ping() -> proto::PingResponse {
    proto::PingResponse { message: features::ping::ping().to_owned() }
}

#[cfg(test)]
mod tests {
    use crate::{
        proto::{PingRequest, scaffold_service_client::ScaffoldServiceClient},
        testing::Served,
    };

    #[tokio::test]
    async fn answers_a_real_client_over_loopback() {
        let served = Served::start().await.unwrap();

        let mut client = ScaffoldServiceClient::connect(served.grpc_url.clone()).await.unwrap();
        let response = client.ping(PingRequest {}).await.unwrap().into_inner();

        assert_eq!(response.message, "pong");
    }
}
