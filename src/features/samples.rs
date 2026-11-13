use std::{
    fmt,
    num::{NonZeroU8, NonZeroU16, NonZeroU32},
    time::Duration,
};

use blind_index::Indexes;
use database::{
    Database, Page,
    queries::samples::{self, Archived, Counts, NewSample, SecretBlindIndex},
    types::{BlindIndex, NonEmptyText, NonEmptyTextError, Uuidv7},
};
use opentelemetry::{KeyValue, global};
use seal::{Open, OpenError, Seal, SealError};
use stop::Stop;
use telemetry::METRICS_INTERVAL;
use time::OffsetDateTime;
use tokio::time::sleep;

use crate::{
    cron::{self, Cron},
    outbox::{self, Address, Context, Message, MessageId, Outgoing, Outside},
    watch::{Hub, Opened, READ_KEYS_MAX, Topic, Values, Version, Versioned, Watch},
};

#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub public_id: Uuidv7,
    pub created_at: OffsetDateTime,
    pub archived_at: Option<OffsetDateTime>,
    pub secret: NonEmptyText,
    pub note: Option<NonEmptyText>,
    pub values: NewSample,
}

impl Sample {
    fn of(stored: samples::Sample, secret: NonEmptyText, note: Option<NonEmptyText>) -> Self {
        let samples::Sample {
            public_id,
            created_at,
            archived_at,
            secret: _,
            secret_blind_index: _,
            note: _,
            values,
        } = stored;
        Self { public_id, created_at, archived_at, secret, note, values }
    }

    fn opened(
        cipher: &impl Open,
        indexes: &Indexes,
        stored: samples::Sample,
    ) -> Result<Self, Error> {
        let (secret, note): (String, Option<String>) =
            cipher.open(&(&stored.secret, &stored.note)).map_err(Error::Open)?;
        let secret = NonEmptyText::try_from(secret).map_err(Error::NotText)?;
        let note = note.map(NonEmptyText::try_from).transpose().map_err(Error::NotText)?;
        if BlindIndex::from(&SecretBlindIndex::generate(indexes, &secret))
            != stored.secret_blind_index
        {
            return Err(Error::TagNotSecret);
        }
        Ok(Self::of(stored, secret, note))
    }
}

#[derive(Debug)]
pub enum Error {
    Database(database::Error),
    Seal(SealError),
    Open(OpenError),
    NotText(NonEmptyTextError),
    TagNotSecret,
}

impl From<database::Error> for Error {
    fn from(error: database::Error) -> Self {
        Self::Database(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => error.fmt(formatter),
            Self::Seal(error) => {
                write!(formatter, "a sample's secret or note didn't seal: {error}")
            },
            Self::Open(error) => {
                write!(formatter, "a sample's secret or note didn't open: {error}")
            },
            Self::NotText(error) => {
                write!(formatter, "a sample's secret or note opened to text that {error}")
            },
            Self::TagNotSecret => {
                formatter.write_str("a sample's secret_blind_index isn't the tag of its secret")
            },
        }
    }
}

impl std::error::Error for Error {}

#[derive(Debug, PartialEq)]
pub enum CreateOutcome<S = Sample> {
    Created(S),
    SecretTaken,
}

pub async fn create(
    database: &Database,
    cipher: &impl Seal,
    indexes: &Indexes,
    sample: NewSample,
    secret: NonEmptyText,
    note: Option<NonEmptyText>,
) -> Result<CreateOutcome, Error> {
    let (sealed, sealed_note) = cipher.seal(&(&*secret, note.as_deref())).map_err(Error::Seal)?;
    let tag = SecretBlindIndex::generate(indexes, &secret);
    let outcome = database.write(async move |connection| {
        let taken = samples::exists_by_secret_blind_index(connection, &tag).await?;

        if taken {
            return Ok(CreateOutcome::SecretTaken);
        }

        let stored =
            samples::create(connection, &sample, &sealed, sealed_note.as_ref(), &tag).await?;
        let created = Outgoing::new(&Created { public_id: *stored.public_id });
        let created = created.unwrap_or_else(|error| unreachable!("a uuid is JSON: {error}"));
        outbox::send(connection, &created).await?;

        Ok(CreateOutcome::Created(stored))
    });
    match outcome.await? {
        CreateOutcome::Created(stored) => {
            Ok(CreateOutcome::Created(Sample::of(stored, secret, note)))
        },
        CreateOutcome::SecretTaken => Ok(CreateOutcome::SecretTaken),
    }
}

