#![expect(clippy::disallowed_types, reason = "integration tests use database_runtime")]

use proptest::strategy::Strategy as _;

use database::Run as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;

const CONNECTION_WAIT_MAX: database::WaitTimeout =
    database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

const CASES: u32 = 512;

diesel::table! {
    stored (id) {
        id -> Int4,
        non_empty_text -> database::schema::sql_types::NonEmptyText,
        positive_smallint -> database::schema::sql_types::PositiveSmallint,
        positive_integer -> database::schema::sql_types::PositiveInteger,
        positive_bigint -> database::schema::sql_types::PositiveBigint,
        non_negative_smallint -> database::schema::sql_types::NonNegativeSmallint,
        non_negative_integer -> database::schema::sql_types::NonNegativeInteger,
        non_negative_bigint -> database::schema::sql_types::NonNegativeBigint,
        tautology -> database::schema::sql_types::Tautology,
        uuidv7 -> database::schema::sql_types::Uuidv7,
        sealed_sensitive -> database::schema::sql_types::SealedSensitive,
        sealed_regular -> database::schema::sql_types::SealedRegular,
        blind_index -> database::schema::sql_types::BlindIndex,
    }
}

const STORED: &str = "
    CREATE TABLE stored (
      id INT PRIMARY KEY,
      non_empty_text non_empty_text,
      positive_smallint positive_smallint,
      positive_integer positive_integer,
      positive_bigint positive_bigint,
      non_negative_smallint non_negative_smallint,
      non_negative_integer non_negative_integer,
      non_negative_bigint non_negative_bigint,
      tautology tautology,
      uuidv7 uuidv7,
      sealed_sensitive sealed_sensitive,
      sealed_regular sealed_regular,
      blind_index blind_index
    );";

async fn setup()
-> Result<(database::testing::TestDatabase, tokio_postgres::Client), tokio_postgres::Error> {
    let test_database = database::testing::test_database().await;
    let (client, connection) =
        tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await?;
    tokio::spawn(connection);
    Ok((test_database, client))
}

