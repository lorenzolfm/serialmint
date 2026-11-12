//! Each type in `database::types` against its domain, on the real cluster that `dev test` starts.
//! Each rule is written twice, once in Rust and once in the migration, and these hold the two
//! together.

use std::{
    cell::RefCell, collections::BTreeMap, error::Error as StdError, fmt::Debug, num::NonZeroUsize,
    time::Duration,
};

use database::{
    Database, Error, Found, WaitTimeout,
    prelude::*,
    schema::samples,
    testing::TestDatabase,
    types::{
        BlindIndex, NonEmptyBytea, NonEmptyText, NonNegativeBigint, NonNegativeInteger,
        NonNegativeSmallint, PositiveBigint, PositiveInteger, PositiveSmallint, SealedBytea,
        Tautology, Uuidv7,
    },
};
use diesel::result::{DeserializeFieldError, Error as DieselError};
use proptest::{
    prelude::*,
    test_runner::{Config, TestRunner},
};
use tokio::runtime::Runtime;
use tokio_postgres::{Client, NoTls, error::SqlState, types::ToSql};
use uuid::Uuid;

/// Far more than any test here waits for a connection.
const CONNECTION_WAIT_MAX: WaitTimeout = WaitTimeout::new(Duration::from_secs(10)).unwrap();

/// Each a query on one connection, so a few hundred cost well under a second.
const CASES: u32 = 512;

async fn setup() -> Result<(TestDatabase, Client), tokio_postgres::Error> {
    let test_database = database::testing::test_database().await;
    let (client, connection) = tokio_postgres::connect(test_database.url(), NoTls).await?;
    tokio::spawn(connection);
    Ok((test_database, client))
}

/// Whether `select`, which casts its one parameter to a domain, takes `value`: `Ok(true)`, or
/// `Ok(false)` for a refusal that a rule is about, and an error for anything else, which says
/// nothing of the rule.
async fn domain_takes(
    client: &Client,
    select: &str,
    value: &(dyn ToSql + Sync),
) -> Result<bool, tokio_postgres::Error> {
    match client.query_one(select, &[value]).await {
        Ok(_) => Ok(true),
        Err(error) => match error.code() {
            // A domain's `CHECK`, and the encoding, which has no NUL for text.
            Some(&SqlState::CHECK_VIOLATION | &SqlState::CHARACTER_NOT_IN_REPERTOIRE) => Ok(false),
            _ => Err(error),
        },
    }
}

