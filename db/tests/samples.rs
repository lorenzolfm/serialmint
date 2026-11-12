//! What `queries::samples` holds on its own: the id that an archive target gives is its row's, the
//! bound, the order and the next page of `list_after_public_id`, the counts of each state, a
//! sample found by its secret's tag, whether one has it, and a second one with that tag refused,
//! the guard of `archive_by_id`, which the feature can't reach, as it archives only a sample that
//! it read as not archived, and what `delete_archived_before` deletes, the oldest first, a batch at
//! most.

use std::{
    num::{NonZeroU16, NonZeroUsize},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};

use db::{
    Db, Error, Found, WaitTimeout,
    prelude::*,
    queries::samples::{self, Counts, NewSample, Sample},
    schema,
    types::{
        NonEmptyBytea, NonEmptyText, NonNegBigint, NonNegInt, NonNegSmallint, PosBigint, PosInt,
        PosSmallint, Tautology, Uuidv7,
    },
};
use diesel::result::{DatabaseErrorKind, Error as DieselError};
use seal::{Ciphertext, Seal};
use time::OffsetDateTime;
use tokio_postgres::NoTls;
use uuid::Uuid;

/// Far more than any test here waits for a connection.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

/// A second further on at each read, so that each transaction has a time of its own.
fn stepping_clock() -> Arc<db::Clock> {
    let reads = AtomicI64::new(0);
    Arc::new(move || {
        let read = reads.fetch_add(1, Ordering::SeqCst);
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1_762_600_000 + read)
    })
}

async fn setup() -> Result<(db::testing::Database, Db), db::BuildError> {
    let database = db::testing::database().await;
    let clock = stepping_clock();
    let db = Db::build_with_clock(database.url(), NonZeroUsize::MIN, CONNECTION_WAIT_MAX, clock)?;
    Ok((database, db))
}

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

/// The tag of `secret` under the testing key.
fn tag(secret: &str) -> samples::SecretBidx {
    samples::SecretBidx::generate(&bidx::testing::indexes(), secret)
}

/// A sample of [`sample`]'s, with `text` for its secret too, sealed under the testing keys, as the
/// column's class, beside its tag, and no note. So samples of two texts hold two secrets.
async fn create(db: &Db, text: &str) -> Result<Sample, Box<dyn std::error::Error>> {
    let sample = sample(text)?;
    let secret: Ciphertext<samples::SecretClass> = seal::testing::cipher().seal(text)?;
    let secret_bidx = tag(text);
    let created =
        db.write(async |conn| samples::create(conn, &sample, &secret, None, &secret_bidx).await);
    Ok(created.await?)
}

/// Archives the sample of `public_id`, with no look at whether it is archived, as the feature's
/// gate would, or `None` where no sample has it.
async fn archive(db: &Db, public_id: Uuidv7) -> Result<Option<Sample>, Error> {
    db.write(async |conn| {
        let Some(target) = samples::find_archive_target_by_public_id(conn, public_id).await? else {
            return Ok(None);
        };
        samples::archive_by_id(conn, target.id).await.map(Some)
    })
    .await
}

/// Each archive target holds the id that its sample's row holds, as a client outside `Db` reads
/// it, and each id finds its own row and no other.
#[tokio::test]
async fn an_archive_target_holds_its_row_s_id_and_that_id_finds_it() {
    let (database, db) = setup().await.unwrap();
    let (client, connection) = tokio_postgres::connect(database.url(), NoTls).await.unwrap();
    tokio::spawn(connection);
    let mut created = Vec::new();
    for text in ["first", "second"] {
        created.push(create(&db, text).await.unwrap());
    }

    let mut ids = Vec::new();
    for sample in &created {
        let public_id = sample.public_id;
        let target =
            db.read(async |conn| samples::find_archive_target_by_public_id(conn, public_id).await);
        ids.push(target.await.unwrap().unwrap().id);
    }

    let rows = client.query("SELECT id FROM samples ORDER BY id", &[]).await.unwrap();
    let stored: Vec<i32> = rows.iter().map(|row| row.get(0)).collect();
    assert_eq!(ids.iter().map(|id| **id).collect::<Vec<_>>(), stored);
    for (id, sample) in ids.into_iter().zip(&created) {
        let found = db.read(async |conn| {
            let find = schema::samples::table.find(id).select(schema::samples::public_id);
            find.load_one::<Uuidv7>(conn).await
        });
        assert_eq!(found.await.unwrap(), sample.public_id);
    }
}

