//! `SamplesService`, wire to domain and back, and each outcome to its status.

use database::{
    Page,
    queries::samples::NewSample,
    types::{NonEmptyText, Uuidv7},
};
use scaffold::{
    features::{
        self,
        samples::{ArchiveOutcome, CreateOutcome, PageSize, Sample},
    },
    watch::Opened,
};
use time::OffsetDateTime;
use tonic::{Request, Response, Status, codegen::BoxStream};

use crate::{
    failure::{self, SampleFailure, SampleRefusal},
    grpc,
    parse::parse,
    proto::{
        self,
        samples_service_server::{SamplesService, SamplesServiceServer},
    },
    state::AppState,
};

pub(super) struct Samples {
    state: AppState,
}

pub(super) fn server(state: AppState) -> SamplesServiceServer<Samples> {
    SamplesServiceServer::new(Samples { state })
}

/// `NOT_FOUND`, from `GetSample` and `ArchiveSample` alike, `FAILED_PRECONDITION` for an archived
/// sample, which no retry gets through, and `ALREADY_EXISTS` for a secret that another sample has.
impl From<SampleRefusal> for Status {
    fn from(refusal: SampleRefusal) -> Self {
        let message = refusal.message();
        match refusal {
            SampleRefusal::NotFound => Self::not_found(message),
            SampleRefusal::ArchivedAlready => Self::failed_precondition(message),
            SampleRefusal::SecretTaken => Self::already_exists(message),
        }
    }
}

/// The database's failure as its status says, and the server's own, a secret or a note that didn't
/// seal or open, as `INTERNAL`, which says no more.
fn failure_status(error: &features::samples::Error) -> Status {
    match SampleFailure::of(error) {
        SampleFailure::Database(error) => grpc::database_status(error),
        SampleFailure::Internal => {
            tracing::error!(%error, "a sample failed");
            Status::internal(failure::INTERNAL)
        },
    }
}

#[tonic::async_trait]
impl SamplesService for Samples {
    async fn create_sample(
        &self,
        request: Request<proto::CreateSampleRequest>,
    ) -> Result<Response<proto::CreateSampleResponse>, Status> {
        // First, as past this there is no way to hold a value that breaks a rule.
        let (sample, secret, note) = parse_request(request.into_inner())?;

        let (cipher, indexes) = (self.state.cipher.as_ref(), self.state.indexes.as_ref());
        let created =
            features::samples::create(&self.state.database, cipher, indexes, sample, secret, note);
        match created.await {
            Ok(CreateOutcome::Created(sample)) => {
                let sample = Some(sample_message(sample));
                Ok(Response::new(proto::CreateSampleResponse { sample }))
            },
            Ok(CreateOutcome::SecretTaken) => Err(SampleRefusal::SecretTaken.into()),
            Err(error) => Err(failure_status(&error)),
        }
    }

    async fn get_sample(
        &self,
        request: Request<proto::GetSampleRequest>,
    ) -> Result<Response<proto::GetSampleResponse>, Status> {
        let proto::GetSampleRequest { public_id } = request.into_inner();
        let public_id = parse!(public_id)?;

        let (cipher, indexes) = (self.state.cipher.as_ref(), self.state.indexes.as_ref());
        match features::samples::get(&self.state.database, cipher, indexes, public_id).await {
            Ok(Some(sample)) => {
                let sample = Some(sample_message(sample));
                Ok(Response::new(proto::GetSampleResponse { sample }))
            },
            Ok(None) => Err(SampleRefusal::NotFound.into()),
            Err(error) => Err(failure_status(&error)),
        }
    }

    async fn list_samples(
        &self,
        request: Request<proto::ListSamplesRequest>,
    ) -> Result<Response<proto::ListSamplesResponse>, Status> {
        let proto::ListSamplesRequest { page_size, after } = request.into_inner();
        // proto3 sends an unset field as 0, and a client that leaves it out wants a page and not
        // none, so 0 is absent, and absent is the most.
        let page_size = (page_size != 0).then_some(page_size);
        let page_size: Option<PageSize> = parse!(page_size)?;
        let page_size = page_size.unwrap_or(PageSize::MAX);
        let after = parse!(after)?;

        let (cipher, indexes) = (self.state.cipher.as_ref(), self.state.indexes.as_ref());
        match features::samples::list(&self.state.database, cipher, indexes, after, page_size).await
        {
            Ok(page) => Ok(Response::new(page_response(page))),
            Err(error) => Err(failure_status(&error)),
        }
    }

    async fn archive_sample(
        &self,
        request: Request<proto::ArchiveSampleRequest>,
    ) -> Result<Response<proto::ArchiveSampleResponse>, Status> {
        let proto::ArchiveSampleRequest { public_id } = request.into_inner();
        let public_id = parse!(public_id)?;

        let (cipher, indexes) = (self.state.cipher.as_ref(), self.state.indexes.as_ref());
        match features::samples::archive(&self.state.database, cipher, indexes, public_id).await {
            Ok(ArchiveOutcome::Archived(sample)) => {
                let sample = Some(sample_message(sample));
                Ok(Response::new(proto::ArchiveSampleResponse { sample }))
            },
            Ok(ArchiveOutcome::NotFound) => Err(SampleRefusal::NotFound.into()),
            Ok(ArchiveOutcome::AlreadyArchived) => Err(SampleRefusal::ArchivedAlready.into()),
            Err(error) => Err(failure_status(&error)),
        }
    }

    type WatchSampleStream = BoxStream<proto::WatchSampleResponse>;

    async fn watch_sample(
        &self,
        request: Request<proto::WatchSampleRequest>,
    ) -> Result<Response<Self::WatchSampleStream>, Status> {
        let proto::WatchSampleRequest { public_id } = request.into_inner();
        let public_id = parse!(public_id)?;

        let (database, hub) = (&self.state.database, &self.state.sample_watch);
        match features::samples::watch(database, hub, public_id).await {
            Ok(Opened::Watching { first, watcher }) => {
                let message = |archived_at: Option<OffsetDateTime>| proto::WatchSampleResponse {
                    archived_at: archived_at.map(timestamp),
                };
                Ok(Response::new(grpc::watched(first, watcher, message)))
            },
            Ok(Opened::NotFound) => Err(SampleRefusal::NotFound.into()),
            Ok(Opened::Refused(refused)) => Err(grpc::refused_status(refused)),
            Err(error) => Err(grpc::database_status(&error)),
        }
    }
}