/// For each case of `strategy`, that `takes` it exactly when the domain does, through `select`,
/// which casts `param` of it to the domain. The client sends a parameter as the type that `select`
/// casts it from, as it can't send one as a type that it doesn't know.
///
/// `kind` names each case, and each of `kinds` has to come up, so that a strategy that stopped
/// making one can't pass for one that agrees on it.
fn agrees<T: Clone + Debug, P: ToSql + Sync>(
    strategy: &impl Strategy<Value = T>,
    select: &str,
    param: impl Fn(&T) -> P,
    takes: impl Fn(T) -> bool,
    kind: impl Fn(&T) -> &'static str,
    kinds: &[&'static str],
) -> Result<(), Box<dyn StdError>> {
    let runtime = Runtime::new()?;
    let (_test_database, client) = runtime.block_on(setup())?;
    // The cluster defaults to SERIALIZABLE, and SSI keeps each such transaction that commits while
    // another runs, in bookkeeping that every test's database shares. A few thousand of these
    // beside a test that holds one open would fill it. A cast reads no table, so its isolation
    // says nothing of the rule.
    let isolation = "SET default_transaction_isolation = 'read committed'";
    runtime.block_on(client.batch_execute(isolation))?;

    // No file of failures, as the source is read-only in the sandbox. A failure prints its case.
    let config = Config { cases: CASES, failure_persistence: None, ..Config::default() };
    let mut runner = TestRunner::new(config);
    let seen = RefCell::new(BTreeMap::<&str, u32>::new());
    runner
        .run(strategy, |value| {
            *seen.borrow_mut().entry(kind(&value)).or_default() += 1;

            let stored = runtime.block_on(domain_takes(&client, select, &param(&value)));
            let stored = stored.map_err(|error| TestCaseError::fail(error.to_string()))?;
            prop_assert_eq!(takes(value), stored);
            Ok(())
        })
        .map_err(|error| error.to_string())?;

    let seen = seen.into_inner();
    let missing: Vec<_> = kinds.iter().filter(|kind| !seen.contains_key(*kind)).collect();
    if !missing.is_empty() {
        return Err(format!("never made {missing:?}, only {seen:?}").into());
    }
    Ok(())
}

/// Any text of a few characters. Of any `char`, as `any::<String>()` makes `\PC*`, which leaves
/// out the control characters, `\0` among them. Short, so that about one case in eight is empty,
/// and `any::<char>()` leans toward the edges, so about one in sixteen holds a NUL.
fn text() -> impl Strategy<Value = String> {
    proptest::collection::vec(any::<char>(), 0..8).prop_map(String::from_iter)
}

#[test]
fn non_empty_text_takes_a_text_exactly_when_the_domain_does() {
    agrees(
        &text(),
        "SELECT $1::text::non_empty_text",
        Clone::clone,
        |text| NonEmptyText::try_from(text).is_ok(),
        |text| match (text.is_empty(), text.contains('\0')) {
            (true, _) => "empty",
            (false, true) => "with a NUL",
            (false, false) => "neither",
        },
        &["empty", "with a NUL", "neither"],
    )
    .unwrap();
}

/// Short, as for text, so that about one case in eight is empty. A byte is uniform, so one in a
/// few holds a NUL.
#[test]
fn non_empty_bytea_takes_bytes_exactly_when_the_domain_does() {
    agrees(
        &proptest::collection::vec(any::<u8>(), 0..8),
        "SELECT $1::bytea::non_empty_bytea",
        Clone::clone,
        |bytes| NonEmptyBytea::try_from(bytes).is_ok(),
        |bytes| match (bytes.is_empty(), bytes.contains(&0)) {
            (true, _) => "empty",
            (false, true) => "with a NUL",
            (false, false) => "neither",
        },
        &["empty", "with a NUL", "neither"],
    )
    .unwrap();
}

/// Bytes about as long as a ciphertext's fewest, the edges either side of it as often as any other
/// length, and first an id of `C` about half the time, of the other class or of none a quarter,
/// and any two bytes the rest, against the domain of `C`'s column: each class's domain holds its
/// own id, as a literal in the migration, and `C::ID` is the other half.
fn sealed_takes_bytes_exactly_when_its_domain_does<C: seal::Class>(
    domain: &str,
) -> Result<(), Box<dyn StdError>>
where
    SealedBytea<C>: TryFrom<Vec<u8>>,
{
    let least = seal::OVERHEAD_BYTES + 1;
    let ours = C::ID.to_bytes();
    let length = prop_oneof![Just(0), Just(least - 1), Just(least), 0..least + 8];
    let id = prop_oneof![
        2 => Just(ours),
        1 => (1..=3_u8).prop_map(|id| [0, id]).prop_filter("another id", move |id| *id != ours),
        1 => any::<[u8; 2]>(),
    ];
    let strategy = (length, id).prop_flat_map(|(length, id)| {
        proptest::collection::vec(any::<u8>(), length).prop_map(move |mut bytes| {
            for (byte, id) in bytes.iter_mut().zip(id) {
                *byte = id;
            }
            bytes
        })
    });

    agrees(
        &strategy,
        &format!("SELECT $1::bytea::{domain}"),
        Clone::clone,
        |bytes| SealedBytea::<C>::try_from(bytes).is_ok(),
        |bytes| match (bytes.len(), bytes.first()) {
            (0, _) => "empty",
            (length, _) if length < least => "short",
            _ if bytes[..2] == ours => "long enough, its class's id first",
            (_, Some(0)) => "long enough, another id first",
            _ => "long enough, another byte first",
        },
        &[
            "empty",
            "short",
            "long enough, its class's id first",
            "long enough, another id first",
            "long enough, another byte first",
        ],
    )
}

#[test]
fn sealed_bytea_takes_bytes_exactly_when_the_domain_of_each_class_does() {
    sealed_takes_bytes_exactly_when_its_domain_does::<seal::Sensitive>("sealed_sensitive").unwrap();
    sealed_takes_bytes_exactly_when_its_domain_does::<seal::Regular>("sealed_regular").unwrap();
}

/// Bytes of about a tag's length, and the edges either side of it as often as any other length.
#[test]
fn blind_index_takes_bytes_exactly_when_the_domain_does() {
    let tag = blind_index::TAG_BYTES;
    let length = prop_oneof![Just(0), Just(tag - 1), Just(tag), Just(tag + 1), 0..tag + 8];

    agrees(
        &length.prop_flat_map(|length| proptest::collection::vec(any::<u8>(), length)),
        "SELECT $1::bytea::blind_index",
        Clone::clone,
        |bytes| BlindIndex::try_from(bytes).is_ok(),
        |bytes| match bytes.len() {
            0 => "empty",
            length if length < tag => "short",
            length if length == tag => "a tag's length",
            _ => "long",
        },
        &["empty", "short", "a tag's length", "long"],
    )
    .unwrap();
}

/// An integer type of one width, for the strategy and the kinds of its cases.
trait Width: Arbitrary + Copy + Debug + Into<i64> + TryFrom<i64> + ToSql + Sync + 'static {
    const MIN: Self;
    const MAX: Self;
}