fn agrees<T: Clone + std::fmt::Debug, P: tokio_postgres::types::ToSql + Sync>(
    strategy: &impl proptest::strategy::Strategy<Value = T>,
    select: &str,
    param: impl Fn(&T) -> P,
    takes: impl Fn(T) -> bool,
    kind: impl Fn(&T) -> &'static str,
    kinds: &[&'static str],
) -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Runtime::new()?;
    let (_test_database, client) = runtime.block_on(setup())?;
    let isolation = "SET default_transaction_isolation = 'read committed'";
    runtime.block_on(client.batch_execute(isolation))?;

    let config = proptest::test_runner::Config {
        cases: CASES,
        failure_persistence: None,
        ..proptest::test_runner::Config::default()
    };
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let seen = std::cell::RefCell::new(std::collections::BTreeMap::<&str, u32>::new());
    runner
        .run(strategy, |value| {
            *seen.borrow_mut().entry(kind(&value)).or_default() += 1;

            let param = param(&value);
            let stored = runtime.block_on(async {
                match client.query_one(select, &[&param]).await {
                    Ok(_) => Ok(true),
                    Err(error) => match error.code() {
                        Some(
                            &tokio_postgres::error::SqlState::CHECK_VIOLATION
                            | &tokio_postgres::error::SqlState::CHARACTER_NOT_IN_REPERTOIRE,
                        ) => Ok(false),
                        _ => Err(error),
                    },
                }
            });
            let stored = stored
                .map_err(|error| proptest::test_runner::TestCaseError::fail(error.to_string()))?;
            proptest::prop_assert_eq!(takes(value), stored);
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

#[test]
fn non_empty_text_takes_a_text_exactly_when_the_domain_does() {
    agrees(
        &proptest::collection::vec(proptest::arbitrary::any::<char>(), 0..8)
            .prop_map(String::from_iter),
        "SELECT $1::text::non_empty_text",
        Clone::clone,
        |text| database::types::NonEmptyText::try_from(text).is_ok(),
        |text| match (text.is_empty(), text.contains('\0')) {
            (true, _) => "empty",
            (false, true) => "with a NUL",
            (false, false) => "neither",
        },
        &["empty", "with a NUL", "neither"],
    )
    .unwrap();
}

fn sealed_takes_bytes_exactly_when_its_domain_does<C: seal::Class>(
    domain: &str,
) -> Result<(), Box<dyn std::error::Error>>
where
    database::types::SealedBytea<C>: TryFrom<Vec<u8>>,
{
    let least = seal::OVERHEAD_BYTES + 1;
    let ours = C::ID.to_bytes();
    let length = proptest::prop_oneof![
        proptest::strategy::Just(0),
        proptest::strategy::Just(least - 1),
        proptest::strategy::Just(least),
        0..least + 8
    ];
    let id = proptest::prop_oneof![
        2 => proptest::strategy::Just(ours),
        1 => (1..=3_u8).prop_map(|id| [0, id]).prop_filter("another id", move |id| *id != ours),
        1 => proptest::arbitrary::any::<[u8; 2]>(),
    ];
    let strategy = (length, id).prop_flat_map(|(length, id)| {
        proptest::collection::vec(proptest::arbitrary::any::<u8>(), length).prop_map(
            move |mut bytes| {
                for (byte, id) in bytes.iter_mut().zip(id) {
                    *byte = id;
                }
                bytes
            },
        )
    });

    agrees(
        &strategy,
        &format!("SELECT $1::bytea::{domain}"),
        Clone::clone,
        |bytes| database::types::SealedBytea::<C>::try_from(bytes).is_ok(),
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
    sealed_takes_bytes_exactly_when_its_domain_does::<seal::Totp>("sealed_totp").unwrap();
    sealed_takes_bytes_exactly_when_its_domain_does::<seal::AdminLog>("sealed_admin_log").unwrap();
}

#[test]
fn blind_index_takes_bytes_exactly_when_the_domain_does() {
    let tag = blind_index::TAG_BYTES;
    let length = proptest::prop_oneof![
        proptest::strategy::Just(0),
        proptest::strategy::Just(tag - 1),
        proptest::strategy::Just(tag),
        proptest::strategy::Just(tag + 1),
        0..tag + 8
    ];

    agrees(
        &length.prop_flat_map(|length| {
            proptest::collection::vec(proptest::arbitrary::any::<u8>(), length)
        }),
        "SELECT $1::bytea::blind_index",
        Clone::clone,
        |bytes| database::types::BlindIndex::try_from(bytes).is_ok(),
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

trait Width:
    proptest::arbitrary::Arbitrary
    + Copy
    + std::fmt::Debug
    + Into<i64>
    + TryFrom<i64>
    + tokio_postgres::types::ToSql
    + Sync
    + 'static
{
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

fn integer_agrees<T: Width>(
    base: &str,
    domain: &str,
    least: i64,
    takes: impl Fn(T) -> bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let edge = |value: i64| T::try_from(value).map_err(|_| format!("{value} isn't a {base}"));
    let strategy = proptest::prop_oneof![
        proptest::strategy::Just(T::MIN),
        proptest::strategy::Just(T::MAX),
        proptest::strategy::Just(edge(least - 1)?),
        proptest::strategy::Just(edge(least)?),
        proptest::strategy::Just(edge(least + 1)?),
        proptest::arbitrary::any::<T>(),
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
        database::types::PositiveSmallint::try_from(value).is_ok()
    })
    .unwrap();
}

#[test]
fn positive_integer_takes_an_integer_exactly_when_the_domain_does() {
    integer_agrees("integer", "positive_integer", 1, |value: i32| {
        database::types::PositiveInteger::try_from(value).is_ok()
    })
    .unwrap();
}

#[test]
fn positive_bigint_takes_a_bigint_exactly_when_the_domain_does() {
    integer_agrees("bigint", "positive_bigint", 1, |value: i64| {
        database::types::PositiveBigint::try_from(value).is_ok()
    })
    .unwrap();
}

#[test]
fn non_negative_smallint_takes_a_smallint_exactly_when_the_domain_does() {
    integer_agrees("smallint", "non_negative_smallint", 0, |value: i16| {
        database::types::NonNegativeSmallint::try_from(value).is_ok()
    })
    .unwrap();
}

#[test]
fn non_negative_integer_takes_an_integer_exactly_when_the_domain_does() {
    integer_agrees("integer", "non_negative_integer", 0, |value: i32| {
        database::types::NonNegativeInteger::try_from(value).is_ok()
    })
    .unwrap();
}

#[test]
fn non_negative_bigint_takes_a_bigint_exactly_when_the_domain_does() {
    integer_agrees("bigint", "non_negative_bigint", 0, |value: i64| {
        database::types::NonNegativeBigint::try_from(value).is_ok()
    })
    .unwrap();
}

#[test]
fn tautology_takes_a_bool_exactly_when_the_domain_does() {
    agrees(
        &proptest::arbitrary::any::<bool>(),
        "SELECT $1::boolean::tautology",
        |value| *value,
        |value| database::types::Tautology::try_from(value).is_ok(),
        |value| if *value { "true" } else { "false" },
        &["true", "false"],
    )
    .unwrap();
}

#[test]
fn uuidv7_takes_a_uuid_exactly_when_the_domain_does() {
    let version = proptest::prop_oneof![3 => proptest::strategy::Just(7_u8), 1 => 0_u8..16];
    let variant = proptest::prop_oneof![3 => proptest::strategy::Just(0b10_u8), 1 => 0_u8..4];
    let uuids = (proptest::arbitrary::any::<[u8; 16]>(), version, variant).prop_map(
        |(mut bytes, version, variant)| {
            bytes[6] = (bytes[6] & 0x0f) | (version << 4);
            bytes[8] = (bytes[8] & 0x3f) | (variant << 6);
            uuid::Uuid::from_bytes(bytes)
        },
    );
    agrees(
        &uuids,
        "SELECT $1::text::uuid::uuidv7",
        uuid::Uuid::to_string,
        |uuid| database::types::Uuidv7::try_from(uuid).is_ok(),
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

const BROKEN_ROW: &str = "
    ALTER DOMAIN non_empty_text DROP CONSTRAINT non_empty_text_not_empty;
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
    INSERT INTO stored (
      id, non_empty_text, positive_smallint, positive_integer, positive_bigint,
      non_negative_smallint, non_negative_integer, non_negative_bigint, tautology, uuidv7,
      sealed_sensitive, sealed_regular, blind_index
    ) VALUES (
      1, '', 0, 0, 0, -1, -1, -1, FALSE, '0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b', '\\x01',
      decode(rpad('0001', 62, '0'), 'hex'), '\\x01'
    )";

fn decode_failure<T: std::fmt::Debug>(
    read: Result<T, database::Error>,
) -> Result<(Option<String>, String), String> {
    let Err(database::Error::Query(diesel::result::Error::DeserializationError(error))) = read
    else {
        return Err(format!("{read:?}"));
    };
    let field = error.downcast_ref::<diesel::result::DeserializeFieldError>();
    let field = field.ok_or_else(|| format!("no field named in {error}"))?;
    Ok((field.field_name.clone(), field.error.to_string()))
}

#[tokio::test]
async fn a_stored_row_that_breaks_each_rule_is_an_error_on_read() {
    let (test_database, client) = setup().await.unwrap();
    client.batch_execute(STORED).await.unwrap();
    client.batch_execute(BROKEN_ROW).await.unwrap();
    let (database, _close) = database_runtime::Database::build_with_budgeting(
        test_database.database_url(),
        database_runtime::PoolOptions::new("test", std::num::NonZeroU16::MIN, CONNECTION_WAIT_MAX),
        database::Budgeting::WhenScoped,
    );

    macro_rules! read {
        ($column:ident as $type:ty) => {
            decode_failure(
                database
                    .read(async |connection| {
                        stored::table.select(stored::$column).load_one::<$type>(connection).await
                    })
                    .await,
            )
            .unwrap()
        };
    }
    let failures = [
        read!(non_empty_text as database::types::NonEmptyText),
        read!(positive_smallint as database::types::PositiveSmallint),
        read!(positive_integer as database::types::PositiveInteger),
        read!(positive_bigint as database::types::PositiveBigint),
        read!(non_negative_smallint as database::types::NonNegativeSmallint),
        read!(non_negative_integer as database::types::NonNegativeInteger),
        read!(non_negative_bigint as database::types::NonNegativeBigint),
        read!(tautology as database::types::Tautology),
        read!(uuidv7 as database::types::Uuidv7),
        read!(sealed_sensitive as database::types::SealedBytea<seal::Sensitive>),
        read!(sealed_regular as database::types::SealedBytea<seal::Regular>),
        read!(blind_index as database::types::BlindIndex),
    ];

    let expected = [
        ("non_empty_text", "a non_empty_text that is empty"),
        ("positive_smallint", "a positive_smallint that is not positive"),
        ("positive_integer", "a positive_integer that is not positive"),
        ("positive_bigint", "a positive_bigint that is not positive"),
        ("non_negative_smallint", "a non_negative_smallint that is negative"),
        ("non_negative_integer", "a non_negative_integer that is negative"),
        ("non_negative_bigint", "a non_negative_bigint that is negative"),
        ("tautology", "a tautology that is not true"),
        ("uuidv7", "a uuidv7 that is not a version 7 uuid"),
        (
            "sealed_sensitive",
            "a sealed_sensitive that is 1 bytes, where a ciphertext is more than 30",
        ),
        ("sealed_regular", "a sealed_regular that is of key id 1, where its class is Regular"),
        ("blind_index", "a blind_index that is 1 bytes, where a tag is 32"),
    ];
    let expected = expected.map(|(field, error)| (Some(field.to_owned()), error.to_owned()));
    assert_eq!(failures, expected);
}

const THIRD_ROW_BROKEN: &str = "
    ALTER DOMAIN positive_integer DROP CONSTRAINT positive_integer_positive;
    INSERT INTO stored (id, positive_integer, non_negative_integer)
    VALUES (1, 1, 0), (2, 2, 0), (3, 0, 0)";

#[tokio::test]
async fn each_get_with_a_count_reads_no_row_past_the_one_after_it() {
    let (test_database, client) = setup().await.unwrap();
    client.batch_execute(STORED).await.unwrap();
    client.batch_execute(THIRD_ROW_BROKEN).await.unwrap();
    let (database, _close) = database_runtime::Database::build_with_budgeting(
        test_database.database_url(),
        database_runtime::PoolOptions::new("test", std::num::NonZeroU16::MIN, CONNECTION_WAIT_MAX),
        database::Budgeting::WhenScoped,
    );
    let seven = database::types::NonNegativeInteger::try_from(7).unwrap();

    let reads = std::cell::Cell::new(None);
    let written = database
        .write(async |connection| {
            let update = || {
                let update =
                    diesel::update(stored::table).set(stored::non_negative_integer.eq(seven));
                update.returning(stored::positive_integer)
            };
            let one =
                update().get_one::<database::types::PositiveInteger>(connection).await.map(|_| ());
            let at_most_one = update()
                .get_at_most_one::<database::types::PositiveInteger>(connection)
                .await
                .map(|_| ());
            let exact = update()
                .get_exact::<database::types::PositiveInteger>(connection, 1)
                .await
                .map(|_| ());
            let at_most = update()
                .get_at_most::<database::types::PositiveInteger>(connection, 1)
                .await
                .map(|_| ());
            let third = update()
                .get_at_most::<database::types::PositiveInteger>(connection, 2)
                .await
                .map(|_| ());
            reads.set(Some((one, at_most_one, exact, at_most, third)));
            Ok(())
        })
        .await;
    let (one, at_most_one, exact, at_most, third) = reads.into_inner().unwrap();

    for read in [one, at_most_one, exact, at_most] {
        let past =
            matches!(read, Err(database::Error::RowCount { found: database::Found::PastMax, .. }));
        assert!(past, "{read:?}");
    }
    let (field, error) = decode_failure(third).unwrap();
    assert_eq!(
        (field.as_deref(), error.as_str()),
        (Some("positive_integer"), "a positive_integer that is not positive")
    );
    let first =
        matches!(written, Err(database::Error::RowCount { found: database::Found::PastMax, .. }));
    assert!(first, "{written:?}");
    let updated = "SELECT count(*) FROM stored WHERE non_negative_integer = 7";
    let updated: i64 = client.query_one(updated, &[]).await.unwrap().get(0);
    assert_eq!(updated, 0);
}

#[test]
fn a_method_is_one_of_the_admin_service_exactly_when_the_domain_takes_its_path() {
    let max = database::queries::admin_logs::METHOD_NAME_BYTES_MAX;
    let character = proptest::prop_oneof![
        4 => proptest::char::range('A', 'Z'),
        4 => proptest::char::range('a', 'z'),
        2 => proptest::char::range('0', '9'),
        1 => proptest::sample::select(vec!['.', '/', ' ', '\n', 'É', 'ß', '_']),
    ];
    let length = proptest::prop_oneof![
        proptest::strategy::Just(0),
        proptest::strategy::Just(max),
        proptest::strategy::Just(max + 1),
        0..max + 4
    ];
    let any_names = length.prop_flat_map(move |length| {
        proptest::collection::vec(character.clone(), length).prop_map(String::from_iter)
    });
    let alphanumeric = proptest::prop_oneof![
        proptest::char::range('A', 'Z'),
        proptest::char::range('a', 'z'),
        proptest::char::range('0', '9'),
    ];
    let method_names =
        (proptest::char::range('A', 'Z'), proptest::collection::vec(alphanumeric, 0..max))
            .prop_map(|(first, rest)| std::iter::once(first).chain(rest).collect::<String>());
    agrees(
        &proptest::prop_oneof![any_names, method_names],
        "SELECT $1::text::admin_method",
        |name| format!("/{}/{name}", database::queries::admin_logs::SERVICE),
        |name| {
            database::queries::admin_logs::Method::check(
                database::queries::admin_logs::SERVICE,
                &name,
            )
            .is_ok()
        },
        |name| match name.chars().next() {
            None => "empty",
            Some(_) if name.len() > max => "long",
            Some(first) if !first.is_ascii_uppercase() => "not a capital first",
            Some(_) if name.chars().all(|character| character.is_ascii_alphanumeric()) => "a name",
            Some(_) => "with another character",
        },
        &["empty", "long", "not a capital first", "a name", "with another character"],
    )
    .unwrap();
}

#[test]
fn a_method_of_another_service_is_refused() {
    let method_in = |service: &str| database::queries::admin_logs::Method::new(service, "WhoAmI");

    assert_eq!(method_in("serialmint.admin.v1.AdminService").unwrap().name(), "WhoAmI");
    for service in [
        "serialmint.v1.SerialmintService",
        "cashu_mint.admin.v1.AdminService",
        "",
        "serialmint.admin.v1.AdminServic",
    ] {
        assert_eq!(
            method_in(service),
            Err(database::queries::admin_logs::NotAMethod::OtherService)
        );
    }
}

#[test]
fn a_commit_is_40_lowercase_hex_digits_exactly_when_the_domain_takes_it() {
    let digits = database::queries::admin_logs::COMMIT_DIGITS;
    let hex = proptest::sample::select("0123456789abcdef".chars().collect::<Vec<_>>());
    let character = proptest::prop_oneof![
        8 => hex.clone(),
        1 => proptest::sample::select(vec!['A', 'F', 'g', 'z', ' ', 'é']),
    ];
    let length = proptest::prop_oneof![
        proptest::strategy::Just(digits - 1),
        proptest::strategy::Just(digits),
        proptest::strategy::Just(digits + 1),
        0..digits + 2
    ];
    let strings = |character: proptest::strategy::BoxedStrategy<char>| {
        length.clone().prop_flat_map(move |length| {
            proptest::collection::vec(character.clone(), length).prop_map(String::from_iter)
        })
    };
    agrees(
        &proptest::prop_oneof![strings(hex.boxed()), strings(character.boxed())],
        "SELECT $1::text::git_commit",
        Clone::clone,
        |text| database::queries::admin_logs::Commit::new(&text).is_ok(),
        |text| {
            let hex = text.chars().all(|character| matches!(character, '0'..='9' | 'a'..='f'));
            match (text.chars().count() == digits, hex) {
                (true, true) => "a commit",
                (true, false) => "of another character",
                (false, _) => "of another length",
            }
        },
        &["a commit", "of another character", "of another length"],
    )
    .unwrap();
}

#[test]
fn a_trace_id_is_16_bytes_not_all_zero_exactly_when_the_domain_takes_it() {
    let bytes = database::queries::admin_logs::TRACE_ID_BYTES;
    let length = proptest::prop_oneof![
        3 => proptest::strategy::Just(bytes),
        1 => bytes - 2..bytes + 2
    ];
    let held = proptest::prop_oneof![
        1 => proptest::strategy::Just(vec![0; bytes]),
        4 => length.prop_flat_map(|length| {
            proptest::collection::vec(proptest::arbitrary::any::<u8>(), length)
        }),
    ];
    agrees(
        &held,
        "SELECT $1::bytea::trace_id",
        Clone::clone,
        |held| {
            <[u8; 16]>::try_from(held)
                .ok()
                .and_then(database::queries::admin_logs::TraceId::new)
                .is_some()
        },
        |held| match (held.len() == bytes, held.iter().all(|byte| *byte == 0)) {
            (true, true) => "all zero",
            (true, false) => "a trace id",
            (false, _) => "of another length",
        },
        &["all zero", "a trace id", "of another length"],
    )
    .unwrap();
}

#[test]
fn a_code_is_one_of_grpc_s_exactly_when_the_domain_takes_it() {
    let written = [
        database::queries::admin_logs::Code::Ok,
        database::queries::admin_logs::Code::Cancelled,
        database::queries::admin_logs::Code::Unknown,
        database::queries::admin_logs::Code::InvalidArgument,
        database::queries::admin_logs::Code::DeadlineExceeded,
        database::queries::admin_logs::Code::NotFound,
        database::queries::admin_logs::Code::AlreadyExists,
        database::queries::admin_logs::Code::PermissionDenied,
        database::queries::admin_logs::Code::ResourceExhausted,
        database::queries::admin_logs::Code::FailedPrecondition,
        database::queries::admin_logs::Code::Aborted,
        database::queries::admin_logs::Code::OutOfRange,
        database::queries::admin_logs::Code::Unimplemented,
        database::queries::admin_logs::Code::Internal,
        database::queries::admin_logs::Code::Unavailable,
        database::queries::admin_logs::Code::DataLoss,
        database::queries::admin_logs::Code::Unauthenticated,
    ]
    .map(i16::from);
    let last = written.iter().copied().max().unwrap();
    agrees(
        &(-3_i16..last + 4),
        "SELECT $1::int2::grpc_code",
        |code| *code,
        |code| written.contains(&code),
        |code| match *code {
            code if code < 0 => "negative",
            code if code > last => "past the last",
            _ => "a code",
        },
        &["negative", "past the last", "a code"],
    )
    .unwrap();
}

#[test]
fn a_passkey_s_name_is_one_exactly_when_the_domain_takes_it() {
    let max = database::queries::admin_user_passkeys::NAME_CHARACTERS_MAX;
    let character = proptest::prop_oneof![
        8 => proptest::char::range('a', 'z'),
        1 => proptest::sample::select(vec![' ', '\n', 'é', '鍵', '\0']),
    ];
    let length = proptest::prop_oneof![
        proptest::strategy::Just(0),
        proptest::strategy::Just(max),
        proptest::strategy::Just(max + 1),
        0..max + 4
    ];
    agrees(
        &length.prop_flat_map(move |length| {
            proptest::collection::vec(character.clone(), length).prop_map(String::from_iter)
        }),
        "SELECT $1::text::admin_passkey_name",
        Clone::clone,
        |name| database::queries::admin_user_passkeys::Name::try_from(name).is_ok(),
        |name| match name.chars().count() {
            0 => "empty",
            _ if name.contains('\0') => "with a NUL",
            characters if characters > max => "long",
            _ => "a name",
        },
        &["empty", "with a NUL", "long", "a name"],
    )
    .unwrap();
}

#[test]
fn a_credential_id_is_one_exactly_when_the_domain_takes_it() {
    let max = webauthn::CREDENTIAL_ID_BYTES_MAX;
    let length = proptest::prop_oneof![
        proptest::strategy::Just(0),
        proptest::strategy::Just(1),
        proptest::strategy::Just(max),
        proptest::strategy::Just(max + 1),
        0..max + 4
    ];
    agrees(
        &length.prop_flat_map(|length| {
            proptest::collection::vec(proptest::arbitrary::any::<u8>(), length)
        }),
        "SELECT $1::bytea::webauthn_credential_id",
        Clone::clone,
        |bytes| webauthn::CredentialId::from_bytes(&bytes).is_ok(),
        |bytes| match bytes.len() {
            0 => "empty",
            length if length > max => "long",
            _ => "an id",
        },
        &["empty", "long", "an id"],
    )
    .unwrap();
}

#[test]
fn a_cashu_keyset_id_is_v1_or_v2_exactly_when_the_domain_takes_it() {
    let length = proptest::prop_oneof![
        3 => proptest::strategy::Just(cashu::KEYSET_ID_V1_BYTES),
        3 => proptest::strategy::Just(cashu::KEYSET_ID_V2_BYTES),
        1 => proptest::strategy::Just(0),
        1 => 1..cashu::KEYSET_ID_V2_BYTES + 4,
    ];
    let version = proptest::prop_oneof![
        3 => proptest::strategy::Just(0x00_u8),
        3 => proptest::strategy::Just(0x01_u8),
        1 => proptest::arbitrary::any::<u8>(),
    ];
    let strategy = (length, version).prop_flat_map(|(length, version)| {
        proptest::collection::vec(proptest::arbitrary::any::<u8>(), length).prop_map(
            move |mut bytes| {
                if let Some(first) = bytes.first_mut() {
                    *first = version;
                }
                bytes
            },
        )
    });
    agrees(
        &strategy,
        "SELECT $1::bytea::cashu_keyset_id",
        Clone::clone,
        |bytes| cashu::KeysetId::from_bytes(&bytes).is_ok(),
        |bytes| match (bytes.len(), bytes.first()) {
            (cashu::KEYSET_ID_V1_BYTES, Some(0x00)) => "v1",
            (cashu::KEYSET_ID_V2_BYTES, Some(0x01)) => "v2",
            (cashu::KEYSET_ID_V1_BYTES | cashu::KEYSET_ID_V2_BYTES, _) => "wrong version",
            _ => "wrong length",
        },
        &["v1", "v2", "wrong version", "wrong length"],
    )
    .unwrap();
}

#[test]
fn a_keyset_derivation_index_is_in_bounds_exactly_when_the_domain_takes_it() {
    let max = i32::try_from(database::queries::keysets::DERIVATION_INDEX_MAX).unwrap();
    let strategy = proptest::prop_oneof![
        1 => proptest::strategy::Just(0),
        1 => proptest::strategy::Just(max),
        1 => proptest::strategy::Just(max + 1),
        1 => proptest::strategy::Just(-1),
        2 => 1..=max,
        2 => (max + 1)..=(max + 100),
        2 => -100..0_i32,
        1 => proptest::arbitrary::any::<i32>(),
    ];
    agrees(
        &strategy,
        "SELECT $1::int4::keyset_derivation_index",
        |&value| value,
        |value| {
            u32::try_from(value)
                .ok()
                .and_then(|v| database::queries::keysets::DerivationIndex::new(v).ok())
                .is_some()
        },
        |&value| {
            if value < 0 {
                "negative"
            } else if value == 0 {
                "initial"
            } else if value <= max {
                "rotated"
            } else {
                "past max"
            }
        },
        &["negative", "initial", "rotated", "past max"],
    )
    .unwrap();
}

#[test]
fn a_keyset_input_fee_is_in_bounds_exactly_when_the_domain_takes_it() {
    let max = i32::try_from(database::queries::keysets::INPUT_FEE_PARTS_PER_THOUSAND_MAX).unwrap();
    let strategy = proptest::prop_oneof![
        1 => proptest::strategy::Just(0),
        1 => proptest::strategy::Just(max),
        1 => proptest::strategy::Just(max + 1),
        1 => proptest::strategy::Just(-1),
        2 => 1..=max,
        2 => (max + 1)..=(max + 1000),
        2 => -100..0_i32,
        1 => proptest::arbitrary::any::<i32>(),
    ];
    agrees(
        &strategy,
        "SELECT $1::int4::keyset_input_fee_parts_per_thousand",
        |&value| value,
        |value| {
            u32::try_from(value)
                .ok()
                .and_then(|v| database::queries::keysets::InputFeePartsPerThousand::new(v).ok())
                .is_some()
        },
        |&value| {
            if value < 0 {
                "negative"
            } else if value == 0 {
                "zero"
            } else if value <= max {
                "positive"
            } else {
                "past max"
            }
        },
        &["negative", "zero", "positive", "past max"],
    )
    .unwrap();
}

const SECP256K1_FIELD_PRIME: [u8; 32] = [
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfe, 0xff, 0xff, 0xfc, 0x2f,
];

const SECP256K1_GROUP_ORDER: [u8; 32] = [
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfe,
    0xba, 0xae, 0xdc, 0xe6, 0xaf, 0x48, 0xa0, 0x3b, 0xbf, 0xd2, 0x5e, 0x8c, 0xd0, 0x36, 0x41, 0x41,
];

#[test]
fn a_cashu_point_matches_compressed_prefix_and_field_bound() {
    let mut below_prime = SECP256K1_FIELD_PRIME;
    below_prime[31] -= 1;
    let mut above_prime = SECP256K1_FIELD_PRIME;
    above_prime[31] += 1;

    let with_prefix = |prefix: u8, coordinate: [u8; 32]| {
        let mut bytes = Vec::with_capacity(cashu::POINT_COMPRESSED_BYTES);
        bytes.push(prefix);
        bytes.extend_from_slice(&coordinate);
        bytes
    };
    let valid_prefix =
        proptest::prop_oneof![proptest::strategy::Just(0x02_u8), proptest::strategy::Just(0x03_u8)];
    let tail = proptest::collection::vec(proptest::arbitrary::any::<u8>(), 32);
    let prefixed = (valid_prefix, tail).prop_map(|(prefix, mut coordinate)| {
        let mut bytes = Vec::with_capacity(cashu::POINT_COMPRESSED_BYTES);
        bytes.push(prefix);
        bytes.append(&mut coordinate);
        bytes
    });
    let strategy = proptest::prop_oneof![
        3 => prefixed,
        1 => proptest::strategy::Just(with_prefix(0x02, below_prime)),
        1 => proptest::strategy::Just(with_prefix(0x02, SECP256K1_FIELD_PRIME)),
        1 => proptest::strategy::Just(with_prefix(0x03, above_prime)),
        1 => proptest::strategy::Just(with_prefix(0x04, [1; 32])),
        1 => proptest::collection::vec(proptest::arbitrary::any::<u8>(), 0..36),
    ];

    agrees(
        &strategy,
        "SELECT $1::bytea::cashu_point",
        Clone::clone,
        |bytes| {
            bytes.len() == cashu::POINT_COMPRESSED_BYTES
                && matches!(bytes[0], 0x02 | 0x03)
                && bytes[1..] < SECP256K1_FIELD_PRIME[..]
        },
        |bytes| {
            if bytes.len() != cashu::POINT_COMPRESSED_BYTES {
                "wrong length"
            } else if !matches!(bytes[0], 0x02 | 0x03) {
                "wrong prefix"
            } else if bytes[1..] >= SECP256K1_FIELD_PRIME[..] {
                "past prime"
            } else {
                "valid encoding"
            }
        },
        &["valid encoding", "wrong prefix", "past prime", "wrong length"],
    )
    .unwrap();
}

#[test]
fn a_cashu_scalar_is_nonzero_below_group_order_exactly_when_the_domain_takes_it() {
    let mut below_order = SECP256K1_GROUP_ORDER;
    below_order[31] -= 1;
    let mut above_order = SECP256K1_GROUP_ORDER;
    above_order[31] += 1;

    let strategy = proptest::prop_oneof![
        3 => proptest::collection::vec(proptest::arbitrary::any::<u8>(), cashu::SCALAR_BYTES),
        1 => proptest::strategy::Just(vec![0_u8; cashu::SCALAR_BYTES]),
        1 => proptest::strategy::Just(below_order.to_vec()),
        1 => proptest::strategy::Just(SECP256K1_GROUP_ORDER.to_vec()),
        1 => proptest::strategy::Just(above_order.to_vec()),
        1 => proptest::collection::vec(proptest::arbitrary::any::<u8>(), 0..35),
    ];

    agrees(
        &strategy,
        "SELECT $1::bytea::cashu_scalar",
        Clone::clone,
        |bytes| cashu::Scalar::from_bytes(&bytes).is_ok(),
        |bytes| {
            if bytes.len() != cashu::SCALAR_BYTES {
                "wrong length"
            } else if bytes.iter().all(|byte| *byte == 0) {
                "zero"
            } else if bytes.as_slice() >= SECP256K1_GROUP_ORDER.as_slice() {
                "past order"
            } else {
                "valid scalar"
            }
        },
        &["valid scalar", "zero", "past order", "wrong length"],
    )
    .unwrap();
}

#[test]
fn a_cashu_denomination_is_power_of_two_in_bounds_exactly_when_the_domain_takes_it() {
    let max = i64::try_from(database::queries::DENOMINATION_MAX).unwrap();
    let powers = (0_u32..32).map(|bit| 1_i64 << bit).collect::<Vec<_>>();
    let strategy = proptest::prop_oneof![
        3 => proptest::sample::select(powers),
        1 => proptest::strategy::Just(0_i64),
        1 => proptest::strategy::Just(-1_i64),
        1 => proptest::strategy::Just(3_i64),
        1 => proptest::strategy::Just(max + 1),
        1 => proptest::strategy::Just(max * 2),
        1 => proptest::arbitrary::any::<i64>(),
    ];
    agrees(
        &strategy,
        "SELECT $1::int8::cashu_denomination",
        |&value| value,
        |value| {
            u64::try_from(value)
                .ok()
                .and_then(|amount| database::queries::Denomination::new(amount).ok())
                .is_some()
        },
        |&value| {
            if value <= 0 {
                "not positive"
            } else if value > max {
                "past max"
            } else if (value & (value - 1)) != 0 {
                "not power of two"
            } else {
                "valid denomination"
            }
        },
        &["not positive", "past max", "not power of two", "valid denomination"],
    )
    .unwrap();
}

#[test]
fn a_cashu_proof_secret_is_in_bounds_exactly_when_the_domain_takes_it() {
    let max = database::queries::proofs::SECRET_BYTES_MAX;
    let short_char = proptest::prop_oneof![
        8 => proptest::char::range('a', 'z'),
        1 => proptest::sample::select(vec![' ', '\n', 'é', '\0']),
    ];
    let short = (0..32_usize).prop_flat_map(move |length| {
        proptest::collection::vec(short_char.clone(), length).prop_map(String::from_iter)
    });
    let strategy = proptest::prop_oneof![
        1 => proptest::strategy::Just(String::new()),
        1 => proptest::strategy::Just("a".repeat(max)),
        1 => proptest::strategy::Just("é".repeat(max / 2)),
        1 => proptest::strategy::Just("a".repeat(max + 1)),
        1 => proptest::strategy::Just(format!("{}a", "é".repeat(max / 2))),
        1 => proptest::strategy::Just("has\0nul".to_owned()),
        4 => short,
    ];
    agrees(
        &strategy,
        "SELECT $1::text::cashu_proof_secret",
        Clone::clone,
        |text| database::queries::proofs::ProofSecret::try_from(text).is_ok(),
        |text| {
            if text.is_empty() {
                "empty"
            } else if text.contains('\0') {
                "with a NUL"
            } else if text.len() > max {
                "too long"
            } else {
                "valid secret"
            }
        },
        &["empty", "with a NUL", "too long", "valid secret"],
    )
    .unwrap();
}

#[test]
fn a_cashu_proof_witness_is_in_bounds_exactly_when_the_domain_takes_it() {
    let max = database::queries::proofs::WITNESS_BYTES_MAX;
    let short_char = proptest::prop_oneof![
        8 => proptest::char::range('a', 'z'),
        1 => proptest::sample::select(vec![' ', '\n', 'é', '\0']),
    ];
    let short = (0..32_usize).prop_flat_map(move |length| {
        proptest::collection::vec(short_char.clone(), length).prop_map(String::from_iter)
    });
    let strategy = proptest::prop_oneof![
        1 => proptest::strategy::Just(String::new()),
        1 => proptest::strategy::Just("a".repeat(max)),
        1 => proptest::strategy::Just("é".repeat(max / 2)),
        1 => proptest::strategy::Just("a".repeat(max + 1)),
        1 => proptest::strategy::Just(format!("{}a", "é".repeat(max / 2))),
        1 => proptest::strategy::Just("has\0nul".to_owned()),
        4 => short,
    ];
    agrees(
        &strategy,
        "SELECT $1::text::cashu_proof_witness",
        Clone::clone,
        |text| database::queries::proofs::ProofWitness::try_from(text).is_ok(),
        |text| {
            if text.is_empty() {
                "empty"
            } else if text.contains('\0') {
                "with a NUL"
            } else if text.len() > max {
                "too long"
            } else {
                "valid witness"
            }
        },
        &["empty", "with a NUL", "too long", "valid witness"],
    )
    .unwrap();
}

#[test]
fn a_bolt11_invoice_agrees_with_the_domain() {
    let prefix = proptest::prop_oneof![
        proptest::strategy::Just("lnbc"),
        proptest::strategy::Just("lntb"),
        proptest::strategy::Just("lnbcrt"),
        proptest::strategy::Just("lntbs"),
        proptest::strategy::Just("lnsb"),
    ];
    let amount = proptest::prop_oneof![
        proptest::strategy::Just(""),
        proptest::strategy::Just("100"),
        proptest::strategy::Just("10m"),
        proptest::strategy::Just("50u"),
        proptest::strategy::Just("100n"),
        proptest::strategy::Just("250p"),
    ];
    let body = proptest::string::string_regex("[02-9ac-hj-np-z]{1,64}").unwrap();
    let valid = (prefix, amount, body).prop_map(|(head, amt, tail)| format!("{head}{amt}1{tail}"));
    let too_long = proptest::strategy::Just(format!(
        "lnbc1{}",
        "a".repeat(database::queries::mint_quotes::BOLT11_LENGTH_MAX - 4)
    ));
    let strategy = proptest::prop_oneof![
        3 => valid,
        1 => proptest::strategy::Just(String::new()),
        1 => proptest::strategy::Just("lnbc".to_owned()),
        1 => proptest::strategy::Just("lnbcrt".to_owned()),
        1 => proptest::strategy::Just("lntbs".to_owned()),
        1 => proptest::strategy::Just("lnbcrt1".to_owned()),
        1 => proptest::strategy::Just("lntbs1".to_owned()),
        1 => proptest::strategy::Just("lnbc1p0".to_owned()),
        1 => proptest::strategy::Just("lnbcm1p0".to_owned()),
        1 => proptest::strategy::Just("lnbc10x1p0".to_owned()),
        1 => proptest::strategy::Just("lnbc21x1p0".to_owned()),
        1 => proptest::strategy::Just("lnbc100n1p01".to_owned()),
        1 => proptest::strategy::Just("lnbc100n1p0b".to_owned()),
        1 => proptest::strategy::Just("lnbc100n1p0i".to_owned()),
        1 => proptest::strategy::Just("lnbc100n1p0o".to_owned()),
        1 => proptest::strategy::Just("LNBC100N1P0".to_owned()),
        1 => proptest::strategy::Just("lnbc100n1p0!".to_owned()),
        1 => proptest::strategy::Just("bc1qxy2kgdygjrsqtzq2n0yrf2493p83kkfjhx0wlh".to_owned()),
        1 => too_long,
        1 => ".*",
    ];

    agrees(
        &strategy,
        "SELECT $1::text::bolt11",
        Clone::clone,
        |text| database::queries::mint_quotes::Bolt11Invoice::new(text).is_ok(),
        |text| {
            if text.len() > database::queries::mint_quotes::BOLT11_LENGTH_MAX {
                "too long"
            } else if database::queries::mint_quotes::Bolt11Invoice::new(text.clone()).is_ok() {
                "valid"
            } else {
                "invalid format"
            }
        },
        &["valid", "too long", "invalid format"],
    )
    .unwrap();
}

#[test]
fn a_payment_preimage_agrees_with_the_domain() {
    let expected = database::queries::melt_quotes::PREIMAGE_BYTES;
    let length = proptest::prop_oneof![
        proptest::strategy::Just(0),
        proptest::strategy::Just(expected - 1),
        proptest::strategy::Just(expected),
        proptest::strategy::Just(expected + 1),
        0..expected + 8
    ];

    agrees(
        &length.prop_flat_map(|length| {
            proptest::collection::vec(proptest::arbitrary::any::<u8>(), length)
        }),
        "SELECT $1::bytea::payment_preimage",
        Clone::clone,
        |bytes| <[u8; 32]>::try_from(bytes.as_slice()).is_ok(),
        |bytes| match bytes.len() {
            0 => "empty",
            length if length < expected => "short",
            length if length == expected => "32 bytes",
            _ => "long",
        },
        &["empty", "short", "32 bytes", "long"],
    )
    .unwrap();
}