/// What a create request holds once parsed: the sample's values, its secret and its note, if any.
type Parsed = (NewSample, NonEmptyText, Option<NonEmptyText>);

/// Each field in the order of the message, so a request with more than one wrong names the first.
fn parse_request(request: proto::CreateSampleRequest) -> Result<Parsed, Status> {
    // Each field by name, so that one added to the message fails to compile here until it's parsed.
    let proto::CreateSampleRequest {
        non_empty_text,
        non_empty_bytea,
        positive_smallint,
        positive_integer,
        positive_bigint,
        non_negative_smallint,
        non_negative_integer,
        non_negative_bigint,
        tautology,
        uuidv7,
        secret,
        note,
    } = request;

    let sample = NewSample {
        non_empty_text: parse!(non_empty_text)?,
        non_empty_bytea: parse!(non_empty_bytea)?,
        positive_smallint: parse!(positive_smallint)?,
        positive_integer: parse!(positive_integer)?,
        positive_bigint: parse!(positive_bigint)?,
        non_negative_smallint: parse!(non_negative_smallint)?,
        non_negative_integer: parse!(non_negative_integer)?,
        non_negative_bigint: parse!(non_negative_bigint)?,
        tautology: parse!(tautology)?,
        uuidv7: parse!(uuidv7)?,
    };
    Ok((sample, parse!(secret)?, parse!(note)?))
}

/// As Postgres prints it, hyphenated and in lowercase, whatever form the client sent.
fn uuid_text(uuid: Uuidv7) -> String {
    uuid.hyphenated().to_string()
}

/// A row's time, in whole microseconds, as seconds and nanoseconds since 1970.
fn timestamp(at: OffsetDateTime) -> prost_types::Timestamp {
    #[expect(clippy::expect_used, reason = "a second has fewer nanoseconds than an i32 holds")]
    let nanoseconds = i32::try_from(at.nanosecond()).expect("below 10^9");
    prost_types::Timestamp { seconds: at.unix_timestamp(), nanos: nanoseconds }
}

fn sample_message(sample: Sample) -> proto::Sample {
    // Each field by name, so that one added to `Sample` fails to compile here until it's sent.
    let Sample {
        public_id,
        created_at,
        archived_at,
        secret,
        note,
        values:
            NewSample {
                non_empty_text,
                non_empty_bytea,
                positive_smallint,
                positive_integer,
                positive_bigint,
                non_negative_smallint,
                non_negative_integer,
                non_negative_bigint,
                tautology,
                uuidv7,
            },
    } = sample;

    proto::Sample {
        public_id: uuid_text(public_id),
        non_empty_text: non_empty_text.into_string(),
        non_empty_bytea: non_empty_bytea.into_vec(),
        positive_smallint: (*positive_smallint).into(),
        positive_integer: *positive_integer,
        positive_bigint: *positive_bigint,
        non_negative_smallint: (*non_negative_smallint).into(),
        non_negative_integer: *non_negative_integer,
        non_negative_bigint: *non_negative_bigint,
        tautology: *tautology,
        uuidv7: uuid_text(uuidv7),
        created_at: Some(timestamp(created_at)),
        archived_at: archived_at.map(timestamp),
        secret: secret.into_string(),
        note: note.map(NonEmptyText::into_string),
    }
}

fn page_response(page: Page<Sample>) -> proto::ListSamplesResponse {
    let next_after = page.more_after().map(|last| uuid_text(last.public_id));
    proto::ListSamplesResponse {
        samples: page.into_rows().into_iter().map(sample_message).collect(),
        next_after,
    }
}

#[cfg(test)]
mod tests {
    use seal::Open;
    use std::cell::Cell;

    use proptest::{
        collection::vec,
        prelude::*,
        test_runner::{Config, TestRunner},
    };
    use tokio::runtime::Runtime;
    use tokio_postgres::{Client, Row, error::SqlState};
    use tonic::{Code, Response, transport::Channel};

    use crate::{
        proto::{
            self, ArchiveSampleRequest, CreateSampleRequest, GetSampleRequest, ListSamplesRequest,
            WatchSampleRequest, WatchSampleResponse, samples_service_client::SamplesServiceClient,
        },
        testing::{IDLE_MAX, STREAMS_MAX, Served},
    };

    /// A version 7 uuid of RFC 9562's variant, the one the rule takes.
    const V7: &str = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";

    /// What the secret of [`taken`]'s sample is. A test that makes more than one sample gives each
    /// its own, as the column's unique index refuses a second sample with the first's.
    const SECRET: &str = "123.456.789-09";

    /// What the note of [`taken`]'s sample is.
    const NOTE: &str = "a note on the sample";

    /// A version 7 uuid of RFC 9562's variant, in the one form that Postgres prints.
    fn is_printed_v7(text: &str) -> bool {
        uuid::Uuid::try_parse(text).is_ok_and(|uuid| {
            database::types::Uuidv7::try_from(uuid).is_ok() && uuid.hyphenated().to_string() == text
        })
    }

    /// What the rules take, each at its edge where it has one: the least and the most of each
    /// integer, one byte that is a NUL, and one character, and a note.
    fn taken() -> CreateSampleRequest {
        CreateSampleRequest {
            non_empty_text: "a".to_owned(),
            non_empty_bytea: vec![0],
            positive_smallint: 32767,
            positive_integer: i32::MAX,
            positive_bigint: 1,
            non_negative_smallint: 0,
            non_negative_integer: 0,
            non_negative_bigint: i64::MAX,
            tautology: true,
            uuidv7: V7.to_owned(),
            secret: SECRET.to_owned(),
            note: Some(NOTE.to_owned()),
        }
    }

    /// [`taken`], with `text` for its text, and a secret of that text's own.
    fn with_text(text: &str) -> CreateSampleRequest {
        CreateSampleRequest {
            non_empty_text: text.to_owned(),
            secret: format!("the secret of {text}"),
            ..taken()
        }
    }

