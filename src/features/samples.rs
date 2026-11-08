//! The example of every domain, which a copy follows and then deletes: a sample, which holds a value
//! of each.

use db::{
    Db, Error,
    queries::samples::{self, NewSample, Sample},
};

/// Stores `sample`, and gives it back as stored, with the id of its row.
pub async fn create(db: &Db, sample: NewSample) -> Result<Sample, Error> {
    db.write(async move |conn| samples::create(conn, &sample).await).await
}
