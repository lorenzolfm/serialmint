//! `Samples`, wire to domain and back.

use db::queries::samples::{NewSample, Sample};
use scaffold::features;
use tonic::{Request, Response, Status};

use crate::{
    grpc::{self, parse::parse},
    proto::{
        self,
        samples_server::{Samples, SamplesServer},
    },
};

pub(super) struct SamplesService {
    db: db::Db,
}

pub(super) fn server(db: db::Db) -> SamplesServer<SamplesService> {
    SamplesServer::new(SamplesService { db })
}

#[tonic::async_trait]
impl Samples for SamplesService {
    async fn create_sample(
        &self,
        request: Request<proto::CreateSampleRequest>,
    ) -> Result<Response<proto::SampleResponse>, Status> {
        // First, as past this there is no way to hold a value that breaks a rule.
        let sample = parse_request(request.into_inner())?;

        let sample = features::samples::create(&self.db, sample)
            .await
            .map_err(|error| grpc::internal(&error))?;
        Ok(Response::new(sample_response(sample)))
    }
}

/// Each field in the order of the message, so a request with more than one wrong names the first.
fn parse_request(request: proto::CreateSampleRequest) -> Result<NewSample, Status> {
    // Each field by name, so that one added to the message fails to compile here until it's parsed.
    let proto::CreateSampleRequest {
        non_empty_text,
        non_empty_bytea,
        pos_smallint,
        pos_int,
        pos_bigint,
        non_neg_smallint,
        non_neg_int,
        non_neg_bigint,
        tautology,
        uuidv7,
    } = request;

    Ok(NewSample {
        non_empty_text: parse!(non_empty_text)?,
        non_empty_bytea: parse!(non_empty_bytea)?,
        pos_smallint: parse!(pos_smallint)?,
        pos_int: parse!(pos_int)?,
        pos_bigint: parse!(pos_bigint)?,
        non_neg_smallint: parse!(non_neg_smallint)?,
        non_neg_int: parse!(non_neg_int)?,
        non_neg_bigint: parse!(non_neg_bigint)?,
        tautology: parse!(tautology)?,
        uuidv7: parse!(uuidv7)?,
    })
}

