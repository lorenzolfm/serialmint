use crate::Run as _;
use diesel::query_dsl::QueryDsl as _;

pub(crate) async fn switched_on(
    connection: &mut crate::WriteConnection<'_>,
    key: crate::queries::cron_runs::Key,
) -> Result<bool, crate::Error> {
    let switch = crate::schema::crons::table.find(key).select(crate::schema::crons::enabled);
    let enabled = switch.load_at_most_one(connection).await?;
    Ok(enabled == Some(true))
}