pub async fn get(
    database: &Database,
    cipher: &impl Open,
    indexes: &Indexes,
    public_id: Uuidv7,
) -> Result<Option<Sample>, Error> {
    let stored = database
        .read(async move |connection| samples::find_by_public_id(connection, public_id).await)
        .await?;
    stored.map(|stored| Sample::opened(cipher, indexes, stored)).transpose()
}

pub async fn find_by_secret(
    database: &Database,
    cipher: &impl Open,
    indexes: &Indexes,
    secret: &NonEmptyText,
) -> Result<Option<Sample>, Error> {
    let tag = SecretBlindIndex::generate(indexes, secret);
    let stored = database
        .read(async move |connection| samples::find_by_secret_blind_index(connection, &tag).await)
        .await?;
    stored.map(|stored| Sample::opened(cipher, indexes, stored)).transpose()
}

#[derive(Debug, PartialEq)]
pub struct PageSize(NonZeroU8);

impl PageSize {
    pub const MAX: Self = Self(NonZeroU8::new(100).expect("100 isn't zero"));

    #[must_use]
    pub const fn get(self) -> u8 {
        self.0.get()
    }
}

#[derive(Debug, PartialEq)]
pub enum PageSizeError {
    Zero,
    AboveMax,
}

impl std::fmt::Display for PageSizeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Zero => formatter.write_str("is zero"),
            Self::AboveMax => write!(formatter, "is more than {}", PageSize::MAX.get()),
        }
    }
}

impl std::error::Error for PageSizeError {}

impl TryFrom<u32> for PageSize {
    type Error = PageSizeError;

    fn try_from(size: u32) -> Result<Self, Self::Error> {
        let size = NonZeroU32::new(size).ok_or(PageSizeError::Zero)?;
        match NonZeroU8::try_from(size) {
            Ok(size) if size <= Self::MAX.0 => Ok(Self(size)),
            _ => Err(PageSizeError::AboveMax),
        }
    }
}

pub async fn list(
    database: &Database,
    cipher: &impl Open,
    indexes: &Indexes,
    after: Option<Uuidv7>,
    size: PageSize,
) -> Result<Page<Sample>, Error> {
    let size = NonZeroU16::from(size.0);
    let page = database
        .read(async move |connection| samples::list_after_public_id(connection, after, size).await);
    page.await?.try_map(|stored| Sample::opened(cipher, indexes, stored))
}

#[derive(Debug, PartialEq)]
pub enum ArchiveOutcome<S = Sample> {
    Archived(S),
    NotFound,
    AlreadyArchived,
}

pub async fn archive(
    database: &Database,
    cipher: &impl Open,
    indexes: &Indexes,
    public_id: Uuidv7,
) -> Result<ArchiveOutcome, Error> {
    let outcome = database.write(async move |connection| {
        let target = samples::find_archive_target_by_public_id(connection, public_id).await?;

        let Some(target) = target else {
            return Ok(ArchiveOutcome::NotFound);
        };
        if target.archived {
            return Ok(ArchiveOutcome::AlreadyArchived);
        }

        let sample = samples::archive_by_id(connection, target.id).await?;
        assert_eq!(sample.public_id, public_id);

        Ok(ArchiveOutcome::Archived(sample))
    });
    match outcome.await? {
        ArchiveOutcome::Archived(stored) => {
            Sample::opened(cipher, indexes, stored).map(ArchiveOutcome::Archived)
        },
        ArchiveOutcome::NotFound => Ok(ArchiveOutcome::NotFound),
        ArchiveOutcome::AlreadyArchived => Ok(ArchiveOutcome::AlreadyArchived),
    }
}

pub struct Archival;

impl Watch for Archival {
    const TOPIC: Topic = Topic::new("sample");

    type Key = Uuidv7;

    type Value = Option<OffsetDateTime>;

    fn key(text: &str) -> Option<Uuidv7> {
        let uuid = uuid::Uuid::try_parse(text).ok()?;
        Uuidv7::try_from(uuid).ok()
    }