impl Width for i16 {
    const MIN: Self = Self::MIN;
    const MAX: Self = Self::MAX;
}

impl Width for i32 {
    const MIN: Self = Self::MIN;
    const MAX: Self = Self::MAX;
}

impl Width for i64 {
    const MIN: Self = Self::MIN;
    const MAX: Self = Self::MAX;
}

/// For a domain over `base` that takes `least` and above. Any value of the width, which is about
/// never one of its edges, and as often each of the edges: both ends of the width, `least`, and
/// either side of it.
fn integer_agrees<T: Width>(
    base: &str,
    domain: &str,
    least: i64,
    takes: impl Fn(T) -> bool,
) -> Result<(), Box<dyn StdError>> {
    let edge = |value: i64| T::try_from(value).map_err(|_| format!("{value} isn't a {base}"));
    let strategy = prop_oneof![
        Just(T::MIN),
        Just(T::MAX),
        Just(edge(least - 1)?),
        Just(edge(least)?),
        Just(edge(least + 1)?),
        any::<T>(),
    ];
    let kind = move |value: &T| {
        let value: i64 = (*value).into();
        match value {
            _ if value == T::MIN.into() => "the width's least",
            _ if value == T::MAX.into() => "the width's most",
            _ if value < least - 1 => "below",
            _ if value == least - 1 => "just below",
            _ if value == least => "the least taken",
            _ => "above",
        }
    };

    agrees(
        &strategy,
        &format!("SELECT $1::{base}::{domain}"),
        |value| *value,
        takes,
        kind,
        &[
            "the width's least",
            "the width's most",
            "below",
            "just below",
            "the least taken",
            "above",
        ],
    )
}

#[test]
fn positive_smallint_takes_a_smallint_exactly_when_the_domain_does() {
    integer_agrees("smallint", "positive_smallint", 1, |value: i16| {
        PositiveSmallint::try_from(value).is_ok()
    })
    .unwrap();
}

#[test]
fn positive_integer_takes_an_integer_exactly_when_the_domain_does() {
    integer_agrees("integer", "positive_integer", 1, |value: i32| {
        PositiveInteger::try_from(value).is_ok()
    })
    .unwrap();
}

#[test]
fn positive_bigint_takes_a_bigint_exactly_when_the_domain_does() {
    integer_agrees("bigint", "positive_bigint", 1, |value: i64| {
        PositiveBigint::try_from(value).is_ok()
    })
    .unwrap();
}

#[test]
fn non_negative_smallint_takes_a_smallint_exactly_when_the_domain_does() {
    integer_agrees("smallint", "non_negative_smallint", 0, |value: i16| {
        NonNegativeSmallint::try_from(value).is_ok()
    })
    .unwrap();
}

