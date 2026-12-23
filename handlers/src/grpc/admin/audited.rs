pub(super) const TRANSACTIONS: u16 = 1;

#[must_use = "an audited request is answered with what its transaction recorded"]
pub(super) struct Recorded<R>(Result<R, tonic::Status>);

impl<R> Recorded<R> {
    pub(super) fn map<T>(self, answer: impl FnOnce(R) -> T) -> Recorded<T> {
        Recorded(self.0.map(answer))
    }

    pub(super) async fn then<T, Answered>(self, answer: impl FnOnce(R) -> Answered) -> Recorded<T>
    where
        Answered: Future<Output = T>,
    {
        match self.0 {
            Ok(value) => Recorded(Ok(answer(value).await)),
            Err(status) => Recorded(Err(status)),
        }
    }

    pub(super) fn into_result(self) -> Result<R, tonic::Status> {
        self.0
    }
}

pub(super) struct PermittedCall {
    database: database::Pool,
    cipher: std::sync::Arc<seal::Cipher>,
    commit: Option<database::queries::admin_logs::Commit>,
    token: Option<features::admin_sessions::Token>,
    log: crate::grpc::admin::LogCall,
    permission: features::admin_permissions::Permission,
}

impl PermittedCall {
    pub(super) fn from_request<S: features::cron::Schedule, Q: crate::grpc::admin::kept::Kept>(
        admin: &crate::grpc::admin::Admin<S>,
        request: &tonic::Request<Q>,
    ) -> Result<Self, tonic::Status> {
        let crate::grpc::admin::AdminState { database, cipher, commit, .. } = &admin.0;
        Ok(Self {
            database: database.clone(),
            cipher: std::sync::Arc::clone(cipher),
            commit: *commit,
            token: crate::grpc::admin::bearer_token(request),
            log: crate::grpc::admin::LogCall::from_request(request)?,
            permission: const {
                match features::admin_permissions::Permission::from_rpc(Q::RPC) {
                    Some(permission) => permission,
                    None => panic!("an audited RPC is one an admin needs a grant to call"),
                }
            },
        })
    }

    pub(super) async fn run<Input, R, Work>(
        self,
        input: Result<Input, tonic::Status>,
        work: Work,
    ) -> Recorded<R>
    where
        Work: AsyncFn(
            &mut database::WriteConnection<'_>,
            &features::admin_permissions::Permitted,
            &Input,
        ) -> Result<Result<R, tonic::Status>, database::Error>,
    {
        let call = self.log.as_call(self.commit, self.token.as_ref());
        let recorded = features::admin_logs::audited(
            &self.database,
            &*self.cipher,
            call,
            self.permission,
            async move |connection, permitted| {
                let value = match (permitted, &input) {
                    (Err(refused), _) => {
                        Err(crate::grpc::admin::permission_recheck_status(refused))
                    },
                    (Ok(_), Err(status)) => Err(status.clone()),
                    (Ok(permitted), Ok(input)) => work(connection, permitted, input).await?,
                };
                let code = value.as_ref().map_or_else(tonic::Status::code, |_| tonic::Code::Ok);
                let code = crate::grpc::admin::logged_code(code);
                Ok(features::admin_logs::Answer { code, value })
            },
        );
        Recorded(recorded.await.map_err(crate::grpc::admin::log_error).flatten())
    }

    pub(super) async fn refuse<R>(self, status: tonic::Status) -> Recorded<R> {
        let refused: Result<std::convert::Infallible, _> = Err(status);
        self.run(refused, async |_, _, never| match *never {}).await
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn only_what_was_recorded_as_done_is_followed_up_and_a_refusal_stays_one() {
        let recorded = |result| crate::grpc::admin::audited::Recorded(result);

        let done = recorded(Ok(20)).then(async |value| value + 1).await.map(|value| value * 2);
        let refused = recorded(Err(tonic::Status::not_found("none")))
            .then(async |_: i32| -> i32 { panic!("a refused request was followed up") })
            .await
            .map(|_| -> i32 { panic!("a refused request was answered") });

        assert_eq!(done.into_result().unwrap(), 42);
        assert_eq!(refused.into_result().unwrap_err().code(), tonic::Code::NotFound);
    }
}
