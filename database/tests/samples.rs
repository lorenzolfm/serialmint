//! What `queries::samples` holds on its own: the id that an archive target gives is its row's, the
//! bound, the order and the next page of `list_after_public_id`, the counts of each state, a
//! sample found by its secret's tag, whether one has it, and a second one with that tag refused,
//! the guard of `archive_by_id`, which the feature can't reach, as it archives only a sample that
//! it read as not archived, what `delete_archived_before` deletes, the oldest first, a batch at
//! most, and what `find_archived_by_public_ids` finds of the samples that it names.

use std::{
    num::{NonZeroU16, NonZeroUsize},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};

use database::{
    Database, Error, Found, WaitTimeout,
    prelude::*,
    queries::samples::{self, Counts, NewSample, Sample},
    schema,
    types::{
        NonEmptyBytea, NonEmptyText, NonNegativeBigint, NonNegativeInteger, NonNegativeSmallint,
        PositiveBigint, PositiveInteger, PositiveSmallint, Tautology, Uuidv7,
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
fn stepping_clock() -> Arc<database::Clock> {
    let reads = AtomicI64::new(0);
    Arc::new(move || {
        let read = reads.fetch_add(1, Ordering::SeqCst);
        OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(1_762_600_000 + read)
    })
}

async fn setup() -> Result<(database::testing::TestDatabase, Database), database::BuildError> {
    let test_database = database::testing::test_database().await;
    let clock = stepping_clock();
    let database = Database::build_with_clock(
        test_database.url(),
        NonZeroUsize::MIN,
        CONNECTION_WAIT_MAX,
        clock,
    )?;
    Ok((test_database, database))
}

/// A sample whose text is `text`, and whose other values are each the least its rule takes.
fn sample(text: &str) -> Result<NewSample, Box<dyn std::error::Error>> {
    let v7 = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000);
    Ok(NewSample {
        non_empty_text: NonEmptyText::try_from(text.to_owned())?,
        non_empty_bytea: NonEmptyBytea::try_from(vec![0])?,
        positive_smallint: PositiveSmallint::try_from(1)?,
        positive_integer: PositiveInteger::try_from(1)?,
        positive_bigint: PositiveBigint::try_from(1)?,
        non_negative_smallint: NonNegativeSmallint::try_from(0)?,
        non_negative_integer: NonNegativeInteger::try_from(0)?,
        non_negative_bigint: NonNegativeBigint::try_from(0)?,
        tautology: Tautology,
        uuidv7: Uuidv7::try_from(v7)?,
    })
}

/// The tag of `secret` under the testing key.
fn tag(secret: &str) -> samples::SecretBlindIndex {
    samples::SecretBlindIndex::generate(&blind_index::testing::indexes(), secret)
}

/// A sample of [`sample`]'s, with `text` for its secret too, sealed under the testing keys, as the
/// column's class, beside its tag, and no note. So samples of two texts hold two secrets.
async fn create(database: &Database, text: &str) -> Result<Sample, Box<dyn std::error::Error>> {
    let sample = sample(text)?;
    let secret: Ciphertext<samples::SecretClass> = seal::testing::cipher().seal(text)?;
    let secret_blind_index = tag(text);
    let created = database.write(async |connection| {
        samples::create(connection, &sample, &secret, None, &secret_blind_index).await
    });
    Ok(created.await?)
}

/// Archives the sample of `public_id`, with no look at whether it is archived, as the feature's
/// gate would, or `None` where no sample has it.
async fn archive(database: &Database, public_id: Uuidv7) -> Result<Option<Sample>, Error> {
    database
        .write(async |connection| {
            let Some(target) =
                samples::find_archive_target_by_public_id(connection, public_id).await?
            else {
                return Ok(None);
            };
            samples::archive_by_id(connection, target.id).await.map(Some)
        })
        .await
}

/// Each archive target holds the id that its sample's row holds, as a client outside `Database`
/// reads it, and each id finds its own row and no other.
#[tokio::test]
async fn an_archive_target_holds_its_row_s_id_and_that_id_finds_it() {
    let (test_database, database) = setup().await.unwrap();
    let (client, connection) = tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
    tokio::spawn(connection);
    let mut created = Vec::new();
    for text in ["first", "second"] {
        created.push(create(&database, text).await.unwrap());
    }

    let mut ids = Vec::new();
    for sample in &created {
        let public_id = sample.public_id;
        let target = database.read(async |connection| {
            samples::find_archive_target_by_public_id(connection, public_id).await
        });
        ids.push(target.await.unwrap().unwrap().id);
    }

    let rows = client.query("SELECT id FROM samples ORDER BY id", &[]).await.unwrap();
    let stored: Vec<i32> = rows.iter().map(|row| row.get(0)).collect();
    assert_eq!(ids.iter().map(|id| **id).collect::<Vec<_>>(), stored);
    for (id, sample) in ids.into_iter().zip(&created) {
        let found = database.read(async |connection| {
            let find = schema::samples::table.find(id).select(schema::samples::public_id);
            find.load_one::<Uuidv7>(connection).await
        });
        assert_eq!(found.await.unwrap(), sample.public_id);
    }
}

/// Archived ones too, in the order of their public ids, after `after` or from the first, no more
/// than `size`, and the last where more come after it.
#[tokio::test]
async fn lists_at_most_its_size_in_the_order_of_public_ids_after_the_one_given() {
    let (_test_database, database) = setup().await.unwrap();
    let mut created = Vec::new();
    for text in ["a", "b", "c", "d"] {
        created.push(create(&database, text).await.unwrap());
    }
    created[1] = archive(&database, created[1].public_id).await.unwrap().unwrap();
    // A second apart, so in the order they were made in, as their public ids start with it.
    let mut by_public_id = created.clone();
    by_public_id.sort_by_key(|sample| sample.public_id);
    assert_eq!(by_public_id, created);
    let list = async |after, size| {
        let size = NonZeroU16::new(size).unwrap();
        let list = database
            .read(async |connection| samples::list_after_public_id(connection, after, size).await);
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
    let (_test_database, database) = setup().await.unwrap();
    let sample = create(&database, "a").await.unwrap();

    let archived = archive(&database, sample.public_id).await.unwrap().unwrap();
    let again = archive(&database, sample.public_id).await;

    let none = matches!(again, Err(Error::RowCount { found: Found::Exactly(0), .. }));
    assert!(none, "{again:?}");
    let found = database
        .read(async |connection| samples::find_by_public_id(connection, sample.public_id).await);
    assert_eq!(found.await.unwrap(), Some(archived));
}

/// Each sample named that there is, archived or not, with the time of its archive, and none for a
/// public id of no sample, nor for no public id.
#[tokio::test]
async fn finds_whether_each_sample_named_is_archived() {
    let (_test_database, database) = setup().await.unwrap();
    let active = create(&database, "a").await.unwrap();
    let archived = create(&database, "b").await.unwrap();
    create(&database, "c").await.unwrap();
    let archived = archive(&database, archived.public_id).await.unwrap().unwrap();
    let missing = Uuidv7::try_from(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0001));
    let missing = missing.unwrap();
    let find = async |public_ids: Vec<Uuidv7>| {
        let find = database.read(async |connection| {
            samples::find_archived_by_public_ids(connection, &public_ids).await
        });
        let mut found = find.await.unwrap();
        found.sort_by_key(|sample| sample.public_id);
        found
    };

    let named = vec![missing, archived.public_id, active.public_id];
    let expected = [
        samples::Archived { public_id: active.public_id, archived_at: None },
        samples::Archived { public_id: archived.public_id, archived_at: archived.archived_at },
    ];
    assert!(archived.archived_at.is_some(), "{archived:?}");
    assert_eq!(find(named).await, expected);
    assert_eq!(find(vec![missing]).await, []);
    assert_eq!(find(vec![]).await, []);
}

/// Each sample in the state it is in, and none twice.
#[tokio::test]
async fn counts_each_sample_in_its_state() {
    let (_test_database, database) = setup().await.unwrap();
    let count = async || {
        database.read(async |connection| samples::count_by_state(connection).await).await.unwrap()
    };
    assert_eq!(count().await, Counts { active: 0, archived: 0 });

    let mut created = Vec::new();
    for text in ["a", "b", "c"] {
        created.push(create(&database, text).await.unwrap());
    }
    assert_eq!(count().await, Counts { active: 3, archived: 0 });
    archive(&database, created[1].public_id).await.unwrap().unwrap();
    assert_eq!(count().await, Counts { active: 2, archived: 1 });
}

/// The sample of a secret is found by the secret's tag, in any case, archived too, and a tag that
/// no sample holds finds none.
#[tokio::test]
async fn finds_a_sample_by_its_secret_s_tag() {
    let (_test_database, database) = setup().await.unwrap();
    let first = create(&database, "São Paulo").await.unwrap();
    let second = create(&database, "Rio").await.unwrap();
    let second = archive(&database, second.public_id).await.unwrap().unwrap();
    let find = async |secret: &str| {
        let secret_blind_index = tag(secret);
        database
            .read(async |connection| {
                samples::find_by_secret_blind_index(connection, &secret_blind_index).await
            })
            .await
            .unwrap()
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
    let (_test_database, database) = setup().await.unwrap();
    create(&database, "São Paulo").await.unwrap();
    let archived = create(&database, "Rio").await.unwrap();
    archive(&database, archived.public_id).await.unwrap().unwrap();
    let exists = async |secret: &str| {
        let secret_blind_index = tag(secret);
        let exists = database.read(async |connection| {
            samples::exists_by_secret_blind_index(connection, &secret_blind_index).await
        });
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
    let (_test_database, database) = setup().await.unwrap();
    let first = create(&database, "São Paulo").await.unwrap();

    let refused = create(&database, "SÃO PAULO").await.unwrap_err();

    let refused = refused.downcast::<Error>().unwrap();
    let Error::Query(DieselError::DatabaseError(DatabaseErrorKind::UniqueViolation, info)) =
        *refused
    else {
        panic!("{refused:?}");
    };
    assert_eq!(info.constraint_name(), Some("samples_secret_blind_index_unique"));
    let count =
        database.read(async |connection| samples::count_by_state(connection).await).await.unwrap();
    assert_eq!(count, Counts { active: 1, archived: 0 });
    let found = database.read(async |connection| {
        samples::find_by_secret_blind_index(connection, &tag("são paulo")).await
    });
    assert_eq!(found.await.unwrap(), Some(first));
}

/// Each sample archived before the time, and no other: not one archived at it, nor one that isn't
/// archived.
#[tokio::test]
async fn deletes_only_the_samples_archived_before_the_time() {
    let (_test_database, database) = setup().await.unwrap();
    let mut created = Vec::new();
    for text in ["a", "b", "c", "d"] {
        created.push(create(&database, text).await.unwrap());
    }
    let first = archive(&database, created[1].public_id).await.unwrap().unwrap();
    let second = archive(&database, created[2].public_id).await.unwrap().unwrap();
    let batch = NonZeroU16::new(10).unwrap();
    let delete = async |before| {
        let deleted = database.write(async |connection| {
            samples::delete_archived_before(connection, before, batch).await
        });
        deleted.await.unwrap()
    };
    let left = async || {
        let size = NonZeroU16::new(10).unwrap();
        let list = database
            .read(async |connection| samples::list_after_public_id(connection, None, size).await);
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
    let (_test_database, database) = setup().await.unwrap();
    let mut created = Vec::new();
    for text in ["a", "b", "c"] {
        created.push(create(&database, text).await.unwrap());
    }
    for index in [2, 0, 1] {
        archive(&database, created[index].public_id).await.unwrap().unwrap();
    }
    let batch = NonZeroU16::new(2).unwrap();
    let delete = async || {
        let before = OffsetDateTime::UNIX_EPOCH + time::Duration::days(100_000);
        let deleted = database.write(async |connection| {
            samples::delete_archived_before(connection, before, batch).await
        });
        deleted.await.unwrap()
    };
    let left = async || {
        let size = NonZeroU16::new(10).unwrap();
        let list = database
            .read(async |connection| samples::list_after_public_id(connection, None, size).await);
        list.await.unwrap().into_rows()
    };

    assert_eq!(delete().await, 2);
    let ids: Vec<_> = left().await.iter().map(|sample| sample.public_id).collect();
    assert_eq!(ids, [created[1].public_id]);
    assert_eq!(delete().await, 1);
    assert_eq!(delete().await, 0);
    assert_eq!(left().await, []);
}
