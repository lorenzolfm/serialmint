//! The ids in `db::types`, on the real cluster that `dev test` starts: what a query gives back is
//! the id of the row it stored, and a query finds that row by it.

use std::{num::NonZeroUsize, time::Duration};

use db::{
    Db, WaitTimeout,
    prelude::*,
    queries::samples::{self, NewSample, Sample},
    schema,
    types::{
        NonEmptyBytea, NonEmptyText, NonNegBigint, NonNegInt, NonNegSmallint, PosBigint, PosInt,
        PosSmallint, Tautology, Uuidv7,
    },
};
use tokio_postgres::NoTls;
use uuid::Uuid;

/// Far more than any test here waits for a connection.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

/// A sample whose text is `text`, and whose other values are each the least its rule takes.
fn sample(text: &str) -> Result<NewSample, Box<dyn std::error::Error>> {
    let v7 = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000);
    Ok(NewSample {
        non_empty_text: NonEmptyText::try_from(text.to_owned())?,
        non_empty_bytea: NonEmptyBytea::try_from(vec![0])?,
        pos_smallint: PosSmallint::try_from(1)?,
        pos_int: PosInt::try_from(1)?,
        pos_bigint: PosBigint::try_from(1)?,
        non_neg_smallint: NonNegSmallint::try_from(0)?,
        non_neg_int: NonNegInt::try_from(0)?,
        non_neg_bigint: NonNegBigint::try_from(0)?,
        tautology: Tautology,
        uuidv7: Uuidv7::try_from(v7)?,
    })
}

/// Each create gives back the id that its row holds, as a client outside `Db` reads it, and each
/// id finds its own row and no other.
#[tokio::test]
async fn a_created_sample_holds_its_row_s_id_and_that_id_finds_it() {
    let database = db::testing::database().await;
    let (client, connection) = tokio_postgres::connect(database.url(), NoTls).await.unwrap();
    tokio::spawn(connection);
    let db = Db::build(database.url(), NonZeroUsize::MIN, CONNECTION_WAIT_MAX).unwrap();

    let mut created = Vec::new();
    for text in ["first", "second"] {
        let sample = sample(text).unwrap();
        let stored = db.write(async |conn| samples::create(conn, &sample).await).await.unwrap();
        assert_eq!(stored.values, sample);
        created.push(stored);
    }

    let rows = client.query("SELECT id FROM samples ORDER BY id", &[]).await.unwrap();
    let ids: Vec<i32> = rows.iter().map(|row| row.get(0)).collect();
    assert_eq!(created.iter().map(|sample| *sample.id).collect::<Vec<_>>(), ids);

    for sample in &created {
        let id = sample.id;
        let found = db
            .read(async |conn| {
                let find = schema::samples::table.find(id).select(Sample::as_select());
                find.load::<Sample>(conn).await
            })
            .await
            .unwrap();
        assert_eq!(found, std::slice::from_ref(sample));
    }
}
