#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
#[non_exhaustive]
pub struct Activity {
    pub days: Vec<database::queries::activity::Day>,
    pub errors: database::queries::activity::Errors,
}

pub async fn report_for_admin(
    connection: &mut database::ReadConnection<'_>,
    permitted: &crate::admin_permissions::Permitted,
) -> Result<Activity, database::Error> {
    permitted.assert_to(crate::admin_permissions::Permission::GET_ACTIVITY);
    let days = database::queries::activity::days(connection).await?;
    let errors = database::queries::activity::errors(connection).await?;
    Ok(Activity { days, errors })
}
