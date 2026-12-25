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
    let report = database::queries::activity::report(connection).await?;
    Ok(Activity { days: report.days, errors: report.errors })
}
