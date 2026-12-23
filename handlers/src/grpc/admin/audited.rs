pub(super) const TRANSACTIONS: u16 = 1;

#[must_use = "an audited request is answered with what its transaction recorded"]
pub(super) struct Recorded<R>(Result<R, tonic::Status>);

impl<R> Recorded<R> {
    pub(super) fn map<T>(self, answer: impl FnOnce(R) -> T) -> Recorded<T> {
        Recorded(self.0.map(answer))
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

    pub(super) async fn run_alongside<Input, R, T, Work, Beside>(
        self,
        input: Result<Input, tonic::Status>,
        work: Work,
        beside: impl FnOnce() -> Beside,
    ) -> Recorded<(R, T)>
    where
        Work: AsyncFn(
            &mut database::WriteConnection<'_>,
            &features::admin_permissions::Permitted,
            &Input,
        ) -> Result<Result<R, tonic::Status>, database::Error>,
        Beside: Future<Output = T>,
    {
        let permitted = std::sync::Arc::new(tokio::sync::Notify::new());
        let gate = std::sync::Arc::clone(&permitted);
        let recorded = self.run(input, async move |connection, admin, input| {
            gate.notify_one();
            work(connection, admin, input).await
        });
        alongside(recorded, &permitted, beside).await
    }

    pub(super) async fn refuse<R>(self, status: tonic::Status) -> Recorded<R> {
        let refused: Result<std::convert::Infallible, _> = Err(status);
        self.run(refused, async |_, _, never| match *never {}).await
    }
}

async fn alongside<R, T, Beside: Future<Output = T>>(
    recorded: impl Future<Output = Recorded<R>>,
    permitted: &tokio::sync::Notify,
    beside: impl FnOnce() -> Beside,
) -> Recorded<(R, T)> {
    Recorded(tokio::try_join!(async { recorded.await.into_result() }, async {
        permitted.notified().await;
        Ok(beside().await)
    }))
}

#[cfg(test)]
mod tests {
    fn recorded<R>(result: Result<R, tonic::Status>) -> crate::grpc::admin::audited::Recorded<R> {
        crate::grpc::admin::audited::Recorded(result)
    }

    #[tokio::test]
    async fn what_runs_alongside_starts_once_permitted_and_before_the_transaction_ends() {
        let (permitted, started) = (tokio::sync::Notify::new(), tokio::sync::Notify::new());
        let transaction = async {
            permitted.notify_one();
            started.notified().await;
            recorded(Ok(20))
        };

        let both = crate::grpc::admin::audited::alongside(transaction, &permitted, async || {
            started.notify_one();
            22
        });

        assert_eq!(both.await.map(|(work, beside)| work + beside).into_result().unwrap(), 42);
    }

    #[tokio::test]
    async fn the_transaction_ends_without_waiting_for_what_runs_alongside() {
        let (permitted, ended) = (tokio::sync::Notify::new(), tokio::sync::Notify::new());
        let transaction = async {
            permitted.notify_one();
            ended.notify_one();
            recorded(Ok(20))
        };

        let both = crate::grpc::admin::audited::alongside(transaction, &permitted, async || {
            ended.notified().await;
            22
        });

        assert_eq!(both.await.into_result().unwrap(), (20, 22));
    }

    #[tokio::test]
    async fn a_refused_request_starts_nothing_alongside() {
        let permitted = tokio::sync::Notify::new();
        let transaction =
            async { recorded::<i32>(Err(tonic::Status::permission_denied("no grant"))) };

        let both =
            crate::grpc::admin::audited::alongside(transaction, &permitted, async || -> i32 {
                panic!("a refused request ran something alongside")
            });

        let refused = both.await.into_result().unwrap_err();
        assert_eq!(refused.code(), tonic::Code::PermissionDenied);
    }

    #[tokio::test]
    async fn a_request_refused_on_a_retry_neither_waits_for_nor_returns_what_ran_alongside() {
        for pending in [true, false] {
            let (permitted, started) = (tokio::sync::Notify::new(), tokio::sync::Notify::new());
            let transaction = async {
                permitted.notify_one();
                started.notified().await;
                recorded::<i32>(Err(tonic::Status::unauthenticated("revoked")))
            };

            let both =
                crate::grpc::admin::audited::alongside(transaction, &permitted, async || {
                    started.notify_one();
                    if pending {
                        std::future::pending::<()>().await;
                    }
                });

            let refused = both.await.into_result().unwrap_err();
            assert_eq!(refused.code(), tonic::Code::Unauthenticated, "{pending}");
        }
    }
}
