use crate::Run as _;

pub use database_runtime::listen::Channel;

pub const PAYLOAD_SIZE_MAX: usize = 7999;

pub const NOTIFY_BATCH_MAX: usize = 100;

mod sql {
    #[derive(diesel::sql_types::SqlType, diesel::query_builder::QueryId)]
    #[diesel(postgres_type(oid = 2278, array_oid = 0))]
    pub struct Void;

    #[diesel::expression::functions::declare_sql_function]
    extern "SQL" {
        fn pg_notify(channel: diesel::sql_types::Text, payload: diesel::sql_types::Text) -> Void;

        fn unnest(
            payloads: diesel::sql_types::Array<diesel::sql_types::Text>,
        ) -> diesel::sql_types::Text;
    }
}

pub async fn notify(
    connection: &mut crate::WriteConnection<'_>,
    channel: database_runtime::listen::Channel,
    payload: &str,
) -> Result<(), crate::Error> {
    assert!(payload.len() <= PAYLOAD_SIZE_MAX, "a payload of {} bytes", payload.len());
    diesel::select(sql::pg_notify(channel.name(), payload)).execute_one(connection).await
}

pub async fn notify_many(
    connection: &mut crate::WriteConnection<'_>,
    channel: database_runtime::listen::Channel,
    payloads: &[&str],
) -> Result<(), crate::Error> {
    assert!(payloads.len() <= NOTIFY_BATCH_MAX, "{} payloads", payloads.len());
    for payload in payloads {
        assert!(payload.len() <= PAYLOAD_SIZE_MAX, "a payload of {} bytes", payload.len());
    }
    if payloads.is_empty() {
        return Ok(());
    }
    diesel::select(sql::pg_notify(channel.name(), sql::unnest(payloads)))
        .execute_exact(connection, payloads.len())
        .await
}