fn sample_response(sample: Sample) -> proto::SampleResponse {
    let Sample {
        id,
        values:
            NewSample {
                non_empty_text,
                non_empty_bytea,
                pos_smallint,
                pos_int,
                pos_bigint,
                non_neg_smallint,
                non_neg_int,
                non_neg_bigint,
                tautology,
                uuidv7,
            },
    } = sample;

    proto::SampleResponse {
        id: *id,
        non_empty_text: non_empty_text.into_string(),
        non_empty_bytea: non_empty_bytea.into_vec(),
        pos_smallint: (*pos_smallint).into(),
        pos_int: *pos_int,
        pos_bigint: *pos_bigint,
        non_neg_smallint: (*non_neg_smallint).into(),
        non_neg_int: *non_neg_int,
        non_neg_bigint: *non_neg_bigint,
        tautology: *tautology,
        uuidv7: uuidv7.hyphenated().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use proptest::{
        collection::vec,
        prelude::*,
        test_runner::{Config, TestRunner},
    };
    use tokio::runtime::Runtime;
    use tokio_postgres::{Client, Row, error::SqlState};
    use tonic::{Code, transport::Channel};

    use crate::{
        grpc::testing::Served,
        proto::{self, CreateSampleRequest, samples_client::SamplesClient},
    };

    /// A version 7 uuid of RFC 9562's variant, the one the rule takes.
    const V7: &str = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";

    /// What the rules take, each at its edge where it has one: the least and the most of each
    /// integer, one byte that is a NUL, and one character.
    fn taken() -> CreateSampleRequest {
        CreateSampleRequest {
            non_empty_text: "a".to_owned(),
            non_empty_bytea: vec![0],
            pos_smallint: 32767,
            pos_int: i32::MAX,
            pos_bigint: 1,
            non_neg_smallint: 0,
            non_neg_int: 0,
            non_neg_bigint: i64::MAX,
            tautology: true,
            uuidv7: V7.to_owned(),
        }
    }

    /// The rows of `samples`, each as its id and the text of its columns' base types, through a
    /// client that looks at the database from outside the server.
    async fn stored(client: &Client) -> Result<Vec<proto::SampleResponse>, tokio_postgres::Error> {
        let select =
            "SELECT id, non_empty_text::text, non_empty_bytea::bytea, pos_smallint::smallint,
                             pos_int::integer, pos_bigint::bigint, non_neg_smallint::smallint,
                             non_neg_int::integer, non_neg_bigint::bigint, tautology::boolean,
                             uuidv7::text
                      FROM samples ORDER BY id";
        let rows = client.query(select, &[]).await?;
        rows.iter().map(sample).collect()
    }

    /// A row of the columns that [`stored`] and [`STORE_TAKES`] select, as the message.
    fn sample(row: &Row) -> Result<proto::SampleResponse, tokio_postgres::Error> {
        Ok(proto::SampleResponse {
            id: row.try_get(0)?,
            non_empty_text: row.try_get(1)?,
            non_empty_bytea: row.try_get(2)?,
            pos_smallint: row.try_get::<_, i16>(3)?.into(),
            pos_int: row.try_get(4)?,
            pos_bigint: row.try_get(5)?,
            non_neg_smallint: row.try_get::<_, i16>(6)?.into(),
            non_neg_int: row.try_get(7)?,
            non_neg_bigint: row.try_get(8)?,
            tautology: row.try_get(9)?,
            uuidv7: row.try_get(10)?,
        })
    }

    async fn client(served: &Served) -> Result<SamplesClient<Channel>, tonic::transport::Error> {
        SamplesClient::connect(served.url.clone()).await
    }

    #[tokio::test]
    async fn creates_a_sample_and_gives_it_back_as_stored() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();

        let sample = client.create_sample(taken()).await.unwrap().into_inner();

        // The id is the row's, whatever the database gave it.
        let stored = stored(&served.look().await.unwrap()).await.unwrap();
        let [row] = stored.as_slice() else { panic!("{stored:?}") };
        let expected = proto::SampleResponse {
            id: row.id,
            non_empty_text: "a".to_owned(),
            non_empty_bytea: vec![0],
            pos_smallint: 32767,
            pos_int: i32::MAX,
            pos_bigint: 1,
            non_neg_smallint: 0,
            non_neg_int: 0,
            non_neg_bigint: i64::MAX,
            tautology: true,
            uuidv7: V7.to_owned(),
        };
        assert_eq!(sample, expected);
        assert_eq!(stored, [expected]);
    }

    /// Each sample is a row of its own, and its response names that row's id and no other's.
    #[tokio::test]
    async fn gives_each_sample_the_id_of_its_own_row() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();

        let first = client.create_sample(taken()).await.unwrap().into_inner();
        let request = CreateSampleRequest { non_empty_text: "b".to_owned(), ..taken() };
        let second = client.create_sample(request).await.unwrap().into_inner();

        assert_ne!(first.id, second.id);
        assert_eq!(stored(&served.look().await.unwrap()).await.unwrap(), [first, second]);
    }

    /// A uuid in capitals and braces, which both the uuid crate and Postgres read, comes back in the
    /// one form that Postgres prints.
    #[tokio::test]
    async fn gives_a_uuid_back_hyphenated_in_lowercase() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();
        let braced = format!("{{{}}}", V7.to_uppercase());

        let request = CreateSampleRequest { uuidv7: braced, ..taken() };
        let sample = client.create_sample(request).await.unwrap().into_inner();

        assert_eq!(sample.uuidv7, V7);
        let stored = stored(&served.look().await.unwrap()).await.unwrap();
        assert_eq!(stored.iter().map(|sample| sample.uuidv7.as_str()).collect::<Vec<_>>(), [V7]);
    }

    /// What a case changes in a request that is taken.
    type Breaks = fn(&mut CreateSampleRequest);

    /// Each field broken on its own, at each edge of its rule, and each refused before the
    /// feature, so it writes nothing, with a message that names the field.
    #[tokio::test]
    async fn refuses_each_field_that_breaks_its_rule_and_writes_nothing() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();

        let refusals: &[(Breaks, &str)] = &[
            (|r| r.non_empty_text = String::new(), "non_empty_text is empty"),
            (|r| r.non_empty_text = "a\0b".to_owned(), "non_empty_text holds a NUL character"),
            (|r| r.non_empty_bytea = Vec::new(), "non_empty_bytea is empty"),
            (|r| r.pos_smallint = 0, "pos_smallint is not positive"),
            (|r| r.pos_smallint = -1, "pos_smallint is not positive"),
            (|r| r.pos_smallint = 32768, "pos_smallint is out of a smallint's range"),
            (|r| r.pos_smallint = -32769, "pos_smallint is out of a smallint's range"),
            (|r| r.pos_int = 0, "pos_int is not positive"),
            (|r| r.pos_int = i32::MIN, "pos_int is not positive"),
            (|r| r.pos_bigint = 0, "pos_bigint is not positive"),
            (|r| r.pos_bigint = i64::MIN, "pos_bigint is not positive"),
            (|r| r.non_neg_smallint = -1, "non_neg_smallint is negative"),
            (|r| r.non_neg_smallint = 32768, "non_neg_smallint is out of a smallint's range"),
            (|r| r.non_neg_int = -1, "non_neg_int is negative"),
            (|r| r.non_neg_bigint = -1, "non_neg_bigint is negative"),
            (|r| r.tautology = false, "tautology is not true"),
            (|r| r.uuidv7 = String::new(), "uuidv7 is not a uuid"),
            (|r| r.uuidv7 = "0190a1b2-c3d4-7e5f-8a6b".to_owned(), "uuidv7 is not a uuid"),
            (
                |r| r.uuidv7 = "0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b".to_owned(),
                "uuidv7 is not a version 7 uuid",
            ),
            // Version 7's bits, of Microsoft's variant, where Postgres has no version at all.
            (
                |r| r.uuidv7 = "0190a1b2-c3d4-7e5f-ca6b-7c8d9e0f1a2b".to_owned(),
                "uuidv7 is not a version 7 uuid",
            ),
        ];

        let mut wrong = Vec::new();
        for (index, (breaks, expected)) in refusals.iter().enumerate() {
            let mut request = taken();
            breaks(&mut request);
            match client.create_sample(request).await {
                Err(status) if status.code() == Code::InvalidArgument => {
                    if status.message() != *expected {
                        wrong.push(format!("{index}: {:?}, not {expected:?}", status.message()));
                    }
                },
                other => wrong.push(format!("{index}: {other:?}, where {expected:?}")),
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert_eq!(stored(&served.look().await.unwrap()).await.unwrap(), Vec::new());
    }

    /// The first field that breaks its rule is the one that the message names.
    #[tokio::test]
    async fn names_the_first_field_that_breaks_its_rule() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();

        let request = CreateSampleRequest { pos_int: 0, tautology: false, ..taken() };
        let status = client.create_sample(request).await.unwrap_err();

        assert_eq!(
            (status.code(), status.message()),
            (Code::InvalidArgument, "pos_int is not positive")
        );
    }

    /// Each a request and a few statements, so a couple of hundred cost well under a second.
    const CASES: u32 = 256;

    /// The values of a request, each cast from the type the wire sends it as, through the base type
    /// to the domain, and back to the base type, as [`sample`] reads it. The id is the database's to
    /// give, so it's 0 here, and a case compares it with the row's.
    const STORE_TAKES: &str = "SELECT 0, $1::text::non_empty_text::text,
                                      $2::bytea::non_empty_bytea::bytea,
                                      $3::integer::smallint::pos_smallint::smallint,
                                      $4::integer::pos_int::integer,
                                      $5::bigint::pos_bigint::bigint,
                                      $6::integer::smallint::non_neg_smallint::smallint,
                                      $7::integer::non_neg_int::integer,
                                      $8::bigint::non_neg_bigint::bigint,
                                      $9::boolean::tautology::boolean,
                                      $10::text::uuid::uuidv7::text";

    /// What Postgres makes of `request`'s values with no Rust type in the way: the row it would
    /// store, or `None` for a refusal that a rule or a base type is about. Any other error says
    /// nothing of the rules, so it fails the case.
    async fn store_takes(
        client: &Client,
        request: &CreateSampleRequest,
    ) -> Result<Option<proto::SampleResponse>, tokio_postgres::Error> {
        let row = client
            .query_one(
                STORE_TAKES,
                &[
                    &request.non_empty_text,
                    &request.non_empty_bytea,
                    &request.pos_smallint,
                    &request.pos_int,
                    &request.pos_bigint,
                    &request.non_neg_smallint,
                    &request.non_neg_int,
                    &request.non_neg_bigint,
                    &request.tautology,
                    &request.uuidv7,
                ],
            )
            .await;
        match row {
            Ok(row) => sample(&row).map(Some),
            Err(error) => match error.code() {
                // A domain's `CHECK`; a NUL, which text can't hold; an int32 that a smallint
                // can't; and text that isn't a uuid.
                Some(
                    &SqlState::CHECK_VIOLATION
                    | &SqlState::CHARACTER_NOT_IN_REPERTOIRE
                    | &SqlState::NUMERIC_VALUE_OUT_OF_RANGE
                    | &SqlState::INVALID_TEXT_REPRESENTATION,
                ) => Ok(None),
                _ => Err(error),
            },
        }
    }

    /// Mostly what a rule takes, so that about one request in five has every field taken, and the
    /// rest one or more fields that a rule refuses, at its edges.
    fn text() -> impl Strategy<Value = String> {
        let character = any::<char>().prop_filter("a NUL is a case of its own", |c| *c != '\0');
        prop_oneof![
            8 => vec(character, 1..4).prop_map(String::from_iter),
            1 => Just(String::new()),
            1 => Just("a\0b".to_owned()),
        ]
    }

    fn bytes() -> impl Strategy<Value = Vec<u8>> {
        prop_oneof![9 => vec(any::<u8>(), 1..4), 1 => Just(Vec::new())]
    }

    /// For a smallint's domain that takes `least` and above, on the int32 that the wire sends.
    fn smallint(least: i32) -> impl Strategy<Value = i32> {
        let (min, max) = (i32::from(i16::MIN), i32::from(i16::MAX));
        prop_oneof![
            8 => least..=max,
            1 => prop_oneof![Just(least - 1), Just(max + 1), Just(min - 1), Just(min)],
            1 => any::<i32>(),
        ]
    }

    fn int(least: i32) -> impl Strategy<Value = i32> {
        prop_oneof![8 => least..=i32::MAX, 1 => Just(least - 1), 1 => i32::MIN..least]
    }

    fn bigint(least: i64) -> impl Strategy<Value = i64> {
        prop_oneof![8 => least..=i64::MAX, 1 => Just(least - 1), 1 => i64::MIN..least]
    }

    fn tautology() -> impl Strategy<Value = bool> {
        prop_oneof![9 => Just(true), 1 => Just(false)]
    }

    /// Mostly a version 7 uuid, in a form that both the uuid crate and Postgres read: hyphenated,
    /// plain, braced, or in capitals. The rest any uuid, which is mostly of another version or
    /// variant, and text that is no uuid.
    fn uuid() -> impl Strategy<Value = String> {
        let v7 = any::<[u8; 16]>().prop_map(|mut bytes| {
            bytes[6] = (bytes[6] & 0x0f) | 0x70;
            bytes[8] = (bytes[8] & 0x3f) | 0x80;
            uuid::Uuid::from_bytes(bytes)
        });
        let v7 = (v7, 0_u8..4).prop_map(|(uuid, form)| match form {
            0 => uuid.hyphenated().to_string(),
            1 => uuid.simple().to_string(),
            2 => uuid.braced().to_string(),
            _ => uuid.hyphenated().to_string().to_uppercase(),
        });
        prop_oneof![
            8 => v7,
            1 => any::<u128>().prop_map(|bits| uuid::Uuid::from_u128(bits).to_string()),
            1 => prop_oneof![Just(String::new()), Just("not a uuid".to_owned())],
        ]
    }

    fn request() -> impl Strategy<Value = CreateSampleRequest> {
        let first = (text(), bytes(), smallint(1), int(1), bigint(1));
        let second = (smallint(0), int(0), bigint(0), tautology(), uuid());
        (first, second).prop_map(|(first, second)| CreateSampleRequest {
            non_empty_text: first.0,
            non_empty_bytea: first.1,
            pos_smallint: first.2,
            pos_int: first.3,
            pos_bigint: first.4,
            non_neg_smallint: second.0,
            non_neg_int: second.1,
            non_neg_bigint: second.2,
            tautology: second.3,
            uuidv7: second.4,
        })
    }

    /// The server takes a request exactly when Postgres takes its values, with no Rust type in the
    /// way. Taken, it gives back and stores what Postgres would print for them. Refused, it says
    /// `INVALID_ARGUMENT` and stores nothing. So a field that the server parses differently from
    /// its column, through the width, the uuid's text or the rule, fails a case.
    #[test]
    fn takes_a_request_exactly_when_postgres_takes_its_values() {
        let runtime = Runtime::new().unwrap();
        let served = runtime.block_on(Served::start()).unwrap();
        let client = runtime.block_on(client(&served)).unwrap();
        let look = runtime.block_on(served.look()).unwrap();
        // A cast reads no table, so it needs no SERIALIZABLE, which would keep each one in the SSI
        // bookkeeping that every test's database shares, beside a test that holds one open.
        let isolation = "SET default_transaction_isolation = 'read committed'";
        runtime.block_on(look.batch_execute(isolation)).unwrap();

        // No file of failures, as the source is read-only in the sandbox. A failure prints its case.
        let config = Config { cases: CASES, failure_persistence: None, ..Config::default() };
        let mut runner = TestRunner::new(config);
        let (created, refused) = (Cell::new(0_u32), Cell::new(0_u32));
        runner
            .run(&request(), |request| {
                let fail = |error: &dyn std::error::Error| TestCaseError::fail(error.to_string());
                let expected = runtime.block_on(store_takes(&look, &request));
                let expected = expected.map_err(|error| fail(&error))?;
                let before = runtime.block_on(stored(&look)).map_err(|error| fail(&error))?;

                // A clone shares the channel, and the runner's closure can't hold the client mutably.
                let response = runtime.block_on(client.clone().create_sample(request));

                let after = runtime.block_on(stored(&look)).map_err(|error| fail(&error))?;
                match (expected, response) {
                    (Some(expected), Ok(response)) => {
                        created.set(created.get() + 1);
                        let response = response.into_inner();
                        prop_assert_eq!(after.len(), before.len() + 1);
                        prop_assert_eq!(after.last(), Some(&response));
                        let values = proto::SampleResponse { id: 0, ..response };
                        prop_assert_eq!(&values, &expected);
                    },
                    (None, Err(status)) => {
                        refused.set(refused.get() + 1);
                        prop_assert_eq!(status.code(), Code::InvalidArgument, "{:?}", status);
                        prop_assert_eq!(after.len(), before.len());
                    },
                    (expected, response) => {
                        prop_assert!(
                            false,
                            "Postgres made {:?}, the server {:?}",
                            expected,
                            response
                        );
                    },
                }
                Ok(())
            })
            .unwrap();

        // So that a strategy that stopped making either can't pass for one that agrees on it.
        let (created, refused) = (created.get(), refused.get());
        assert!(created > 0 && refused > 0, "{created} created, {refused} refused");
    }
}
