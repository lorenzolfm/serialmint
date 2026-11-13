pub(super) fn ping() -> crate::proto::PingResponse {
    crate::proto::PingResponse { message: scaffold::features::ping::ping().to_owned() }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn answers_a_real_client_over_loopback() {
        let served = crate::testing::Served::start().await.unwrap();

        let mut client = crate::proto::scaffold_service_client::ScaffoldServiceClient::connect(
            served.grpc_url.clone(),
        )
        .await
        .unwrap();
        let response = client.ping(crate::proto::PingRequest {}).await.unwrap().into_inner();

        assert_eq!(response.message, "pong");
    }
}
