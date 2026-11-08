//! The worked example of every domain and of one feature through every layer, which a copy follows
//! and then deletes: a sample, which holds a value of each domain, and which a client makes, finds
//! by its public id, lists in pages and archives once.
//!
//! Each function is one transaction, in the order: reads, refusal gates, writes, success. A refusal
//! is an outcome, `Ok`, returned before the first write, so the transaction that commits it wrote
//! nothing. An `Err` is a failure of the database, and never a way to roll back.

use db::{
    Db, Error,
    queries::samples::{self, NewSample, Sample},
    types::Uuidv7,
};

/// Stores `sample`, and gives it back as stored, under the public id that it was given.
pub async fn create(db: &Db, sample: NewSample) -> Result<Sample, Error> {
    db.write(async move |conn| samples::create(conn, &sample).await).await
}

/// The sample that `public_id` names, archived or not, or `None` where there is none.
pub async fn get(db: &Db, public_id: Uuidv7) -> Result<Option<Sample>, Error> {
    db.read(async move |conn| samples::find_by_public_id(conn, public_id).await).await
}

/// How many samples a page holds at most: from 1 to [`PageSize::MAX`], so that a read of a page is
/// bounded whatever the client asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageSize(u8);

impl PageSize {
    pub const MAX: Self = Self(100);

    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// Why a number isn't a [`PageSize`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageSizeError {
    Zero,
    AboveMax,
}

impl std::fmt::Display for PageSizeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Zero => formatter.write_str("is zero"),
            Self::AboveMax => write!(formatter, "is more than {}", PageSize::MAX.0),
        }
    }
}

impl std::error::Error for PageSizeError {}

impl TryFrom<u32> for PageSize {
    type Error = PageSizeError;

    fn try_from(size: u32) -> Result<Self, Self::Error> {
        if size == 0 {
            return Err(PageSizeError::Zero);
        }
        match u8::try_from(size) {
            Ok(size) if size <= Self::MAX.0 => Ok(Self(size)),
            _ => Err(PageSizeError::AboveMax),
        }
    }
}

/// Samples in the order of their public ids, and where the next page starts, if one does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub samples: Vec<Sample>,
    /// The public id of the last sample, where more come after it, and `None` where none do.
    pub next_after: Option<Uuidv7>,
}

/// Up to `size` samples, archived ones too, in the order of their public ids, after `after` or
/// from the first. A page whose `next_after` is set has a next one, which starts after it.
///
/// It reads one sample more than `size`, which it doesn't give back, to say whether more come.
pub async fn list(db: &Db, after: Option<Uuidv7>, size: PageSize) -> Result<Page, Error> {
    // One more than the page, a count of rows and not an index, which says whether more come.
    let limit = u16::from(size.get()) + 1;
    let size = usize::from(size.get());
    db.read(async move |conn| {
        let mut samples = samples::list_after_public_id(conn, after, limit).await?;

        let next_after = if samples.len() > size {
            samples.truncate(size);
            // A page that has more is full, and so holds a sample, as its size is at least 1.
            assert_eq!(samples.len(), size);
            samples.last().map(|last| last.public_id)
        } else {
            None
        };
        assert!(samples.len() <= size, "{} samples", samples.len());
        Ok(Page { samples, next_after })
    })
    .await
}

/// What archiving a sample came to: archived now, or one of the two refusals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveOutcome {
    /// As stored, with the time of its archiving.
    Archived(Sample),
    /// No sample has that public id.
    NotFound,
    /// The sample was archived already, and keeps the time it was archived at.
    AlreadyArchived,
}

