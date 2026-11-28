pub(crate) const ERROR_FLOOR_MAX: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ErrorFloor(std::time::Duration);

impl ErrorFloor {
    const fn from_millis(millis: u64) -> Result<Self, FloorError> {
        if millis == 0 {
            return Err(FloorError::Zero);
        }
        let floor = std::time::Duration::from_millis(millis);
        if floor.as_millis() > ERROR_FLOOR_MAX.as_millis() {
            return Err(FloorError::PastMax);
        }
        Ok(Self(floor))
    }

    pub(crate) async fn hold_errors<R>(
        self,
        answer: impl Future<Output = Result<R, tonic::Status>>,
    ) -> Result<R, tonic::Status> {
        let came_in_at = tokio::time::Instant::now();
        let answered = answer.await;
        if answered.is_err() {
            self.hold_from(came_in_at).await;
        }
        answered
    }

    async fn hold_from(self, came_in_at: tokio::time::Instant) {
        assert!(self.0 >= std::time::Duration::from_millis(1), "{:?}", self.0);
        assert!(self.0 <= ERROR_FLOOR_MAX, "{:?}", self.0);
        let answer_at = came_in_at + self.0;
        let late = tokio::time::Instant::now().saturating_duration_since(answer_at);
        if !late.is_zero() {
            tracing::warn!(
                floor_ms = self.0.as_millis(),
                late_ms = late.as_millis(),
                "an admin call that failed took longer than the floor, so it answers now"
            );
        }
        tokio::time::sleep_until(answer_at).await;
        let answered_at = tokio::time::Instant::now();
        assert!(answered_at >= answer_at, "answered at {answered_at:?}, before {answer_at:?}");
    }
}

impl std::str::FromStr for ErrorFloor {
    type Err = FloorError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let millis: u64 = text.parse().map_err(|_| FloorError::NotMillis)?;
        Self::from_millis(millis)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FloorError {
    NotMillis,
    Zero,
    PastMax,
}

impl std::fmt::Display for FloorError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotMillis => formatter.write_str("a whole number of milliseconds"),
            Self::Zero => formatter
                .write_str("at least 1, so that every admin call that fails takes the same time"),
            Self::PastMax => write!(
                formatter,
                "at most {}, so that a held error finishes within a shutdown",
                ERROR_FLOOR_MAX.as_millis()
            ),
        }
    }
}

impl std::error::Error for FloorError {}

#[cfg(test)]
mod tests {
    const BEGIN_PASSKEY_SIGN_IN: &str = "BeginPasskeySignIn";

    const SIGN_OUT: &str = "SignOut";

    async fn channel(served: &crate::testing::Served) -> tonic::transport::Channel {
        let endpoint = tonic::transport::Channel::from_shared(served.admin_url.clone()).unwrap();
        endpoint.connect().await.unwrap()
    }

    fn admin_service() -> (String, Vec<String>) {
        let services = crate::grpc::services(crate::proto::admin::FILE_DESCRIPTOR_SET);
        let [(name, service)] = services.as_slice() else {
            panic!("{}: one service in the admin's descriptors", services.len());
        };
        (name.clone(), service.method.iter().map(|method| method.name().to_owned()).collect())
    }

    async fn call(
        channel: tonic::transport::Channel,
        service: String,
        method: String,
    ) -> (String, tonic::Code, std::time::Duration) {
        let mut grpc = tonic::client::Grpc::new(channel);
        grpc.ready().await.unwrap();
        let path = format!("/{service}/{method}").parse().unwrap();
        let codec = tonic_prost::ProstCodec::<(), ()>::default();
        let came_in_at = std::time::Instant::now();
        let answer = grpc.unary(tonic::Request::new(()), path, codec).await;
        let took = came_in_at.elapsed();
        (method, answer.err().map_or(tonic::Code::Ok, |status| status.code()), took)
    }

    #[tokio::test]
    async fn every_admin_rpc_s_error_answers_no_sooner_than_the_floor_and_a_success_at_once() {
        let floor: crate::grpc::admin::floor::ErrorFloor = "1000".parse().unwrap();
        let served = crate::testing::Served::start_held(floor).await.unwrap();
        let channel = channel(&served).await;
        let (service, methods) = admin_service();
        let streams = crate::grpc::admin::STREAMS_PER_CONNECTION_MAX.get();
        assert!(methods.len() < usize::try_from(streams).unwrap(), "{}", methods.len());
        let mut calls = tokio::task::JoinSet::new();
        for method in &methods {
            calls.spawn(call(channel.clone(), service.clone(), method.clone()));
        }

        let answers = calls.join_all().await;
        let alone = call(channel, service, BEGIN_PASSKEY_SIGN_IN.to_owned()).await;

        let (answered, refused): (Vec<_>, Vec<_>) =
            answers.into_iter().partition(|(_, code, _)| *code == tonic::Code::Ok);
        let answered: Vec<&str> = answered.iter().map(|(method, ..)| method.as_str()).collect();
        assert_eq!(answered, [BEGIN_PASSKEY_SIGN_IN]);
        for (method, code, took) in &refused {
            assert!(*took >= floor.0, "{method}: {code:?} in {took:?}");
            assert!(*took < 2 * floor.0, "{method}: {code:?} in {took:?}");
        }
        let (_, code, took) = alone;
        assert_eq!(code, tonic::Code::Ok);
        assert!(took < floor.0, "{took:?}");
    }