#[test]
fn non_negative_integer_takes_an_integer_exactly_when_the_domain_does() {
    integer_agrees("integer", "non_negative_integer", 0, |value: i32| {
        NonNegativeInteger::try_from(value).is_ok()
    })
    .unwrap();
}

#[test]
fn non_negative_bigint_takes_a_bigint_exactly_when_the_domain_does() {
    integer_agrees("bigint", "non_negative_bigint", 0, |value: i64| {
        NonNegativeBigint::try_from(value).is_ok()
    })
    .unwrap();
}

#[test]
fn tautology_takes_a_bool_exactly_when_the_domain_does() {
    agrees(
        &any::<bool>(),
        "SELECT $1::boolean::tautology",
        |value| *value,
        |value| Tautology::try_from(value).is_ok(),
        |value| if *value { "true" } else { "false" },
        &["true", "false"],
    )
    .unwrap();
}

/// Any 16 bytes, with the version and the variant set to what the rule is about more often than
/// chance would: version 7 about three cases in four, and RFC 9562's variant as often. The bits
/// that stay random tell Microsoft's variant from the one reserved for later.
fn uuid() -> impl Strategy<Value = Uuid> {
    let version = prop_oneof![3 => Just(7_u8), 1 => 0_u8..16];
    let variant = prop_oneof![3 => Just(0b10_u8), 1 => 0_u8..4];
    (any::<[u8; 16]>(), version, variant).prop_map(|(mut bytes, version, variant)| {
        bytes[6] = (bytes[6] & 0x0f) | (version << 4);
        bytes[8] = (bytes[8] & 0x3f) | (variant << 6);
        Uuid::from_bytes(bytes)
    })
}

/// Through `text`, as the client sends a uuid as text without a feature of its own.
#[test]
fn uuidv7_takes_a_uuid_exactly_when_the_domain_does() {
    agrees(
        &uuid(),
        "SELECT $1::text::uuid::uuidv7",
        Uuid::to_string,
        |uuid| Uuidv7::try_from(uuid).is_ok(),
        |uuid| match (uuid.get_version_num() == 7, uuid.get_variant() == uuid::Variant::RFC4122) {
            (true, true) => "version 7 of RFC 9562's variant",
            (false, true) => "another version",
            (true, false) => "version 7 of another variant",
            (false, false) => "neither",
        },
        &[
            "version 7 of RFC 9562's variant",
            "another version",
            "version 7 of another variant",
            "neither",
        ],
    )
    .unwrap();
}

/// Each domain's rule, and each class's, dropped in this test's own database, lets in a row that
/// breaks every one, as Postgres can store it: a secret too short, and a note of the secret's
/// class. Text with a NUL it can't.
const BROKEN_ROW: &str = "
    ALTER DOMAIN non_empty_text DROP CONSTRAINT non_empty_text_not_empty;
    ALTER DOMAIN non_empty_bytea DROP CONSTRAINT non_empty_bytea_not_empty;
    ALTER DOMAIN positive_smallint DROP CONSTRAINT positive_smallint_positive;
    ALTER DOMAIN positive_integer DROP CONSTRAINT positive_integer_positive;
    ALTER DOMAIN positive_bigint DROP CONSTRAINT positive_bigint_positive;
    ALTER DOMAIN non_negative_smallint DROP CONSTRAINT non_negative_smallint_not_negative;
    ALTER DOMAIN non_negative_integer DROP CONSTRAINT non_negative_integer_not_negative;
    ALTER DOMAIN non_negative_bigint DROP CONSTRAINT non_negative_bigint_not_negative;
    ALTER DOMAIN tautology DROP CONSTRAINT tautology_true;
    ALTER DOMAIN uuidv7 DROP CONSTRAINT uuidv7_version_7;
    ALTER DOMAIN sealed_bytea DROP CONSTRAINT sealed_bytea_sealed;
    ALTER DOMAIN sealed_sensitive DROP CONSTRAINT sealed_sensitive_class;
    ALTER DOMAIN sealed_regular DROP CONSTRAINT sealed_regular_class;
    ALTER DOMAIN blind_index DROP CONSTRAINT blind_index_32_bytes;
    INSERT INTO samples (
      public_id, created_at, non_empty_text, non_empty_bytea, positive_smallint, positive_integer,
      positive_bigint, non_negative_smallint, non_negative_integer, non_negative_bigint, tautology,
      uuidv7, secret, secret_blind_index, note
    ) VALUES (
      '0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b', '2026-11-08 12:00:00+00', '', '', 0, 0, 0, -1, -1,
      -1, FALSE, '0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b', '\\x01', '\\x01',
      decode(rpad('0001', 62, '0'), 'hex')
    )";