    async fn read(
        connection: &mut database::ReadConnection<'_>,
        public_ids: &[Uuidv7],
    ) -> Result<Values<Self>, database::Error> {
        assert!(public_ids.len() <= READ_KEYS_MAX, "{} public ids", public_ids.len());
        let found = samples::find_archived_by_public_ids(connection, public_ids).await?;
        let versioned = |Archived { public_id, archived_at }| {
            let version = Version::new(if archived_at.is_some() { 2 } else { 1 });
            (public_id, Versioned { version, value: archived_at })
        };
        Ok(found.into_iter().map(versioned).collect())
    }

    fn is_last(archived_at: &Self::Value) -> bool {
        archived_at.is_some()
    }
}

pub async fn watch(
    database: &Database,
    hub: &Hub<Archival>,
    public_id: Uuidv7,
) -> Result<Opened<Archival>, database::Error> {
    hub.open(database, public_id).await
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Created {
    pub public_id: uuid::Uuid,
}

impl Message for Created {
    const ADDRESS: Address = Address::new("sample-created");
}

impl Outside for Created {
    #[expect(
        clippy::unused_async_trait_impl,
        reason = "a stand-in for a call outside, which a copy's handler awaits"
    )]
    async fn handle(_context: Context, id: MessageId, created: Self) -> Result<(), outbox::Error> {
        let public_id = created.public_id;
        tracing::info!(message.id = %*id, sample.public_id = %public_id, "a sample was created");
        Ok(())
    }
}

pub const ARCHIVED_FOR: Duration = Duration::from_hours(30 * 24);

pub const PURGE_BATCH_ROWS_MAX: NonZeroU16 = NonZeroU16::new(1000).unwrap();

pub const PURGE_BATCHES_MAX: NonZeroU16 = NonZeroU16::new(50).unwrap();

pub const PURGE_ARCHIVED: Cron = Cron::new(
    "purge-archived-samples",
    Duration::from_hours(1),
    Duration::from_secs(60),
    |context, stop| {
        Box::pin(async move {
            let batch = || purge_archived(&context.database);
            let (rows_max, batches_max) = (PURGE_BATCH_ROWS_MAX, PURGE_BATCHES_MAX);
            let deleted = cron::delete_in_batches(&stop, rows_max, batches_max, batch).await?;
            tracing::info!(purged = deleted.rows, "purged the samples archived long ago");
            Ok(deleted.end)
        })
    },
);

pub async fn purge_archived(database: &Database) -> Result<usize, database::Error> {
    database
        .write(async |connection| {
            let before = connection.now().get() - ARCHIVED_FOR;
            samples::delete_archived_before(connection, before, PURGE_BATCH_ROWS_MAX).await
        })
        .await
}