    /// The rows of `samples`, in the order they were stored, each as its public id, the text of
    /// its columns' base types, each time in microseconds since 1970, and its secret and its note,
    /// where it has one, opened under the testing keys, which the servers have, through a client
    /// that looks at the database from outside the server.
    async fn stored(client: &Client) -> Result<Vec<proto::Sample>, tokio_postgres::Error> {
        let select = "SELECT public_id::text, non_empty_text::text, non_empty_bytea::bytea,
                             positive_smallint::smallint, positive_integer::integer,
                             positive_bigint::bigint, non_negative_smallint::smallint,
                             non_negative_integer::integer, non_negative_bigint::bigint,
                             tautology::boolean,
                             uuidv7::text, (extract(epoch FROM created_at) * 1000000)::bigint,
                             (extract(epoch FROM archived_at) * 1000000)::bigint,
                             secret::bytea, note::bytea
                      FROM samples ORDER BY id";
        let rows = client.query(select, &[]).await?;
        rows.iter()
            .map(|row| {
                use database::queries::samples::{NoteClass, SecretClass};

                let (secret, note): (Vec<u8>, Option<Vec<u8>>) =
                    (row.try_get(13)?, row.try_get(14)?);
                let sealed = (secret.as_slice(), note.as_deref());
                let cipher = seal::testing::cipher();
                let opened = cipher.open::<(SecretClass, NoteClass), _, _>(&sealed);
                let (secret, note) = opened.unwrap();
                sample(row, secret, note)
            })
            .collect()
    }

    /// A row of the columns that [`stored`] and [`STORE_TAKES`] select, as the message, with the
    /// secret and the note that the one opened, or the other read as text.
    fn sample(
        row: &Row,
        secret: String,
        note: Option<String>,
    ) -> Result<proto::Sample, tokio_postgres::Error> {
        Ok(proto::Sample {
            public_id: row.try_get(0)?,
            non_empty_text: row.try_get(1)?,
            non_empty_bytea: row.try_get(2)?,
            positive_smallint: row.try_get::<_, i16>(3)?.into(),
            positive_integer: row.try_get(4)?,
            positive_bigint: row.try_get(5)?,
            non_negative_smallint: row.try_get::<_, i16>(6)?.into(),
            non_negative_integer: row.try_get(7)?,
            non_negative_bigint: row.try_get(8)?,
            tautology: row.try_get(9)?,
            uuidv7: row.try_get(10)?,
            created_at: row.try_get::<_, Option<i64>>(11)?.map(timestamp),
            archived_at: row.try_get::<_, Option<i64>>(12)?.map(timestamp),
            secret,
            note,
        })
    }

    /// A time on the wire, of microseconds since 1970, what a `timestamptz` holds.
    fn timestamp(microseconds: i64) -> prost_types::Timestamp {
        let nanoseconds = i32::try_from(microseconds.rem_euclid(1_000_000) * 1_000).unwrap();
        prost_types::Timestamp { seconds: microseconds.div_euclid(1_000_000), nanos: nanoseconds }
    }

    /// The sample of a response that holds one, which the server always sets.
    trait IntoSample {
        fn into_sample(self) -> proto::Sample;
    }

    impl IntoSample for Response<proto::CreateSampleResponse> {
        fn into_sample(self) -> proto::Sample {
            self.into_inner().sample.unwrap()
        }
    }

    impl IntoSample for Response<proto::GetSampleResponse> {
        fn into_sample(self) -> proto::Sample {
            self.into_inner().sample.unwrap()
        }
    }

    impl IntoSample for Response<proto::ArchiveSampleResponse> {
        fn into_sample(self) -> proto::Sample {
            self.into_inner().sample.unwrap()
        }
    }

    async fn client(
        served: &Served,
    ) -> Result<SamplesServiceClient<Channel>, tonic::transport::Error> {
        SamplesServiceClient::connect(served.grpc_url.clone()).await
    }

    #[tokio::test]
    async fn creates_a_sample_and_gives_it_back_as_stored() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();

        let sample = client.create_sample(taken()).await.unwrap().into_sample();