/// The field that diesel names, and the error that `FromSql` gave, out of a read that failed to
/// decode a row.
fn decode_failure<T: Debug>(read: Result<T, Error>) -> Result<(Option<String>, String), String> {
    let Err(Error::Query(DieselError::DeserializationError(error))) = read else {
        return Err(format!("{read:?}"));
    };
    let field = error.downcast_ref::<DeserializeFieldError>();
    let field = field.ok_or_else(|| format!("no field named in {error}"))?;
    Ok((field.field_name.clone(), field.error.to_string()))
}

/// Reading it back is an error, and never a value of the type that holds what breaks its rule.
#[tokio::test]
async fn a_stored_row_that_breaks_each_rule_is_an_error_on_read() {
    let (test_database, client) = setup().await.unwrap();
    client.batch_execute(BROKEN_ROW).await.unwrap();
    let database =
        Database::build(test_database.url(), NonZeroUsize::MIN, CONNECTION_WAIT_MAX).unwrap();

    // One read for each column, as diesel stops at the first field that fails.
    macro_rules! read {
        ($column:ident as $type:ty) => {
            decode_failure(
                database
                    .read(async |connection| {
                        samples::table.select(samples::$column).load_one::<$type>(connection).await
                    })
                    .await,
            )
            .unwrap()
        };
    }
    let failures = [
        read!(non_empty_text as NonEmptyText),
        read!(non_empty_bytea as NonEmptyBytea),
        read!(positive_smallint as PositiveSmallint),
        read!(positive_integer as PositiveInteger),
        read!(positive_bigint as PositiveBigint),
        read!(non_negative_smallint as NonNegativeSmallint),
        read!(non_negative_integer as NonNegativeInteger),
        read!(non_negative_bigint as NonNegativeBigint),
        read!(tautology as Tautology),
        read!(uuidv7 as Uuidv7),
        read!(secret as SealedBytea<database::queries::samples::SecretClass>),
        read!(secret_blind_index as BlindIndex),
        read!(note as Option<SealedBytea<database::queries::samples::NoteClass>>),
    ];

    let expected = [
        ("non_empty_text", "a non_empty_text that is empty"),
        ("non_empty_bytea", "a non_empty_bytea that is empty"),
        ("positive_smallint", "a positive_smallint that is not positive"),
        ("positive_integer", "a positive_integer that is not positive"),
        ("positive_bigint", "a positive_bigint that is not positive"),
        ("non_negative_smallint", "a non_negative_smallint that is negative"),
        ("non_negative_integer", "a non_negative_integer that is negative"),
        ("non_negative_bigint", "a non_negative_bigint that is negative"),
        ("tautology", "a tautology that is not true"),
        ("uuidv7", "a uuidv7 that is not a version 7 uuid"),
        ("secret", "a sealed_sensitive that is 1 bytes, where a ciphertext is more than 30"),
        ("secret_blind_index", "a blind_index that is 1 bytes, where a tag is 32"),
        ("note", "a sealed_regular that is of key id 1, where its class is Regular"),
    ];
    let expected = expected.map(|(field, error)| (Some(field.to_owned()), error.to_owned()));
    assert_eq!(failures, expected);
}