/// Archived ones too, in the order of their public ids, after `after` or from the first, no more
/// than `size`, and the last where more come after it.
#[tokio::test]
async fn lists_at_most_its_size_in_the_order_of_public_ids_after_the_one_given() {
    let (_database, db) = setup().await.unwrap();
    let mut created = Vec::new();
    for text in ["a", "b", "c", "d"] {
        created.push(create(&db, text).await.unwrap());
    }
    created[1] = archive(&db, created[1].public_id).await.unwrap().unwrap();
    // A second apart, so in the order they were made in, as their public ids start with it.
    let mut by_public_id = created.clone();
    by_public_id.sort_by_key(|sample| sample.public_id);
    assert_eq!(by_public_id, created);
    let list = async |after, size| {
        let size = NonZeroU16::new(size).unwrap();
        let list = db.read(async |conn| samples::list_after_public_id(conn, after, size).await);
        let page = list.await.unwrap();
        let more_after = page.more_after().map(|last| last.public_id);
        (page.into_rows(), more_after)
    };
    let ids = |samples: &[Sample]| samples.to_vec();

    assert_eq!(list(None, 3).await, (ids(&created[..3]), Some(created[2].public_id)));
    assert_eq!(list(None, 4).await, (ids(&created), None));
    assert_eq!(list(None, u16::MAX).await, (ids(&created), None));
    let after_first = list(Some(created[0].public_id), 2).await;
    assert_eq!(after_first, (ids(&created[1..3]), Some(created[2].public_id)));
    assert_eq!(list(Some(created[1].public_id), 5).await, (ids(&created[2..]), None));
    assert_eq!(list(Some(created[3].public_id), 5).await, (vec![], None));
}

/// The second archive, at a later time, touches no row, and the sample keeps the time of the first.
#[tokio::test]
async fn archive_by_id_leaves_an_archived_sample_s_time_as_it_was() {
    let (_database, db) = setup().await.unwrap();
    let sample = create(&db, "a").await.unwrap();

    let archived = archive(&db, sample.public_id).await.unwrap().unwrap();
    let again = archive(&db, sample.public_id).await;

    let none = matches!(again, Err(Error::RowCount { found: Found::Exactly(0), .. }));
    assert!(none, "{again:?}");
    let found = db.read(async |conn| samples::find_by_public_id(conn, sample.public_id).await);
    assert_eq!(found.await.unwrap(), Some(archived));
}

/// Each sample in the state it is in, and none twice.
#[tokio::test]
async fn counts_each_sample_in_its_state() {
    let (_database, db) = setup().await.unwrap();
    let count = async || db.read(async |conn| samples::count_by_state(conn).await).await.unwrap();
    assert_eq!(count().await, Counts { active: 0, archived: 0 });

    let mut created = Vec::new();
    for text in ["a", "b", "c"] {
        created.push(create(&db, text).await.unwrap());
    }
    assert_eq!(count().await, Counts { active: 3, archived: 0 });
    archive(&db, created[1].public_id).await.unwrap().unwrap();
    assert_eq!(count().await, Counts { active: 2, archived: 1 });
}

/// The sample of a secret is found by the secret's tag, in any case, archived too, and a tag that
/// no sample holds finds none.
#[tokio::test]
async fn finds_a_sample_by_its_secret_s_tag() {
    let (_database, db) = setup().await.unwrap();
    let first = create(&db, "São Paulo").await.unwrap();
    let second = create(&db, "Rio").await.unwrap();
    let second = archive(&db, second.public_id).await.unwrap().unwrap();
    let find = async |secret: &str| {
        let secret_bidx = tag(secret);
        db.read(async |conn| samples::find_by_secret_bidx(conn, &secret_bidx).await).await.unwrap()
    };

    assert_eq!(find("São Paulo").await, Some(first.clone()));
    assert_eq!(find("SÃO PAULO").await, Some(first));
    assert_eq!(find("rio").await, Some(second));
    assert_eq!(find("Recife").await, None);
}