pub async fn gauge(database: Database, stop: Stop) {
    let gauge = global::meter(env!("CARGO_PKG_NAME"))
        .u64_gauge("scaffold.samples")
        .with_unit("{sample}")
        .with_description("The samples that the database holds, by state, from the leader alone")
        .build();
    loop {
        let read = database.read(async |connection| samples::count_by_state(connection).await);
        let counted = tokio::select! {
            () = stop.closed() => return,
            counted = read => counted,
        };
        match counted {
            Ok(Counts { active, archived }) => {
                gauge.record(active, &[KeyValue::new("sample.state", "active")]);
                gauge.record(archived, &[KeyValue::new("sample.state", "archived")]);
            },
            Err(error) => tracing::warn!(%error, "the samples weren't counted"),
        }
        tokio::select! {
            () = stop.closed() => return,
            () = sleep(METRICS_INTERVAL) => {},
        }
    }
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

    use database::{
        Database, WaitTimeout,
        queries::samples::NewSample,
        testing::TestDatabase,
        types::{
            NonEmptyBytea, NonEmptyText, NonNegativeBigint, NonNegativeInteger,
            NonNegativeSmallint, PositiveBigint, PositiveInteger, PositiveSmallint, Tautology,
            Uuidv7,
        },
    };
    use time::OffsetDateTime;
    use tokio_postgres::NoTls;

    use super::{ArchiveOutcome, CreateOutcome, Created, Error, PageSize, PageSizeError, Sample};

    const SECRET: &str = "123.456.789-09";

    fn secret(text: &str) -> NonEmptyText {
        NonEmptyText::try_from(text.to_owned()).unwrap()
    }

    async fn create(database: &Database, sample: NewSample) -> Result<Sample, Error> {
        let secret = sample.non_empty_text.clone();
        create_with_secret(database, sample, &secret).await.map(created)
    }

    async fn create_with_secret(
        database: &Database,
        sample: NewSample,
        secret: &str,
    ) -> Result<CreateOutcome, Error> {
        create_with_note(database, sample, secret, None).await
    }

    async fn create_with_note(
        database: &Database,
        sample: NewSample,
        secret: &str,
        note: Option<&str>,
    ) -> Result<CreateOutcome, Error> {
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let note = note.map(self::secret);
        super::create(database, &cipher, &indexes, sample, self::secret(secret), note).await
    }

    fn created(outcome: CreateOutcome) -> Sample {
        let CreateOutcome::Created(sample) = outcome else {
            panic!("{outcome:?}");
        };
        sample
    }

    async fn find_by_secret(database: &Database, secret: &str) -> Result<Option<Sample>, Error> {
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        super::find_by_secret(database, &cipher, &indexes, &self::secret(secret)).await
    }

    async fn get(database: &Database, public_id: Uuidv7) -> Result<Option<Sample>, Error> {
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        super::get(database, &cipher, &indexes, public_id).await
    }

    async fn list(
        database: &Database,
        after: Option<Uuidv7>,
        size: PageSize,
    ) -> Result<database::Page<Sample>, Error> {
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        super::list(database, &cipher, &indexes, after, size).await
    }

    async fn archive(database: &Database, public_id: Uuidv7) -> Result<ArchiveOutcome, Error> {
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        super::archive(database, &cipher, &indexes, public_id).await
    }

    const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

    const START_MICROSECONDS: i64 = 1_762_600_000_123_456;

    fn at(read: i64) -> OffsetDateTime {
        let microseconds = i128::from(START_MICROSECONDS + read * 1_000_000);
        OffsetDateTime::from_unix_timestamp_nanos(microseconds * 1_000).unwrap()
    }

    async fn setup(connections: usize) -> (TestDatabase, Database) {
        let test_database = database::testing::test_database().await;
        let reads = AtomicI64::new(0);
        let clock = Arc::new(move || at(reads.fetch_add(1, Ordering::SeqCst)));
        let connections = NonZeroUsize::new(connections).unwrap();
        let database = Database::build_with_clock(
            test_database.url(),
            connections,
            CONNECTION_WAIT_MAX,
            clock,
        );
        (test_database, database.unwrap())
    }

    fn sample(text: &str) -> NewSample {
        let v7 = uuid::Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000);
        NewSample {
            non_empty_text: NonEmptyText::try_from(text.to_owned()).unwrap(),
            non_empty_bytea: NonEmptyBytea::try_from(vec![0]).unwrap(),
            positive_smallint: PositiveSmallint::try_from(1).unwrap(),
            positive_integer: PositiveInteger::try_from(1).unwrap(),
            positive_bigint: PositiveBigint::try_from(1).unwrap(),
            non_negative_smallint: NonNegativeSmallint::try_from(0).unwrap(),
            non_negative_integer: NonNegativeInteger::try_from(0).unwrap(),
            non_negative_bigint: NonNegativeBigint::try_from(0).unwrap(),
            tautology: Tautology,
            uuidv7: Uuidv7::try_from(v7).unwrap(),
        }
    }

    #[tokio::test]
    async fn creates_a_sample_at_the_transaction_s_time_and_gets_it_by_its_public_id() {
        let (_test_database, database) = setup(1).await;

        let created = create(&database, sample("a sample")).await.unwrap();

        assert_eq!(
            (created.values.clone(), created.secret.clone(), created.note.clone()),
            (sample("a sample"), secret("a sample"), None)
        );
        assert_eq!((created.created_at, created.archived_at), (at(0), None));
        let (seconds, nanoseconds) = created.public_id.get_timestamp().unwrap().to_unix();
        let milliseconds =
            i64::try_from(seconds).unwrap() * 1_000 + i64::from(nanoseconds / 1_000_000);
        assert_eq!(milliseconds, START_MICROSECONDS / 1_000);
        assert_eq!(get(&database, created.public_id).await.unwrap(), Some(created));
    }

    #[tokio::test]
    async fn a_public_id_of_no_sample_is_found_by_neither_get_nor_archive() {
        let (test_database, database) = setup(1).await;
        let other = create(&database, sample("another")).await.unwrap();
        let none = uuid::Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0001);
        let none = Uuidv7::try_from(none).unwrap();

        assert_eq!(get(&database, none).await.unwrap(), None);
        assert_eq!(archive(&database, none).await.unwrap(), ArchiveOutcome::NotFound);
        assert_eq!(get(&database, other.public_id).await.unwrap(), Some(other));
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
        tokio::spawn(connection);
        let rows: i64 = client.query_one("SELECT count(*) FROM samples", &[]).await.unwrap().get(0);
        assert_eq!(rows, 1);
    }

    #[tokio::test]
    async fn archives_a_sample_once_and_refuses_the_second_writing_nothing() {
        let (test_database, database) = setup(1).await;
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
        tokio::spawn(connection);
        let written = async || {
            let select = "SELECT xmin::text FROM samples";
            client.query_one(select, &[]).await.unwrap().get::<_, String>(0)
        };
        let created = create(&database, sample("a sample")).await.unwrap();

        let archived = archive(&database, created.public_id).await.unwrap();
        let expected = Sample { archived_at: Some(at(1)), ..created.clone() };
        assert_eq!(archived, ArchiveOutcome::Archived(expected.clone()));
        let written_by_archive = written().await;

        assert_eq!(
            archive(&database, created.public_id).await.unwrap(),
            ArchiveOutcome::AlreadyArchived
        );
        assert_eq!(written().await, written_by_archive);
        assert_eq!(get(&database, created.public_id).await.unwrap(), Some(expected));
    }

    #[tokio::test]
    async fn two_archives_at_once_archive_the_sample_once() {
        let (_test_database, database) = setup(2).await;
        let created = create(&database, sample("a sample")).await.unwrap();

        let (first, second) = tokio::join!(
            archive(&database, created.public_id),
            archive(&database, created.public_id)
        );

        let mut outcomes = [first.unwrap(), second.unwrap()];
        outcomes.sort_by_key(|outcome| matches!(outcome, ArchiveOutcome::AlreadyArchived));
        let [ArchiveOutcome::Archived(archived), ArchiveOutcome::AlreadyArchived] = &outcomes
        else {
            panic!("{outcomes:?}");
        };
        assert_eq!(get(&database, created.public_id).await.unwrap().as_ref(), Some(archived));
    }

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

    #[tokio::test]
    async fn lists_every_sample_once_in_pages_in_the_order_of_their_public_ids() {
        let (_test_database, database) = setup(1).await;
        let mut created = Vec::new();
        for text in ["a", "b", "c", "d", "e"] {
            created.push(create(&database, sample(text)).await.unwrap());
        }
        let ArchiveOutcome::Archived(archived) =
            archive(&database, created[2].public_id).await.unwrap()
        else {
            panic!("not archived");
        };
        created[2] = archived;
        let mut by_public_id = created.clone();
        by_public_id.sort_by_key(|sample| sample.public_id);
        assert_eq!(by_public_id, created);
        let page = |samples: &[Sample], next_after: Option<&Sample>| {
            (samples.to_vec(), next_after.map(|sample| sample.public_id))
        };
        let list = async |after, size| {
            let page = list(&database, after, PageSize::try_from(size).unwrap()).await.unwrap();
            let next_after = page.more_after().map(|last| last.public_id);
            (page.into_rows(), next_after)
        };

        let first = list(None, 2).await;
        let second = list(first.1, 2).await;
        let third = list(second.1, 2).await;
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

    #[tokio::test]
    async fn a_secret_reads_back_as_written_and_is_stored_sealed() {
        use seal::Open;

        let (test_database, database) = setup(1).await;
        let created =
            created(create_with_secret(&database, sample("a"), "São Paulo, 1").await.unwrap());
        assert_eq!(&*created.secret, "São Paulo, 1");
        let got = get(&database, created.public_id).await.unwrap().unwrap();
        let listed = list(&database, None, PageSize::MAX).await.unwrap().into_rows();
        assert_eq!((&got, listed.as_slice()), (&created, std::slice::from_ref(&created)));

        let (client, connection) =
            tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
        tokio::spawn(connection);
        let select = "SELECT secret::bytea, to_jsonb(samples)::text FROM samples";
        let row = client.query_one(select, &[]).await.unwrap();
        let (sealed, row): (Vec<u8>, String) = (row.get(0), row.get(1));
        let plaintext = "São Paulo, 1".as_bytes();
        assert!(!sealed.windows(plaintext.len()).any(|window| window == plaintext), "{sealed:?}");
        assert!(!row.contains("São Paulo"), "{row}");
        assert_eq!(sealed[..2], [0x00, 0x01]);
        let opened = seal::testing::cipher()
            .open::<database::queries::samples::SecretClass, String, _>(sealed.as_slice());
        let opened = opened.unwrap();
        assert_eq!(opened, "São Paulo, 1");

        let ArchiveOutcome::Archived(archived) =
            archive(&database, created.public_id).await.unwrap()
        else {
            panic!("not archived");
        };
        assert_eq!(archived.secret, created.secret);
    }

    #[tokio::test]
    async fn finds_a_sample_by_its_secret_in_any_case() {
        let (_test_database, database) = setup(1).await;
        let created =
            created(create_with_secret(&database, sample("a"), "São Paulo, 1").await.unwrap());
        let other = create(&database, sample("Recife")).await.unwrap();

        for spelling in ["São Paulo, 1", "SÃO PAULO, 1", "são paulo, 1"] {
            let found = find_by_secret(&database, spelling).await.unwrap();
            assert_eq!(found.as_ref(), Some(&created), "{spelling}");
        }
        assert_eq!(find_by_secret(&database, "RECIFE").await.unwrap(), Some(other));
        for none in ["São Paulo", "Sao Paulo, 1", "Rio"] {
            assert_eq!(find_by_secret(&database, none).await.unwrap(), None, "{none}");
        }
        let ArchiveOutcome::Archived(archived) =
            archive(&database, created.public_id).await.unwrap()
        else {
            panic!("not archived");
        };
        assert_eq!(find_by_secret(&database, "são paulo, 1").await.unwrap(), Some(archived));
    }

    #[tokio::test]
    async fn refuses_a_second_sample_with_the_first_s_secret_writing_nothing() {
        let (test_database, database) = setup(1).await;
        let first =
            created(create_with_secret(&database, sample("first"), "São Paulo, 1").await.unwrap());

        for spelling in ["São Paulo, 1", "SÃO PAULO, 1"] {
            let outcome = create_with_secret(&database, sample("second"), spelling).await.unwrap();
            assert_eq!(outcome, CreateOutcome::SecretTaken, "{spelling}");
        }
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
        tokio::spawn(connection);
        let count = "SELECT count(*) FROM samples";
        assert_eq!(client.query_one(count, &[]).await.unwrap().get::<_, i64>(0), 1);
        let listed = list(&database, None, PageSize::MAX).await.unwrap().into_rows();
        assert_eq!(listed, std::slice::from_ref(&first));

        let other = create_with_secret(&database, sample("other"), "São Paulo, 2").await.unwrap();
        let other = created(other);
        assert_eq!(&*other.secret, "São Paulo, 2");
        archive(&database, first.public_id).await.unwrap();
        let outcome = create_with_secret(&database, sample("third"), "são paulo, 1").await.unwrap();
        assert_eq!(outcome, CreateOutcome::SecretTaken);
    }

    #[tokio::test]
    async fn two_creates_of_one_secret_at_once_store_one_sample() {
        let (_test_database, database) = setup(2).await;

        let (first, second) = tokio::join!(
            create_with_secret(&database, sample("first"), "São Paulo, 1"),
            create_with_secret(&database, sample("second"), "SÃO PAULO, 1"),
        );

        let mut outcomes = [first.unwrap(), second.unwrap()];
        outcomes.sort_by_key(|outcome| matches!(outcome, CreateOutcome::SecretTaken));
        let [CreateOutcome::Created(stored), CreateOutcome::SecretTaken] = &outcomes else {
            panic!("{outcomes:?}");
        };
        let listed = list(&database, None, PageSize::MAX).await.unwrap().into_rows();
        assert_eq!(listed, std::slice::from_ref(stored));
    }

    fn tag_not_secret<T: std::fmt::Debug>(read: &str, result: Result<T, Error>) {
        match result {
            Err(Error::TagNotSecret) => {},
            other => panic!("{read}: {other:?}"),
        }
    }

    async fn assert_tag_not_secret(database: &Database, public_id: Uuidv7, secret: &str) {
        tag_not_secret("get", get(database, public_id).await);
        tag_not_secret("find", find_by_secret(database, secret).await);
        tag_not_secret("list", list(database, None, PageSize::MAX).await);
        tag_not_secret("archive", archive(database, public_id).await);
        assert_eq!(archive(database, public_id).await.unwrap(), ArchiveOutcome::AlreadyArchived);
    }

    #[tokio::test]
    async fn a_row_whose_tag_isnt_its_secret_s_fails_each_read_naming_neither() {
        let (test_database, database) = setup(1).await;
        let first = create_with_secret(&database, sample("first"), "São Paulo, 1").await.unwrap();
        let second = create_with_secret(&database, sample("second"), "Recife, 2").await.unwrap();
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
        tokio::spawn(connection);
        let swap = "ALTER TABLE samples DISABLE TRIGGER samples_archive_once;
                    UPDATE samples SET secret = (
                      SELECT secret FROM samples AS other WHERE other.id <> samples.id
                    );
                    ALTER TABLE samples ENABLE TRIGGER samples_archive_once;";
        client.batch_execute(swap).await.unwrap();

        assert_tag_not_secret(&database, created(first).public_id, "São Paulo, 1").await;
        assert_tag_not_secret(&database, created(second).public_id, "Recife, 2").await;
        let message = Error::TagNotSecret.to_string();
        assert_eq!(message, "a sample's secret_blind_index isn't the tag of its secret");
    }

    #[tokio::test]
    async fn a_sample_tagged_under_another_key_fails_each_read_that_opens_it() {
        let (_test_database, database) = setup(1).await;
        let theirs = format!("{}==", "A".repeat(86)).parse::<blind_index::Key>().unwrap();
        let theirs = blind_index::Indexes::new(&theirs);
        let cipher = seal::testing::cipher();
        let stored =
            super::create(&database, &cipher, &theirs, sample("theirs"), secret(SECRET), None)
                .await;
        let stored = created(stored.unwrap());

        assert_eq!(find_by_secret(&database, SECRET).await.unwrap(), None);
        let ours = create_with_secret(&database, sample("ours"), SECRET).await.unwrap();
        let ours = created(ours);
        assert_eq!(find_by_secret(&database, SECRET).await.unwrap(), Some(ours));
        tag_not_secret("get", get(&database, stored.public_id).await);
        tag_not_secret("list", list(&database, None, PageSize::MAX).await);
        tag_not_secret("archive", archive(&database, stored.public_id).await);
    }

    fn opened<T: std::fmt::Debug>(result: Result<T, Error>) -> seal::OpenError {
        match result {
            Err(Error::Open(error)) => error,
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_secret_that_doesnt_open_fails_each_read() {
        use seal::{Cipher, Key, Keys, OpenError};

        let (test_database, database) = setup(1).await;
        let flipped = create(&database, sample("flipped")).await.unwrap();
        let key = |text: &str| text.parse::<Key>().unwrap();
        let theirs = Cipher::new(Keys {
            sensitive: key("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="),
            regular: key("AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE="),
        })
        .unwrap();
        let indexes = blind_index::testing::indexes();
        let other =
            super::create(&database, &theirs, &indexes, sample("other"), secret(SECRET), None)
                .await;
        let other = created(other.unwrap());
        assert_eq!(&*other.secret, SECRET);
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
        tokio::spawn(connection);
        let flip = "ALTER TABLE samples DISABLE TRIGGER samples_archive_once;
                    UPDATE samples
                      SET secret = set_byte(secret::bytea, 20, get_byte(secret::bytea, 20) # 1)
                      WHERE non_empty_text = 'flipped';
                    ALTER TABLE samples ENABLE TRIGGER samples_archive_once;";
        client.batch_execute(flip).await.unwrap();

        for sample in [&flipped, &other] {
            let error = OpenError::TagMismatch;
            assert_eq!(opened(get(&database, sample.public_id).await), error);
            assert_eq!(opened(find_by_secret(&database, &sample.secret).await), error);
            assert_eq!(opened(archive(&database, sample.public_id).await), error);
            assert_eq!(
                archive(&database, sample.public_id).await.unwrap(),
                ArchiveOutcome::AlreadyArchived
            );
        }
        assert_eq!(opened(list(&database, None, PageSize::MAX).await), OpenError::TagMismatch);
    }

    #[tokio::test]
    async fn a_note_reads_back_as_written_is_stored_sealed_and_none_is_null() {
        use seal::Open;

        let (test_database, database) = setup(1).await;
        let noted =
            create_with_note(&database, sample("a"), "São Paulo, 1", Some("São Paulo, 1")).await;
        let noted = created(noted.unwrap());
        let unnoted = create(&database, sample("b")).await.unwrap();
        assert_eq!((noted.note.as_deref(), unnoted.note.as_deref()), (Some("São Paulo, 1"), None));
        for sample in [&noted, &unnoted] {
            assert_eq!(get(&database, sample.public_id).await.unwrap().as_ref(), Some(sample));
            assert_eq!(
                find_by_secret(&database, &sample.secret).await.unwrap().as_ref(),
                Some(sample)
            );
        }
        let listed = list(&database, None, PageSize::MAX).await.unwrap().into_rows();
        assert_eq!(listed, [noted.clone(), unnoted.clone()]);

        let (client, connection) =
            tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
        tokio::spawn(connection);
        let select = "SELECT secret::bytea, note::bytea, to_jsonb(samples)::text FROM samples
                      ORDER BY id";
        let rows = client.query(select, &[]).await.unwrap();
        let (secret, note, row): (Vec<u8>, Option<Vec<u8>>, String) =
            (rows[0].get(0), rows[0].get(1), rows[0].get(2));
        let note = note.unwrap();
        let plaintext = "São Paulo, 1".as_bytes();
        assert!(!note.windows(plaintext.len()).any(|window| window == plaintext), "{note:?}");
        assert!(!row.contains("São Paulo"), "{row}");
        assert_eq!(note[..2], [0x00, 0x02]);
        assert_eq!(note.len(), seal::OVERHEAD_BYTES + plaintext.len());
        assert_ne!(secret[2..14], note[2..14]);
        let opened = seal::testing::cipher()
            .open::<database::queries::samples::NoteClass, String, _>(note.as_slice());
        assert_eq!(opened.unwrap(), "São Paulo, 1");
        let unnoted_stored: Option<Vec<u8>> = rows[1].get(1);
        assert_eq!(unnoted_stored, None);

        for sample in [noted, unnoted] {
            let ArchiveOutcome::Archived(archived) =
                archive(&database, sample.public_id).await.unwrap()
            else {
                panic!("not archived");
            };
            assert_eq!(archived.note, sample.note);
        }
    }

    #[tokio::test]
    async fn a_note_that_doesnt_open_fails_each_read() {
        let (test_database, database) = setup(1).await;
        let flipped =
            create_with_note(&database, sample("flipped"), "flipped", Some("a note")).await;
        let flipped = created(flipped.unwrap());
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), NoTls).await.unwrap();
        tokio::spawn(connection);
        let flip = "ALTER TABLE samples DISABLE TRIGGER samples_archive_once;
                    UPDATE samples
                      SET note = set_byte(note::bytea, 20, get_byte(note::bytea, 20) # 1)
                      WHERE non_empty_text = 'flipped';
                    ALTER TABLE samples ENABLE TRIGGER samples_archive_once;";
        client.batch_execute(flip).await.unwrap();

        let error = seal::OpenError::TagMismatch;
        assert_eq!(opened(get(&database, flipped.public_id).await), error);
        assert_eq!(opened(find_by_secret(&database, &flipped.secret).await), error);
        assert_eq!(opened(archive(&database, flipped.public_id).await), error);
        assert_eq!(
            archive(&database, flipped.public_id).await.unwrap(),
            ArchiveOutcome::AlreadyArchived
        );
        assert_eq!(opened(list(&database, None, PageSize::MAX).await), error);
    }

    #[test]
    fn a_created_decodes_each_payload_that_a_release_sent() {
        let public_id = uuid::Uuid::parse_str("01a1bb07-9a00-7e5f-8a6b-000000000001").unwrap();
        let sent = [r#"{"public_id": "01a1bb07-9a00-7e5f-8a6b-000000000001"}"#];
        for payload in sent {
            let created: Created = serde_json::from_str(payload).unwrap();
            assert_eq!(created, Created { public_id }, "{payload}");
        }
    }
}