/// Three rows, in this order, where the third breaks `positive_integer`'s rule, with that rule
/// dropped, and with the trigger that lets a sample change only by archiving off, as the test
/// updates a value.
const THIRD_ROW_BROKEN: &str = r"
    ALTER DOMAIN positive_integer DROP CONSTRAINT positive_integer_positive;
    ALTER TABLE samples DISABLE TRIGGER samples_archive_once;
    INSERT INTO samples (
      public_id, created_at, non_empty_text, non_empty_bytea, positive_smallint, positive_integer,
      positive_bigint, non_negative_smallint, non_negative_integer, non_negative_bigint, tautology,
      uuidv7, secret, secret_blind_index
    ) VALUES
      ('01a1bb07-9a00-7e5f-8a6b-000000000001', '2026-11-08 12:00:00+00', 'a', '\x00', 1, 1, 1, 0,
       0, 0, TRUE, '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b', decode(rpad('0001', 62, '0'), 'hex'),
       decode(repeat('01', 32), 'hex')),
      ('01a1bb07-9a00-7e5f-8a6b-000000000002', '2026-11-08 12:00:00+00', 'a', '\x00', 1, 2, 1, 0,
       0, 0, TRUE, '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b', decode(rpad('0001', 62, '0'), 'hex'),
       decode(repeat('02', 32), 'hex')),
      ('01a1bb07-9a00-7e5f-8a6b-000000000003', '2026-11-08 12:00:00+00', 'a', '\x00', 1, 0, 1, 0,
       0, 0, TRUE, '0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b', decode(rpad('0001', 62, '0'), 'hex'),
       decode(repeat('03', 32), 'hex'))";

/// Each `get_*` that has a count reads one row past it at most, so a write that returns many
/// costs that many of them. An update of a small table's rows returns them in the order they were
/// stored, so the row that would fail to decode as a `PositiveInteger` comes third. With a count of
/// one, each reads two: [`Error::RowCount`], and no decode error, says that the third went unread.
/// With a count of two, the third is the one past it, and the read meets it. Each read past its
/// count is a write that miscounted, so the transaction rolls back, though the closure returns
/// `Ok`.
#[tokio::test]
async fn each_get_with_a_count_reads_no_row_past_the_one_after_it() {
    let (test_database, client) = setup().await.unwrap();
    client.batch_execute(THIRD_ROW_BROKEN).await.unwrap();
    let database =
        Database::build(test_database.url(), NonZeroUsize::MIN, CONNECTION_WAIT_MAX).unwrap();
    let seven = NonNegativeInteger::try_from(7).unwrap();

    let reads = std::cell::Cell::new(None);
    let written = database
        .write(async |connection| {
            let update = || {
                let update =
                    diesel::update(samples::table).set(samples::non_negative_integer.eq(seven));
                update.returning(samples::positive_integer)
            };
            let one = update().get_one::<PositiveInteger>(connection).await.map(|_| ());
            let at_most_one =
                update().get_at_most_one::<PositiveInteger>(connection).await.map(|_| ());
            let exact = update().get_exact::<PositiveInteger>(connection, 1).await.map(|_| ());
            let at_most = update().get_at_most::<PositiveInteger>(connection, 1).await.map(|_| ());
            let third = update().get_at_most::<PositiveInteger>(connection, 2).await.map(|_| ());
            reads.set(Some((one, at_most_one, exact, at_most, third)));
            Ok(())
        })
        .await;
    let (one, at_most_one, exact, at_most, third) = reads.into_inner().unwrap();

    for read in [one, at_most_one, exact, at_most] {
        let past = matches!(read, Err(Error::RowCount { found: Found::PastMax, .. }));
        assert!(past, "{read:?}");
    }
    let (field, error) = decode_failure(third).unwrap();
    assert_eq!(
        (field.as_deref(), error.as_str()),
        (Some("positive_integer"), "a positive_integer that is not positive")
    );
    let first = matches!(written, Err(Error::RowCount { found: Found::PastMax, .. }));
    assert!(first, "{written:?}");
    let updated = "SELECT count(*) FROM samples WHERE non_negative_integer = 7";
    let updated: i64 = client.query_one(updated, &[]).await.unwrap().get(0);
    assert_eq!(updated, 0);
}