/// Archives the sample that `public_id` names, at the transaction's time, unless it is archived
/// already.
pub async fn archive(db: &Db, public_id: Uuidv7) -> Result<ArchiveOutcome, Error> {
    db.write(async move |conn| {
        // Reads.
        let target = samples::find_archive_target_by_public_id(conn, public_id).await?;

        // Refusal gates, before the first write.
        let Some(target) = target else {
            return Ok(ArchiveOutcome::NotFound);
        };
        if target.archived {
            return Ok(ArchiveOutcome::AlreadyArchived);
        }

        // Writes.
        let sample = samples::archive_by_id(conn, target.id).await?;
        // The id that the target held is the row that `public_id` names.
        assert_eq!(sample.public_id, public_id);

        // Success.
        Ok(ArchiveOutcome::Archived(sample))
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::{
        num::NonZeroUsize,
        sync::{
            Arc,
            atomic::{AtomicI64, Ordering},
        },
        time::Duration,
    };

    use db::{
        Db, WaitTimeout,
        queries::samples::{NewSample, Sample},
        testing::Database,
        types::{
            NonEmptyBytea, NonEmptyText, NonNegBigint, NonNegInt, NonNegSmallint, PosBigint,
            PosInt, PosSmallint, Tautology, Uuidv7,
        },
    };
    use time::OffsetDateTime;
    use tokio_postgres::NoTls;

    use super::{ArchiveOutcome, Page, PageSize, PageSizeError, archive, create, get, list};

    /// Far more than any test here waits for a connection.
    const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

    /// The first time of the clock, in 2026, with microseconds, which a `timestamptz` keeps.
    const START_MICROS: i64 = 1_762_600_000_123_456;

    /// The time of the clock's `read`th read: a second further on at each.
    fn at(read: i64) -> OffsetDateTime {
        let micros = i128::from(START_MICROS + read * 1_000_000);
        OffsetDateTime::from_unix_timestamp_nanos(micros * 1_000).unwrap()
    }

    /// A database of the test's own, on `connections` connections, whose clock reads [`at`] of
    /// each read in turn, one for each attempt at a transaction.
    async fn setup(connections: usize) -> (Database, Db) {
        let database = db::testing::database().await;
        let reads = AtomicI64::new(0);
        let clock = Arc::new(move || at(reads.fetch_add(1, Ordering::SeqCst)));
        let connections = NonZeroUsize::new(connections).unwrap();
        let db = Db::build_with_clock(database.url(), connections, CONNECTION_WAIT_MAX, clock);
        (database, db.unwrap())
    }

    /// A sample whose text is `text`, and whose other values are each the least its rule takes.
    fn sample(text: &str) -> NewSample {
        let v7 = uuid::Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000);
        NewSample {
            non_empty_text: NonEmptyText::try_from(text.to_owned()).unwrap(),
            non_empty_bytea: NonEmptyBytea::try_from(vec![0]).unwrap(),
            pos_smallint: PosSmallint::try_from(1).unwrap(),
            pos_int: PosInt::try_from(1).unwrap(),
            pos_bigint: PosBigint::try_from(1).unwrap(),
            non_neg_smallint: NonNegSmallint::try_from(0).unwrap(),
            non_neg_int: NonNegInt::try_from(0).unwrap(),
            non_neg_bigint: NonNegBigint::try_from(0).unwrap(),
            tautology: Tautology,
            uuidv7: Uuidv7::try_from(v7).unwrap(),
        }
    }

    #[tokio::test]
    async fn creates_a_sample_at_the_transaction_s_time_and_gets_it_by_its_public_id() {
        let (_database, db) = setup(1).await;

        let created = create(&db, sample("a sample")).await.unwrap();

        assert_eq!(created.values, sample("a sample"));
        assert_eq!((created.created_at, created.archived_at), (at(0), None));
        // The public id starts with the same time, to the millisecond.
        let (seconds, nanos) = created.public_id.get_timestamp().unwrap().to_unix();
        let millis = i64::try_from(seconds).unwrap() * 1_000 + i64::from(nanos / 1_000_000);
        assert_eq!(millis, START_MICROS / 1_000);
        assert_eq!(get(&db, created.public_id).await.unwrap(), Some(created));
    }

    /// Neither a read nor an archive finds a sample that isn't there, and the archive writes none.
    #[tokio::test]
    async fn a_public_id_of_no_sample_is_found_by_neither_get_nor_archive() {
        let (database, db) = setup(1).await;
        let other = create(&db, sample("another")).await.unwrap();
        let none = uuid::Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0001);
        let none = Uuidv7::try_from(none).unwrap();

        assert_eq!(get(&db, none).await.unwrap(), None);
        assert_eq!(archive(&db, none).await.unwrap(), ArchiveOutcome::NotFound);
        assert_eq!(get(&db, other.public_id).await.unwrap(), Some(other));
        let (client, connection) = tokio_postgres::connect(database.url(), NoTls).await.unwrap();
        tokio::spawn(connection);
        let rows: i64 = client.query_one("SELECT count(*) FROM samples", &[]).await.unwrap().get(0);
        assert_eq!(rows, 1);
    }

    /// The second archive is refused before it writes, so the row isn't touched at all: its time
    /// stays the first one, and so does `xmin`, the transaction that last wrote it, which an update
    /// that set the same time would also change.
    #[tokio::test]
    async fn archives_a_sample_once_and_refuses_the_second_writing_nothing() {
        let (database, db) = setup(1).await;
        let (client, connection) = tokio_postgres::connect(database.url(), NoTls).await.unwrap();
        tokio::spawn(connection);
        let written = async || {
            let select = "SELECT xmin::text FROM samples";
            client.query_one(select, &[]).await.unwrap().get::<_, String>(0)
        };
        let created = create(&db, sample("a sample")).await.unwrap();

        let archived = archive(&db, created.public_id).await.unwrap();
        let expected = Sample { archived_at: Some(at(1)), ..created.clone() };
        assert_eq!(archived, ArchiveOutcome::Archived(expected.clone()));
        let written_by_archive = written().await;

        assert_eq!(archive(&db, created.public_id).await.unwrap(), ArchiveOutcome::AlreadyArchived);
        assert_eq!(written().await, written_by_archive);
        assert_eq!(get(&db, created.public_id).await.unwrap(), Some(expected));
    }

    /// Two at once, each on a connection of its own, archive it once, whichever way they
    /// interleave. The one that loses fails to serialize, runs again from its read, and is refused.
    #[tokio::test]
    async fn two_archives_at_once_archive_the_sample_once() {
        let (_database, db) = setup(2).await;
        let created = create(&db, sample("a sample")).await.unwrap();

        let (first, second) =
            tokio::join!(archive(&db, created.public_id), archive(&db, created.public_id));

        let mut outcomes = [first.unwrap(), second.unwrap()];
        outcomes.sort_by_key(|outcome| matches!(outcome, ArchiveOutcome::AlreadyArchived));
        let [ArchiveOutcome::Archived(archived), ArchiveOutcome::AlreadyArchived] = &outcomes
        else {
            panic!("{outcomes:?}");
        };
        assert_eq!(get(&db, created.public_id).await.unwrap().as_ref(), Some(archived));
    }

    /// From 1 to 100, and nothing that a `u8` would wrap into that, as 257 would to 1.
    #[test]
    fn a_page_size_is_from_1_to_100() {
        for size in [1, 2, 99, 100] {
            let taken = PageSize::try_from(size).map(PageSize::get);
            assert_eq!(taken, Ok(u8::try_from(size).unwrap()));
        }
        assert_eq!(PageSize::try_from(0), Err(PageSizeError::Zero));
        for size in [101, 255, 256, 257, 356, u32::MAX] {
            assert_eq!(PageSize::try_from(size), Err(PageSizeError::AboveMax), "{size}");
        }
        assert_eq!(PageSize::MAX.get(), 100);
    }

    /// Every sample, archived too, in the order of their public ids, a page at a time. A page that
    /// ends with exactly the samples left says so, and has no next one.
    #[tokio::test]
    async fn lists_every_sample_once_in_pages_in_the_order_of_their_public_ids() {
        let (_database, db) = setup(1).await;
        let mut created = Vec::new();
        for text in ["a", "b", "c", "d", "e"] {
            created.push(create(&db, sample(text)).await.unwrap());
        }
        let ArchiveOutcome::Archived(archived) = archive(&db, created[2].public_id).await.unwrap()
        else {
            panic!("not archived");
        };
        created[2] = archived;
        // A second apart, so in the order they were made in, as their public ids start with it.
        let mut by_public_id = created.clone();
        by_public_id.sort_by_key(|sample| sample.public_id);
        assert_eq!(by_public_id, created);
        let page = |samples: &[Sample], next_after: Option<&Sample>| Page {
            samples: samples.to_vec(),
            next_after: next_after.map(|sample| sample.public_id),
        };
        let list =
            async |after, size| list(&db, after, PageSize::try_from(size).unwrap()).await.unwrap();

        // Each page after the one before's next_after, as a client walks them.
        let first = list(None, 2).await;
        let second = list(first.next_after, 2).await;
        let third = list(second.next_after, 2).await;
        let expected = [
            page(&created[0..2], Some(&created[1])),
            page(&created[2..4], Some(&created[3])),
            page(&created[4..], None),
        ];
        assert_eq!([first, second, third], expected);

        assert_eq!(list(None, 5).await, page(&created, None));
        assert_eq!(list(None, 4).await, page(&created[..4], Some(&created[3])));
        assert_eq!(list(Some(created[4].public_id), 2).await, page(&[], None));
    }
}