        // The public id is the row's, a version 7 that the server made, as Postgres prints it, and
        // the time is the row's too.
        let stored = stored(&served.look().await.unwrap()).await.unwrap();
        let [row] = stored.as_slice() else { panic!("{stored:?}") };
        assert!(is_printed_v7(&row.public_id), "{row:?}");
        assert!(row.created_at.is_some(), "{row:?}");
        let expected = proto::Sample {
            public_id: row.public_id.clone(),
            non_empty_text: "a".to_owned(),
            non_empty_bytea: vec![0],
            positive_smallint: 32767,
            positive_integer: i32::MAX,
            positive_bigint: 1,
            non_negative_smallint: 0,
            non_negative_integer: 0,
            non_negative_bigint: i64::MAX,
            tautology: true,
            uuidv7: V7.to_owned(),
            created_at: row.created_at,
            archived_at: None,
            secret: SECRET.to_owned(),
            note: Some(NOTE.to_owned()),
        };
        assert_eq!(sample, expected);
        assert_eq!(stored, [expected]);
    }

    /// A sample with no note gives none back, to each read, and its row holds `NULL`, and no
    /// ciphertext, as a client of the database reads it from outside the service.
    #[tokio::test]
    async fn a_sample_with_no_note_gives_none_back_and_stores_null() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();

        let request = CreateSampleRequest { note: None, ..taken() };
        let created = client.create_sample(request).await.unwrap().into_sample();
        let got = client.get_sample(get(&created.public_id)).await.unwrap().into_sample();

        assert_eq!((created.note.as_ref(), got.note.as_ref()), (None, None));
        let look = served.look().await.unwrap();
        let row = look.query_one("SELECT note IS NULL FROM samples", &[]).await.unwrap();
        assert!(row.get::<_, bool>(0));
        assert_eq!(stored(&look).await.unwrap(), [got]);
    }

    /// The secret reads back as it was written, and the row, as a client of the database reads it
    /// from outside the service, holds it sealed and never as text.
    #[tokio::test]
    async fn stores_the_secret_sealed_and_gives_it_back_opened() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();

        let created = client.create_sample(taken()).await.unwrap().into_sample();
        let got = client.get_sample(get(&created.public_id)).await.unwrap().into_sample();

        assert_eq!((created.secret.as_str(), got.secret.as_str()), (SECRET, SECRET));
        assert_eq!((created.note.as_deref(), got.note.as_deref()), (Some(NOTE), Some(NOTE)));
        let look = served.look().await.unwrap();
        let select = "SELECT secret::bytea, note::bytea, to_jsonb(samples)::text FROM samples";
        let row = look.query_one(select, &[]).await.unwrap();
        let (sealed, note, row): (Vec<u8>, Vec<u8>, String) = (row.get(0), row.get(1), row.get(2));
        for (sealed, plaintext) in [(sealed, SECRET.as_bytes()), (note, NOTE.as_bytes())] {
            let window = sealed.windows(plaintext.len()).any(|window| window == plaintext);
            assert!(!window, "{sealed:?}");
            assert_eq!(sealed.len(), seal::OVERHEAD_BYTES + plaintext.len());
        }
        assert!(!row.contains(SECRET) && !row.contains(NOTE), "{row}");
    }

    /// Each sample is a row of its own, and its response names that row's public id and no other's.
    #[tokio::test]
    async fn gives_each_sample_the_public_id_of_its_own_row() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();

        let first = client.create_sample(taken()).await.unwrap().into_sample();
        let second = client.create_sample(with_text("b")).await.unwrap().into_sample();

        assert_ne!(first.public_id, second.public_id);
        assert_eq!(stored(&served.look().await.unwrap()).await.unwrap(), [first, second]);
    }

    /// A uuid in capitals and braces, which both the uuid crate and Postgres read, comes back in
    /// the one form that Postgres prints.
    #[tokio::test]
    async fn gives_a_uuid_back_hyphenated_in_lowercase() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();
        let braced = format!("{{{}}}", V7.to_uppercase());

        let request = CreateSampleRequest { uuidv7: braced, ..taken() };
        let sample = client.create_sample(request).await.unwrap().into_sample();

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
            (|request| request.non_empty_text = String::new(), "non_empty_text is empty"),
            (
                |request| request.non_empty_text = "a\0b".to_owned(),
                "non_empty_text holds a NUL character",
            ),
            (|request| request.non_empty_bytea = Vec::new(), "non_empty_bytea is empty"),
            (|request| request.positive_smallint = 0, "positive_smallint is not positive"),
            (|request| request.positive_smallint = -1, "positive_smallint is not positive"),
            (
                |request| request.positive_smallint = 32768,
                "positive_smallint is out of a smallint's range",
            ),
            (
                |request| request.positive_smallint = -32769,
                "positive_smallint is out of a smallint's range",
            ),
            (|request| request.positive_integer = 0, "positive_integer is not positive"),
            (|request| request.positive_integer = i32::MIN, "positive_integer is not positive"),
            (|request| request.positive_bigint = 0, "positive_bigint is not positive"),
            (|request| request.positive_bigint = i64::MIN, "positive_bigint is not positive"),
            (|request| request.non_negative_smallint = -1, "non_negative_smallint is negative"),
            (
                |request| request.non_negative_smallint = 32768,
                "non_negative_smallint is out of a smallint's range",
            ),
            (|request| request.non_negative_integer = -1, "non_negative_integer is negative"),
            (|request| request.non_negative_bigint = -1, "non_negative_bigint is negative"),
            (|request| request.tautology = false, "tautology is not true"),
            (|request| request.secret = String::new(), "secret is empty"),
            (|request| request.secret = "a\0b".to_owned(), "secret holds a NUL character"),
            (|request| request.note = Some(String::new()), "note is empty"),
            (|request| request.note = Some("a\0b".to_owned()), "note holds a NUL character"),
            (|request| request.uuidv7 = String::new(), "uuidv7 is not a uuid"),
            (
                |request| request.uuidv7 = "0190a1b2-c3d4-7e5f-8a6b".to_owned(),
                "uuidv7 is not a uuid",
            ),
            (
                |request| request.uuidv7 = "0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b".to_owned(),
                "uuidv7 is not a version 7 uuid",
            ),
            // Version 7's bits, of Microsoft's variant, where Postgres has no version at all.
            (
                |request| request.uuidv7 = "0190a1b2-c3d4-7e5f-ca6b-7c8d9e0f1a2b".to_owned(),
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

        let request = CreateSampleRequest { positive_integer: 0, tautology: false, ..taken() };
        let status = client.create_sample(request).await.unwrap_err();

        assert_eq!(
            (status.code(), status.message()),
            (Code::InvalidArgument, "positive_integer is not positive")
        );
    }

    /// Each a request and a few statements, so a couple of hundred cost well under a second.
    const CASES: u32 = 256;

    /// The values of a request, each cast from the type the wire sends it as, through the base type
    /// to the domain, and back to the base type, as [`sample`] reads it. The secret and the note
    /// are stored sealed and not in their domain, so the cast of each is of the rule that it is
    /// parsed by, `non_empty_text`'s, which a note that is absent, as `NULL`, passes. The public id
    /// and the times are the server's to make, so they're empty here, and a case compares them with
    /// the row's.
    const STORE_TAKES: &str = "SELECT ''::text, $1::text::non_empty_text::text,
                                      $2::bytea::non_empty_bytea::bytea,
                                      $3::integer::smallint::positive_smallint::smallint,
                                      $4::integer::positive_integer::integer,
                                      $5::bigint::positive_bigint::bigint,
                                      $6::integer::smallint::non_negative_smallint::smallint,
                                      $7::integer::non_negative_integer::integer,
                                      $8::bigint::non_negative_bigint::bigint,
                                      $9::boolean::tautology::boolean,
                                      $10::text::uuid::uuidv7::text,
                                      NULL::bigint, NULL::bigint,
                                      $11::text::non_empty_text::text,
                                      $12::text::non_empty_text::text";

    /// What Postgres makes of `request`'s values with no Rust type in the way: the row it would
    /// store, or `None` for a refusal that a rule or a base type is about. Any other error says
    /// nothing of the rules, so it fails the case.
    async fn store_takes(
        client: &Client,
        request: &CreateSampleRequest,
    ) -> Result<Option<proto::Sample>, tokio_postgres::Error> {
        let row = client
            .query_one(
                STORE_TAKES,
                &[
                    &request.non_empty_text,
                    &request.non_empty_bytea,
                    &request.positive_smallint,
                    &request.positive_integer,
                    &request.positive_bigint,
                    &request.non_negative_smallint,
                    &request.non_negative_integer,
                    &request.non_negative_bigint,
                    &request.tautology,
                    &request.uuidv7,
                    &request.secret,
                    &request.note,
                ],
            )
            .await;
        match row {
            Ok(row) => sample(&row, row.try_get(13)?, row.try_get(14)?).map(Some),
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

    /// Mostly what a rule takes, so that about one request in eleven has every field taken, and the
    /// rest one or more fields that a rule refuses, at its edges.
    fn text() -> impl Strategy<Value = String> {
        let character =
            any::<char>().prop_filter("a NUL is a case of its own", |character| *character != '\0');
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
        let (smallint_min, smallint_max) = (i32::from(i16::MIN), i32::from(i16::MAX));
        prop_oneof![
            8 => least..=smallint_max,
            1 => prop_oneof![
                Just(least - 1),
                Just(smallint_max + 1),
                Just(smallint_min - 1),
                Just(smallint_min),
            ],
            1 => any::<i32>(),
        ]
    }

    fn integer(least: i32) -> impl Strategy<Value = i32> {
        prop_oneof![8 => least..=i32::MAX, 1 => Just(least - 1), 1 => i32::MIN..least]
    }

    fn bigint(least: i64) -> impl Strategy<Value = i64> {
        prop_oneof![8 => least..=i64::MAX, 1 => Just(least - 1), 1 => i64::MIN..least]
    }

    fn tautology() -> impl Strategy<Value = bool> {
        prop_oneof![9 => Just(true), 1 => Just(false)]
    }

    /// Any version 7 uuid of RFC 9562's variant: random bytes, with the version's four bits and the
    /// variant's two set.
    fn v7() -> impl Strategy<Value = uuid::Uuid> {
        any::<[u8; 16]>().prop_map(|mut bytes| {
            bytes[6] = (bytes[6] & 0x0f) | 0x70;
            bytes[8] = (bytes[8] & 0x3f) | 0x80;
            uuid::Uuid::from_bytes(bytes)
        })
    }

    /// Mostly a version 7 uuid, in a form that both the uuid crate and Postgres read: hyphenated,
    /// plain, braced, or in capitals. The rest any uuid, which is mostly of another version or
    /// variant, and text that is no uuid.
    fn uuid() -> impl Strategy<Value = String> {
        let v7 = (v7(), form()).prop_map(|(uuid, form)| form.of(uuid));
        prop_oneof![
            8 => v7,
            1 => any::<u128>().prop_map(|bits| uuid::Uuid::from_u128(bits).to_string()),
            1 => prop_oneof![Just(String::new()), Just("not a uuid".to_owned())],
        ]
    }

    /// Absent some of the time, and otherwise text as [`text`] makes it.
    fn note() -> impl Strategy<Value = Option<String>> {
        prop_oneof![1 => Just(None), 3 => text().prop_map(Some)]
    }

    fn request() -> impl Strategy<Value = CreateSampleRequest> {
        let first = (text(), bytes(), smallint(1), integer(1), bigint(1));
        let second = (smallint(0), integer(0), bigint(0), tautology(), uuid(), text(), note());
        (first, second).prop_map(|(first, second)| CreateSampleRequest {
            non_empty_text: first.0,
            non_empty_bytea: first.1,
            positive_smallint: first.2,
            positive_integer: first.3,
            positive_bigint: first.4,
            non_negative_smallint: second.0,
            non_negative_integer: second.1,
            non_negative_bigint: second.2,
            tautology: second.3,
            uuidv7: second.4,
            secret: second.5,
            note: second.6,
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

        // No file of failures, as the source is read-only in the sandbox. A failure prints its
        // case.
        let config = Config { cases: CASES, failure_persistence: None, ..Config::default() };
        let mut runner = TestRunner::new(config);
        let (created, refused) = (Cell::new(0_u32), Cell::new(0_u32));
        let cases = Cell::new(0_u32);
        runner
            .run(&request(), |mut request| {
                // A case's own, where the secret has text, as the column's unique index would
                // refuse one that an earlier case stored. Last, so that what follows a `#` is the
                // case's number, which no other case has. One with none, which the rule refuses,
                // stays as it was.
                cases.set(cases.get() + 1);
                if !request.secret.is_empty() {
                    request.secret = format!("{} #{}", request.secret, cases.get());
                }
                let fail = |error: &dyn std::error::Error| TestCaseError::fail(error.to_string());
                let expected = runtime.block_on(store_takes(&look, &request));
                let expected = expected.map_err(|error| fail(&error))?;
                let before = runtime.block_on(stored(&look)).map_err(|error| fail(&error))?;

                // A clone shares the channel, and the runner's closure can't hold the client
                // mutably.
                let response = runtime.block_on(client.clone().create_sample(request));

                let after = runtime.block_on(stored(&look)).map_err(|error| fail(&error))?;
                match (expected, response) {
                    (Some(expected), Ok(response)) => {
                        created.set(created.get() + 1);
                        let response = response.into_sample();
                        prop_assert_eq!(after.len(), before.len() + 1);
                        prop_assert_eq!(after.last(), Some(&response));
                        prop_assert!(is_printed_v7(&response.public_id), "{:?}", response);
                        prop_assert!(response.created_at.is_some(), "{:?}", response);
                        let values = proto::Sample {
                            public_id: String::new(),
                            created_at: None,
                            ..response
                        };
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
        assert!(created > 0, "{created} created, {refused} refused");
        assert!(refused > 0, "{created} created, {refused} refused");
    }

    fn get(public_id: &str) -> GetSampleRequest {
        GetSampleRequest { public_id: public_id.to_owned() }
    }

    fn archive(public_id: &str) -> ArchiveSampleRequest {
        ArchiveSampleRequest { public_id: public_id.to_owned() }
    }

    fn code_and_message<T: std::fmt::Debug>(result: Result<T, tonic::Status>) -> (Code, String) {
        let status = result.unwrap_err();
        (status.code(), status.message().to_owned())
    }

    /// Create, get, list and archive once each, over loopback, each as the database holds it after,
    /// and then an archive again, which is refused and leaves the row as it was.
    #[tokio::test]
    async fn creates_gets_lists_and_archives_a_sample_once() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();
        let look = served.look().await.unwrap();

        let created = client.create_sample(taken()).await.unwrap().into_sample();
        assert_eq!(stored(&look).await.unwrap(), std::slice::from_ref(&created));
        assert_eq!(created.archived_at, None);

        let got = client.get_sample(get(&created.public_id)).await.unwrap().into_sample();
        assert_eq!(got, created);
        let listed = client.list_samples(ListSamplesRequest::default()).await.unwrap().into_inner();
        let expected =
            proto::ListSamplesResponse { samples: vec![created.clone()], next_after: None };
        assert_eq!(listed, expected);

        let archived =
            client.archive_sample(archive(&created.public_id)).await.unwrap().into_sample();
        assert_eq!(proto::Sample { archived_at: None, ..archived.clone() }, created);
        assert!(archived.archived_at.is_some(), "{archived:?}");
        assert_eq!(stored(&look).await.unwrap(), std::slice::from_ref(&archived));

        let again = client.archive_sample(archive(&created.public_id)).await;
        let refusal = (Code::FailedPrecondition, "the sample is archived already".to_owned());
        assert_eq!(code_and_message(again), refusal);
        assert_eq!(stored(&look).await.unwrap(), std::slice::from_ref(&archived));
        let got = client.get_sample(get(&created.public_id)).await.unwrap().into_sample();
        assert_eq!(got, archived);
    }

    /// A public id of no sample is `NOT_FOUND`, to a read and to an archive, which writes nothing.
    #[tokio::test]
    async fn a_public_id_of_no_sample_is_not_found() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();

        let not_found = (Code::NotFound, "no sample has that public_id".to_owned());
        assert_eq!(code_and_message(client.get_sample(get(V7)).await), not_found);
        assert_eq!(code_and_message(client.archive_sample(archive(V7)).await), not_found);
        assert_eq!(stored(&served.look().await.unwrap()).await.unwrap(), []);
    }

    fn watch(public_id: &str) -> WatchSampleRequest {
        WatchSampleRequest { public_id: public_id.to_owned() }
    }

    /// A watch's next message, which comes well within a test's wait.
    async fn next_message(
        watch: &mut tonic::Streaming<WatchSampleResponse>,
    ) -> Result<Option<WatchSampleResponse>, tonic::Status> {
        tokio::time::timeout(std::time::Duration::from_secs(10), watch.message()).await.unwrap()
    }

    /// A watch of a sample sends it as it opens, not archived, then its archive as it commits, at
    /// the time that the archive gave back, and ends there, with `OK`. A watch of the archived
    /// sample sends the time at once, and ends.
    #[tokio::test]
    async fn a_watch_of_a_sample_sends_it_then_its_archive_and_ends() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();
        let created = client.create_sample(taken()).await.unwrap().into_sample();

        let mut watching = client.watch_sample(watch(&created.public_id)).await.unwrap();
        let watching = watching.get_mut();
        let first = next_message(watching).await.unwrap();
        assert_eq!(first, Some(WatchSampleResponse { archived_at: None }));
        let archived =
            client.archive_sample(archive(&created.public_id)).await.unwrap().into_sample();
        assert!(archived.archived_at.is_some(), "{archived:?}");
        let last = next_message(watching).await.unwrap();
        assert_eq!(last, Some(WatchSampleResponse { archived_at: archived.archived_at }));
        assert_eq!(next_message(watching).await.unwrap(), None);

        let mut again = client.watch_sample(watch(&created.public_id)).await.unwrap();
        let again = again.get_mut();
        let only = next_message(again).await.unwrap();
        assert_eq!(only, Some(WatchSampleResponse { archived_at: archived.archived_at }));
        assert_eq!(next_message(again).await.unwrap(), None);
    }

    /// A watch of a sample that is deleted before its archive, as an operator deletes it, ends
    /// `NOT_FOUND`, as it notifies, and not at the idle limit.
    #[tokio::test]
    async fn a_watch_of_a_sample_deleted_before_its_archive_ends_not_found() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();
        let created = client.create_sample(taken()).await.unwrap().into_sample();
        let mut watching = client.watch_sample(watch(&created.public_id)).await.unwrap();
        let watching = watching.get_mut();
        let first = next_message(watching).await.unwrap();
        assert_eq!(first, Some(WatchSampleResponse { archived_at: None }));

        let delete = "DELETE FROM samples WHERE public_id = $1::text::uuid";
        let look = served.look().await.unwrap();
        let deleted = tokio::time::Instant::now();
        assert_eq!(look.execute(delete, &[&created.public_id]).await.unwrap(), 1);
        let gone = (Code::NotFound, "what the watch watched is gone".to_owned());
        assert_eq!(code_and_message(next_message(watching).await), gone);
        assert!(deleted.elapsed() < IDLE_MAX / 2, "{:?}", deleted.elapsed());
    }

    /// A watch of a public id of no sample is `NOT_FOUND`, and one of a public id that breaks its
    /// rule is refused before the feature, naming it.
    #[tokio::test]
    async fn a_watch_of_no_sample_is_not_found_and_of_no_public_id_refused() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();

        let not_found = (Code::NotFound, "no sample has that public_id".to_owned());
        assert_eq!(code_and_message(client.watch_sample(watch(V7)).await), not_found);
        let v4 = "0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b";
        let refused = (Code::InvalidArgument, "public_id is not a version 7 uuid".to_owned());
        assert_eq!(code_and_message(client.watch_sample(watch(v4)).await), refused);
    }

    /// Past the most watches that the server holds open, another is `RESOURCE_EXHAUSTED`, which
    /// says so, until one ends, as its client goes.
    #[tokio::test]
    async fn a_watch_past_the_most_is_refused_as_resource_exhausted_until_one_ends() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();
        let created = client.create_sample(taken()).await.unwrap().into_sample();
        let mut open = Vec::new();
        for _ in 0..STREAMS_MAX.get() {
            let mut watching = client.watch_sample(watch(&created.public_id)).await.unwrap();
            assert!(next_message(watching.get_mut()).await.unwrap().is_some());
            open.push(watching);
        }

        let full =
            (Code::ResourceExhausted, "the server holds as many watches as it can".to_owned());
        assert_eq!(code_and_message(client.watch_sample(watch(&created.public_id)).await), full);
        drop(open.pop());
        // The server sees the stream reset a little after the client drops it.
        let reopened = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if let Ok(watching) = client.watch_sample(watch(&created.public_id)).await {
                    return watching;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        });
        let mut reopened = reopened.await.unwrap();
        assert!(next_message(reopened.get_mut()).await.unwrap().is_some());
    }

    /// A watch that goes its idle limit without a change ends `UNAVAILABLE`, which tells the client
    /// to open it again, and not before the limit.
    #[tokio::test]
    async fn a_watch_that_goes_idle_ends_unavailable() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();
        let created = client.create_sample(taken()).await.unwrap().into_sample();

        let mut watching = client.watch_sample(watch(&created.public_id)).await.unwrap();
        let watching = watching.get_mut();
        assert!(next_message(watching).await.unwrap().is_some());
        let opened = tokio::time::Instant::now();
        let idle = (
            Code::Unavailable,
            "the watch went too long without a change: open it again".to_owned(),
        );
        assert_eq!(code_and_message(next_message(watching).await), idle);
        assert!(opened.elapsed() >= IDLE_MAX * 9 / 10, "{:?}", opened.elapsed());
    }

    /// A secret that another sample has, in another case, is `ALREADY_EXISTS`, which writes
    /// nothing.
    #[tokio::test]
    async fn a_secret_that_another_sample_has_already_exists() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();
        let look = served.look().await.unwrap();
        let request = CreateSampleRequest { secret: "São Paulo".to_owned(), ..taken() };
        let first = client.create_sample(request).await.unwrap().into_sample();

        let request = CreateSampleRequest { secret: "SÃO PAULO".to_owned(), ..with_text("b") };
        let refusal = (Code::AlreadyExists, "another sample has that secret".to_owned());
        assert_eq!(code_and_message(client.create_sample(request).await), refusal);
        assert_eq!(stored(&look).await.unwrap(), [first]);
    }

    /// A page that has more names where the next starts, and that one starts there. 100 is the most
    /// a page takes, and 0 is that most.
    #[tokio::test]
    async fn lists_in_pages_that_each_start_where_the_last_left_off() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();
        let mut created = Vec::new();
        for text in ["a", "b", "c"] {
            created.push(client.create_sample(with_text(text)).await.unwrap().into_sample());
        }
        created.sort_by(|left, right| left.public_id.cmp(&right.public_id));

        let first = ListSamplesRequest { page_size: 2, after: None };
        let first = client.list_samples(first).await.unwrap().into_inner();
        assert_eq!(first.samples, created[..2]);
        assert_eq!(first.next_after.as_ref(), Some(&created[1].public_id));
        let second = ListSamplesRequest { page_size: 2, after: first.next_after };
        let second = client.list_samples(second).await.unwrap().into_inner();
        let last = proto::ListSamplesResponse { samples: created[2..].to_vec(), next_after: None };
        assert_eq!(second, last);

        for page_size in [0, 100] {
            let all = ListSamplesRequest { page_size, after: None };
            let all = client.list_samples(all).await.unwrap().into_inner();
            let expected =
                proto::ListSamplesResponse { samples: created.clone(), next_after: None };
            assert_eq!(all, expected, "{page_size}");
        }
    }

    /// Each field of a read or an archive broken on its own, refused before the feature with a
    /// message that names it, so nothing is written. Create's fields have a test of their own.
    #[tokio::test]
    async fn refuses_each_public_id_and_page_field_that_breaks_its_rule() {
        let served = Served::start().await.unwrap();
        let mut client = client(&served).await.unwrap();
        let v4 = "0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b";

        let refusals = [
            (code_and_message(client.get_sample(get("nope")).await), "public_id is not a uuid"),
            (
                code_and_message(client.get_sample(get(v4)).await),
                "public_id is not a version 7 uuid",
            ),
            (
                code_and_message(client.archive_sample(archive(v4)).await),
                "public_id is not a version 7 uuid",
            ),
            (
                code_and_message(
                    client.list_samples(ListSamplesRequest { page_size: 101, after: None }).await,
                ),
                "page_size is more than 100",
            ),
            (
                code_and_message(
                    client
                        .list_samples(ListSamplesRequest {
                            page_size: 1,
                            after: Some(v4.to_owned()),
                        })
                        .await,
                ),
                "after is not a version 7 uuid",
            ),
        ];

        for (refused, expected) in refusals {
            assert_eq!(refused, (Code::InvalidArgument, expected.to_owned()));
        }
        assert_eq!(stored(&served.look().await.unwrap()).await.unwrap(), []);
    }

    /// The samples that the round trip of a public id starts from.
    const SAMPLES: usize = 3;

    /// Why Postgres refuses text as a public id.
    #[derive(Debug, Clone, Copy)]
    enum Refusal {
        NoUuid,
        NotV7,
    }

    impl Refusal {
        /// What the server says for it.
        const fn message(self) -> &'static str {
            match self {
                Self::NoUuid => "public_id is not a uuid",
                Self::NotV7 => "public_id is not a version 7 uuid",
            }
        }
    }

    /// What Postgres makes of `text` as a public id, with no Rust type in the way: the text it
    /// prints for it, or why it refuses it. Any other error fails the case.
    async fn store_reads(
        client: &Client,
        text: &str,
    ) -> Result<Result<String, Refusal>, tokio_postgres::Error> {
        match client.query_one("SELECT $1::text::uuid::uuidv7::text", &[&text]).await {
            Ok(row) => Ok(Ok(row.try_get(0)?)),
            Err(error) => match error.code() {
                Some(&SqlState::INVALID_TEXT_REPRESENTATION) => Ok(Err(Refusal::NoUuid)),
                Some(&SqlState::CHECK_VIOLATION) => Ok(Err(Refusal::NotV7)),
                _ => Err(error),
            },
        }
    }

    /// The forms of a uuid that both the uuid crate and Postgres read. Not `urn:uuid:`, which the
    /// crate reads and Postgres doesn't.
    #[derive(Debug, Clone, Copy)]
    enum Form {
        Hyphenated,
        Simple,
        Braced,
        Capitals,
    }

    impl Form {
        fn of(self, uuid: uuid::Uuid) -> String {
            match self {
                Self::Hyphenated => uuid.hyphenated().to_string(),
                Self::Simple => uuid.simple().to_string(),
                Self::Braced => uuid.braced().to_string(),
                Self::Capitals => uuid.hyphenated().to_string().to_uppercase(),
            }
        }
    }

    fn form() -> impl Strategy<Value = Form> {
        prop_oneof![
            Just(Form::Hyphenated),
            Just(Form::Simple),
            Just(Form::Braced),
            Just(Form::Capitals)
        ]
    }

    /// What a case of the round trip sends.
    #[derive(Debug, Clone)]
    enum Sent {
        /// The public id of a sample made before, as the index of the sample.
        Created(usize, Form),
        /// Any uuid, which is mostly of another version or variant, and a version 7 of none of
        /// the samples some of the time.
        Any(uuid::Uuid, Form),
        /// Text that is no uuid.
        NoUuid(&'static str),
    }

    fn sent() -> impl Strategy<Value = Sent> {
        prop_oneof![
            4 => (0..SAMPLES, form()).prop_map(|(sample, form)| Sent::Created(sample, form)),
            2 => (v7(), form()).prop_map(|(uuid, form)| Sent::Any(uuid, form)),
            2 => (any::<u128>(), form())
                .prop_map(|(bits, form)| Sent::Any(uuid::Uuid::from_u128(bits), form)),
            1 => prop_oneof![
                Just(Sent::NoUuid("")),
                Just(Sent::NoUuid("nope")),
                Just(Sent::NoUuid("0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2")),
            ],
        ]
    }

    /// The round trip of a public id: what `CreateSample` gave, sent back in each [`Form`], finds
    /// that sample, which comes back with the same public id. Postgres is what each case is held
    /// to: the server refuses the text exactly when Postgres does, for the same reason, and
    /// otherwise finds the sample whose public id Postgres prints for it, or none.
    #[test]
    fn get_sample_finds_a_public_id_in_each_form_exactly_where_postgres_does() {
        let runtime = Runtime::new().unwrap();
        let served = runtime.block_on(Served::start()).unwrap();
        let client = runtime.block_on(client(&served)).unwrap();
        let look = runtime.block_on(served.look()).unwrap();
        // A cast reads no table, and the one read of `samples` is of rows that no case writes.
        let isolation = "SET default_transaction_isolation = 'read committed'";
        runtime.block_on(look.batch_execute(isolation)).unwrap();
        let created: Vec<proto::Sample> = (0..SAMPLES)
            .map(|sample| {
                let request = with_text(&format!("sample {sample}"));
                runtime.block_on(client.clone().create_sample(request)).unwrap().into_sample()
            })
            .collect();

        // No file of failures, as the source is read-only in the sandbox. A failure prints its
        // case.
        let config = Config { cases: CASES, failure_persistence: None, ..Config::default() };
        let mut runner = TestRunner::new(config);
        // Each kind of outcome, which each has to come up.
        let (matched, unmatched) = (Cell::new(0_u32), Cell::new(0_u32));
        let (no_uuid, not_v7) = (Cell::new(0_u32), Cell::new(0_u32));
        let count = |kind: &Cell<u32>| kind.set(kind.get() + 1);
        runner
            .run(&sent(), |sent| {
                let text = match &sent {
                    Sent::Created(sample, form) => {
                        form.of(uuid::Uuid::try_parse(&created[*sample].public_id).unwrap())
                    },
                    Sent::Any(uuid, form) => form.of(*uuid),
                    Sent::NoUuid(text) => (*text).to_owned(),
                };
                let read = runtime.block_on(store_reads(&look, &text));
                let read = read.map_err(|error| TestCaseError::fail(error.to_string()))?;
                let found = runtime.block_on(client.clone().get_sample(get(&text)));

                match (read, found) {
                    (Ok(printed), Ok(found)) => {
                        let found = found.into_sample();
                        let sample = created.iter().find(|sample| sample.public_id == printed);
                        prop_assert_eq!(Some(&found), sample, "{:?}", sent);
                        count(&matched);
                    },
                    (Ok(printed), Err(status)) => {
                        prop_assert_eq!(status.code(), Code::NotFound, "{:?}", status);
                        let sample = created.iter().find(|sample| sample.public_id == printed);
                        prop_assert!(sample.is_none(), "{:?} found no {:?}", sent, sample);
                        count(&unmatched);
                    },
                    (Err(refusal), Err(status)) => {
                        prop_assert_eq!(status.code(), Code::InvalidArgument, "{:?}", status);
                        prop_assert_eq!(status.message(), refusal.message());
                        count(match refusal {
                            Refusal::NoUuid => &no_uuid,
                            Refusal::NotV7 => &not_v7,
                        });
                    },
                    (Err(refusal), Ok(found)) => {
                        prop_assert!(
                            false,
                            "Postgres refused {:?} ({:?}), the server found {:?}",
                            text,
                            refusal,
                            found
                        );
                    },
                }
                Ok(())
            })
            .unwrap();

        // So that a strategy that stopped making one can't pass for one that agrees on it.
        let kinds = [matched, unmatched, no_uuid, not_v7].map(Cell::into_inner);
        assert!(
            kinds.iter().all(|count| *count > 0),
            "matched, unmatched, no uuid, not v7: {kinds:?}"
        );
    }
}