/// Whether a sample has a secret's tag, in any case, archived too, as the find above would find
/// it: a tag that no sample holds has none.
#[tokio::test]
async fn a_secret_s_tag_exists_where_a_sample_holds_it() {
    let (_database, db) = setup().await.unwrap();
    create(&db, "São Paulo").await.unwrap();
    let archived = create(&db, "Rio").await.unwrap();
    archive(&db, archived.public_id).await.unwrap().unwrap();
    let exists = async |secret: &str| {
        let secret_bidx = tag(secret);
        let exists = db.read(async |conn| samples::exists_by_secret_bidx(conn, &secret_bidx).await);
        exists.await.unwrap()
    };

    for secret in ["São Paulo", "SÃO PAULO", "rio"] {
        assert!(exists(secret).await, "{secret}");
    }
    assert!(!exists("Recife").await);
}

/// A second sample with the first's secret, in another case, is refused by the column's unique
/// index, and leaves the first the one sample.
#[tokio::test]
async fn a_second_sample_with_the_first_s_secret_is_refused_by_the_unique_index() {
    let (_database, db) = setup().await.unwrap();
    let first = create(&db, "São Paulo").await.unwrap();

    let refused = create(&db, "SÃO PAULO").await.unwrap_err();

    let refused = refused.downcast::<Error>().unwrap();
    let Error::Query(DieselError::DatabaseError(DatabaseErrorKind::UniqueViolation, info)) =
        *refused
    else {
        panic!("{refused:?}");
    };
    assert_eq!(info.constraint_name(), Some("samples_secret_bidx_unique"));
    let count = db.read(async |conn| samples::count_by_state(conn).await).await.unwrap();
    assert_eq!(count, Counts { active: 1, archived: 0 });
    let found = db.read(async |conn| samples::find_by_secret_bidx(conn, &tag("são paulo")).await);
    assert_eq!(found.await.unwrap(), Some(first));
}

/// Each sample archived before the time, and no other: not one archived at it, nor one that isn't
/// archived.
#[tokio::test]
async fn deletes_only_the_samples_archived_before_the_time() {
    let (_database, db) = setup().await.unwrap();
    let mut created = Vec::new();
    for text in ["a", "b", "c", "d"] {
        created.push(create(&db, text).await.unwrap());
    }
    let first = archive(&db, created[1].public_id).await.unwrap().unwrap();
    let second = archive(&db, created[2].public_id).await.unwrap().unwrap();
    let batch = NonZeroU16::new(10).unwrap();
    let delete = async |before| {
        let deleted =
            db.write(async |conn| samples::delete_archived_before(conn, before, batch).await);
        deleted.await.unwrap()
    };
    let left = async || {
        let size = NonZeroU16::new(10).unwrap();
        let list = db.read(async |conn| samples::list_after_public_id(conn, None, size).await);
        list.await.unwrap().into_rows()
    };

    assert_eq!(delete(first.archived_at.unwrap()).await, 0);
    assert_eq!(delete(second.archived_at.unwrap()).await, 1);
    assert_eq!(left().await, [created[0].clone(), second, created[3].clone()]);
    assert_eq!(delete(OffsetDateTime::UNIX_EPOCH + time::Duration::days(100_000)).await, 1);
    assert_eq!(left().await, [created[0].clone(), created[3].clone()]);
}

/// A batch of the samples archived longest ago, and no more: of three, archived in an order that
/// isn't that of their ids, a batch of two leaves the last archived.
#[tokio::test]
async fn deletes_a_batch_of_the_samples_archived_longest_ago_at_most() {
    let (_database, db) = setup().await.unwrap();
    let mut created = Vec::new();
    for text in ["a", "b", "c"] {
        created.push(create(&db, text).await.unwrap());
    }
    for index in [2, 0, 1] {
        archive(&db, created[index].public_id).await.unwrap().unwrap();
    }
    let batch = NonZeroU16::new(2).unwrap();
    let delete = async || {
        let before = OffsetDateTime::UNIX_EPOCH + time::Duration::days(100_000);
        let deleted =
            db.write(async |conn| samples::delete_archived_before(conn, before, batch).await);
        deleted.await.unwrap()
    };
    let left = async || {
        let size = NonZeroU16::new(10).unwrap();
        let list = db.read(async |conn| samples::list_after_public_id(conn, None, size).await);
        list.await.unwrap().into_rows()
    };

    assert_eq!(delete().await, 2);
    let ids: Vec<_> = left().await.iter().map(|sample| sample.public_id).collect();
    assert_eq!(ids, [created[1].public_id]);
    assert_eq!(delete().await, 1);
    assert_eq!(delete().await, 0);
    assert_eq!(left().await, []);
}
