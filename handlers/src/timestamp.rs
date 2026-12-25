pub(crate) fn rfc3339(at: time::OffsetDateTime) -> Option<String> {
    let Some(utc) = at.checked_to_offset(time::UtcOffset::UTC) else {
        tracing::error!(%at, "a time that UTC can't hold");
        return None;
    };
    match utc.format(&time::format_description::well_known::Rfc3339) {
        Ok(text) => Some(text),
        Err(error) => {
            tracing::error!(%at, %error, "a time that RFC 3339 can't write");
            None
        },
    }
}