    #[tokio::test]
    async fn a_connection_holds_no_more_errors_at_once_than_its_streams_allow() {
        let floor: crate::grpc::admin::floor::ErrorFloor = "1000".parse().unwrap();
        let served = crate::testing::Served::start_held(floor).await.unwrap();
        let channel = channel(&served).await;
        let (service, _) = admin_service();
        let streams = crate::grpc::admin::STREAMS_PER_CONNECTION_MAX.get();
        let settled =
            call(channel.clone(), service.clone(), BEGIN_PASSKEY_SIGN_IN.to_owned()).await;
        let mut calls = tokio::task::JoinSet::new();
        for _ in 0..=streams {
            calls.spawn(call(channel.clone(), service.clone(), SIGN_OUT.to_owned()));
        }

        let answers = calls.join_all().await;

        assert_eq!(settled.1, tonic::Code::Ok);
        let mut took: Vec<std::time::Duration> = answers
            .into_iter()
            .map(|(_, code, took)| {
                assert_eq!(code, tonic::Code::Unauthenticated, "{took:?}");
                took
            })
            .collect();
        took.sort_unstable();
        let queued = took.pop().unwrap();
        assert_eq!(took.len(), usize::try_from(streams).unwrap());
        for took in &took {
            assert!(*took < 2 * floor.0, "{took:?}");
        }
        assert!(queued >= 2 * floor.0, "{queued:?}");
    }

    #[derive(Default, Clone)]
    struct Warnings(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Warnings {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _: tracing_subscriber::layer::Context<'_, S>,
        ) {
            let metadata = event.metadata();
            if *metadata.level() == tracing::Level::WARN
                && metadata.target() == "scaffold::grpc::admin::floor"
            {
                let mut fields = Fields(Vec::new());
                event.record(&mut fields);
                self.0.lock().unwrap().push(fields.0.join(" "));
            }
        }
    }

    struct Fields(Vec<String>);

    impl tracing::field::Visit for Fields {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            match field.name() {
                "late_ms" => self.0.push("late_ms".to_owned()),
                name => self.0.push(format!("{name}={value:?}")),
            }
        }
    }

    async fn refused_sign_in(served: &crate::testing::Served, email: &str) -> tonic::Code {
        let mut client = crate::proto::admin::admin_service_client::AdminServiceClient::new(
            channel(served).await,
        );
        let request = crate::proto::admin::SignInRequest {
            email: email.to_owned(),
            password: "correct horse battery staple".to_owned(),
            second_factor: Some(crate::proto::admin::sign_in_request::SecondFactor::None(())),
        };
        client.sign_in(request).await.err().map_or(tonic::Code::Ok, |status| status.code())
    }

    #[tokio::test]
    async fn an_error_already_past_the_floor_answers_and_warns_that_it_was_late() {
        use tracing_subscriber::layer::SubscriberExt as _;
        let warnings = Warnings::default();
        let subscriber = tracing_subscriber::registry().with(warnings.clone());
        let _subscriber = tracing::subscriber::set_default(subscriber);
        let kept = crate::testing::Served::start_held("1000".parse().unwrap()).await.unwrap();
        let late = crate::testing::Served::start().await.unwrap();

        let kept = refused_sign_in(&kept, "not an email").await;
        let none = warnings.0.lock().unwrap().clone();
        let late = refused_sign_in(&late, "nobody@example.com").await;

        assert_eq!((kept, late), (tonic::Code::InvalidArgument, tonic::Code::Unauthenticated));
        assert_eq!(none, Vec::<String>::new());
        assert_eq!(
            *warnings.0.lock().unwrap(),
            ["message=an admin call that failed took longer than the floor, so it answers now \
              floor_ms=1 late_ms"]
        );
    }

    #[test]
    fn an_error_floor_is_whole_milliseconds_from_one_to_its_most() {
        let floor =
            |text: &str| text.parse().map(|floor: crate::grpc::admin::floor::ErrorFloor| floor.0);
        for text in ["1", "+1"] {
            assert_eq!(floor(text), Ok(std::time::Duration::from_millis(1)), "{text}");
        }
        let most = crate::grpc::admin::floor::ERROR_FLOOR_MAX;
        assert_eq!(floor(&most.as_millis().to_string()), Ok(most));
        let past = (most.as_millis() + 1).to_string();
        assert_eq!(
            past.parse::<crate::grpc::admin::floor::ErrorFloor>(),
            Err(crate::grpc::admin::floor::FloorError::PastMax)
        );
        assert_eq!(
            "0".parse::<crate::grpc::admin::floor::ErrorFloor>(),
            Err(crate::grpc::admin::floor::FloorError::Zero)
        );
        for text in ["-1", "1.5", "1ms", " 1", ""] {
            assert_eq!(
                text.parse::<crate::grpc::admin::floor::ErrorFloor>(),
                Err(crate::grpc::admin::floor::FloorError::NotMillis),
                "{text}"
            );
        }
        assert_eq!(
            crate::grpc::admin::floor::FloorError::PastMax.to_string(),
            "at most 5000, so that a held error finishes within a shutdown",
        );
    }
}
