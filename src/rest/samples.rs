//! `/samples`, JSON to domain and back, and each outcome to its status.
//!
//! - `POST /samples`: makes a sample of the body's values, 201 with it as stored, and its path in
//!   `Location`, or 409 where another sample has its secret, in any case, which stores nothing. The
//!   body is JSON of each value, at most 64 KiB of it.
//! - `GET /samples/{public_id}`: the sample, archived or not, or 404.
//! - `GET /samples?page_size=&after=`: a page of samples, archived ones too, in the order of their
//!   public ids. `page_size` is from 1 to 100, and the most where it's absent. A page with more
//!   after it names, in `next_after`, the `after` of the next.
//! - `POST /samples/{public_id}/archive`: archives it, 200 with it as stored, 404, or 409 where it
//!   is archived already, which leaves it as it was.
//!
//! A sample's `secret` is text, which comes back as it was given and is stored sealed. So is its
//! `note`, which is optional: `null`, or left out, for none, which comes back as `null`.
//!
//! A sample comes back with each uuid hyphenated in lowercase, its bytes in base64, and each time
//! in RFC 3339, in UTC. Each integer is a JSON number, the 64-bit ones too, which a client that
//! reads a number as a double, as JavaScript does, reads exactly only up to 2^53.

use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{StatusCode, header},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use database::{
    Page,
    queries::samples::NewSample,
    types::{NonEmptyBytea, NonEmptyText, Uuidv7},
};
use scaffold::features::{
    self,
    samples::{ArchiveOutcome, CreateOutcome, PageSize, Sample},
};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

use crate::{
    failure::{SampleFailure, SampleRefusal},
    parse::{FromWire, parse},
    rest::{self, Refusal},
    state::AppState,
};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/samples", post(create).get(list))
        .route("/samples/{public_id}", get(get_sample))
        .route("/samples/{public_id}/archive", post(archive))
}

/// 404, to a read and to an archive alike, and 409 for an archived sample and for a secret that
/// another sample has, each of which says that what is stored refuses the request, and which no
/// retry gets through.
impl From<SampleRefusal> for Refusal {
    fn from(refusal: SampleRefusal) -> Self {
        let status = match refusal {
            SampleRefusal::NotFound => StatusCode::NOT_FOUND,
            SampleRefusal::ArchivedAlready | SampleRefusal::SecretTaken => StatusCode::CONFLICT,
        };
        Self::new(status, refusal.message())
    }
}

/// The database's failure as [`rest::database_refusal`] says, and the server's own, a secret or a
/// note that didn't seal or open, as a 500 that says no more.
fn failure_refusal(error: &features::samples::Error) -> Refusal {
    match SampleFailure::of(error) {
        SampleFailure::Database(error) => rest::database_refusal(error),
        SampleFailure::Internal => {
            tracing::error!(%error, "a sample failed");
            Refusal::internal()
        },
    }
}

/// The values of a sample, each the wire's raw value, and each one there but the note: JSON has no
/// default for a value that a client leaves out, and a key that this doesn't name is refused, so a
/// typo can't pass for a value left out. The note is optional, so `null` and a key left out are
/// each none, and a typo of its key is refused all the same.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    non_empty_text: String,
    non_empty_bytea: Base64,
    // A 32-bit integer, as JSON has no 16-bit one either, so that one out of a smallint's range is
    // refused as it is in gRPC.
    positive_smallint: i32,
    positive_integer: i32,
    positive_bigint: i64,
    non_negative_smallint: i32,
    non_negative_integer: i32,
    non_negative_bigint: i64,
    tautology: bool,
    uuidv7: String,
    secret: String,
    note: Option<String>,
}

/// Bytes as JSON sends them: base64 text, of the standard alphabet, padded.
#[derive(Deserialize)]
#[serde(transparent)]
struct Base64(String);

impl FromWire<Base64> for NonEmptyBytea {
    fn from_wire(wire: Base64) -> Result<Self, String> {
        let bytes = STANDARD.decode(wire.0).map_err(|_| "is not base64".to_owned())?;
        Self::from_wire(bytes)
    }
}

async fn create(
    State(state): State<AppState>,
    body: Result<Json<CreateBody>, JsonRejection>,
) -> Result<(StatusCode, [(header::HeaderName, String); 1], Json<SampleBody>), Refusal> {
    // First, as past this there is no way to hold a value that breaks a rule.
    let Json(body) = body?;
    let (sample, secret, note) = parse_body(body)?;

    let (cipher, indexes) = (state.cipher.as_ref(), state.indexes.as_ref());
    match features::samples::create(&state.database, cipher, indexes, sample, secret, note).await {
        Ok(CreateOutcome::Created(sample)) => {
            assert!(sample.archived_at.is_none());
            let location = format!("/samples/{}", uuid_text(sample.public_id));
            Ok((StatusCode::CREATED, [(header::LOCATION, location)], Json(sample_body(sample)?)))
        },
        Ok(CreateOutcome::SecretTaken) => Err(SampleRefusal::SecretTaken.into()),
        Err(error) => Err(failure_refusal(&error)),
    }
}

async fn get_sample(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<SampleBody>, Refusal> {
    let Path(public_id) = path?;
    let public_id = parse!(public_id)?;

    let (cipher, indexes) = (state.cipher.as_ref(), state.indexes.as_ref());
    match features::samples::get(&state.database, cipher, indexes, public_id).await {
        Ok(Some(sample)) => {
            assert_eq!(sample.public_id, public_id);
            Ok(Json(sample_body(sample)?))
        },
        Ok(None) => Err(SampleRefusal::NotFound.into()),
        Err(error) => Err(failure_refusal(&error)),
    }
}

/// A key that this doesn't name is refused, so that `pagesize=1` can't pass for a page of the most.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListQuery {
    page_size: Option<u32>,
    after: Option<String>,
}

async fn list(
    State(state): State<AppState>,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<PageBody>, Refusal> {
    let Query(ListQuery { page_size, after }) = query?;
    // Absent is the most, as a client that leaves it out wants a page and not none.
    let page_size: Option<PageSize> = parse!(page_size)?;
    let page_size = page_size.unwrap_or(PageSize::MAX);
    let after = parse!(after)?;

    let (cipher, indexes) = (state.cipher.as_ref(), state.indexes.as_ref());
    match features::samples::list(&state.database, cipher, indexes, after, page_size).await {
        Ok(page) => Ok(Json(page_body(page)?)),
        Err(error) => Err(failure_refusal(&error)),
    }
}

async fn archive(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<SampleBody>, Refusal> {
    let Path(public_id) = path?;
    let public_id = parse!(public_id)?;

    let (cipher, indexes) = (state.cipher.as_ref(), state.indexes.as_ref());
    match features::samples::archive(&state.database, cipher, indexes, public_id).await {
        Ok(ArchiveOutcome::Archived(sample)) => {
            // The feature holds the public id to the one asked for.
            assert!(sample.archived_at.is_some());
            Ok(Json(sample_body(sample)?))
        },
        Ok(ArchiveOutcome::NotFound) => Err(SampleRefusal::NotFound.into()),
        Ok(ArchiveOutcome::AlreadyArchived) => Err(SampleRefusal::ArchivedAlready.into()),
        Err(error) => Err(failure_refusal(&error)),
    }
}

/// What a create body holds once parsed: the sample's values, its secret and its note, if any.
type Parsed = (NewSample, NonEmptyText, Option<NonEmptyText>);

/// Each field in the order of the body's type, so a body with more than one wrong names the first.
fn parse_body(body: CreateBody) -> Result<Parsed, Refusal> {
    // Each field by name, so that one added to the body fails to compile here until it's parsed.
    let CreateBody {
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
    } = body;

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

/// A sample as stored, as JSON.
#[derive(Serialize)]
struct SampleBody {
    public_id: String,
    non_empty_text: String,
    non_empty_bytea: String,
    positive_smallint: i16,
    positive_integer: i32,
    positive_bigint: i64,
    non_negative_smallint: i16,
    non_negative_integer: i32,
    non_negative_bigint: i64,
    tautology: bool,
    uuidv7: String,
    created_at: String,
    /// `null` until the sample is archived.
    archived_at: Option<String>,
    secret: String,
    /// `null` where the sample has none.
    note: Option<String>,
}

#[derive(Serialize)]
struct PageBody {
    samples: Vec<SampleBody>,
    /// `null` where no more come after the page.
    next_after: Option<String>,
}

/// As Postgres prints it, hyphenated and in lowercase, whatever form the client sent.
fn uuid_text(uuid: Uuidv7) -> String {
    uuid.hyphenated().to_string()
}

/// A row's time, in UTC, as RFC 3339, with as many digits of a second as it needs. RFC 3339 has
/// years 0 to 9999, and a `timestamptz` has more, so a time out of its range is a failure of the
/// server's, which the client can do nothing about.
fn timestamp(at: OffsetDateTime) -> Result<String, Refusal> {
    let text = at.checked_to_offset(UtcOffset::UTC).map(|utc| utc.format(&Rfc3339));
    match text {
        Some(Ok(text)) => Ok(text),
        Some(Err(error)) => {
            tracing::error!(%at, %error, "a time that RFC 3339 can't write");
            Err(Refusal::internal())
        },
        None => {
            tracing::error!(%at, "a time that UTC can't hold");
            Err(Refusal::internal())
        },
    }
}

fn sample_body(sample: Sample) -> Result<SampleBody, Refusal> {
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

    Ok(SampleBody {
        public_id: uuid_text(public_id),
        non_empty_text: non_empty_text.into_string(),
        non_empty_bytea: STANDARD.encode(non_empty_bytea.into_vec()),
        positive_smallint: *positive_smallint,
        positive_integer: *positive_integer,
        positive_bigint: *positive_bigint,
        non_negative_smallint: *non_negative_smallint,
        non_negative_integer: *non_negative_integer,
        non_negative_bigint: *non_negative_bigint,
        tautology: *tautology,
        uuidv7: uuid_text(uuidv7),
        created_at: timestamp(created_at)?,
        archived_at: archived_at.map(timestamp).transpose()?,
        secret: secret.into_string(),
        note: note.map(NonEmptyText::into_string),
    })
}

fn page_body(page: Page<Sample>) -> Result<PageBody, Refusal> {
    let next_after = page.more_after().map(|last| uuid_text(last.public_id));
    Ok(PageBody {
        samples: page.into_rows().into_iter().map(sample_body).collect::<Result<_, _>>()?,
        next_after,
    })
}

#[cfg(test)]
mod tests {
    use axum::{
        body::{Body, Bytes, to_bytes},
        http::{Request, StatusCode, header},
    };
    use seal::Open;
    use serde_json::{Value, json};
    use tokio_postgres::Client;
    use tonic::Code;

    use crate::{
        proto::{self, samples_service_client::SamplesServiceClient},
        testing::Served,
    };

    /// A version 7 uuid of RFC 9562's variant, the one the rule takes.
    const V7: &str = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";

    /// A version 4 uuid, which a public id isn't.
    const V4: &str = "0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b";

    /// What the secret of [`taken`]'s sample is. A test that makes more than one sample gives each
    /// its own, as the column's unique index refuses a second sample with the first's.
    const SECRET: &str = "123.456.789-09";

    /// What the note of [`taken`]'s sample is.
    const NOTE: &str = "a note on the sample";

    /// What the rules take, each at its edge where it has one: the least and the most of each
    /// integer, one byte that is a NUL, and one character, and a note.
    fn taken() -> Value {
        json!({
            "non_empty_text": "a",
            "non_empty_bytea": "AA==",
            "positive_smallint": 32767,
            "positive_integer": i32::MAX,
            "positive_bigint": 1,
            "non_negative_smallint": 0,
            "non_negative_integer": 0,
            "non_negative_bigint": i64::MAX,
            "tautology": true,
            "uuidv7": V7,
            "secret": SECRET,
            "note": NOTE,
        })
    }

    /// [`taken`] with `key` set to `value`.
    fn with(key: &str, value: Value) -> Value {
        let mut body = taken();
        body[key] = value;
        body
    }

    /// [`taken`], with `text` for its text, and a secret of that text's own.
    fn with_text(text: &str) -> Value {
        let mut body = with("non_empty_text", json!(text));
        body["secret"] = json!(format!("the secret of {text}"));
        body
    }

    /// What a response says: its status, its `Location`, and its body as JSON, `null` where it has
    /// none.
    struct Answer {
        status: StatusCode,
        location: Option<String>,
        body: Value,
    }

    async fn send(served: &Served, request: Request<Body>) -> Answer {
        let response = served.rest(request).await;
        let status = response.status();
        let location = response.headers().get(header::LOCATION);
        let location = location.map(|location| location.to_str().unwrap().to_owned());
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body =
            if body.is_empty() { Value::Null } else { serde_json::from_slice(&body).unwrap() };
        Answer { status, location, body }
    }

    fn post_json(uri: &str, body: impl Into<Body>) -> Request<Body> {
        let request = Request::post(uri).header(header::CONTENT_TYPE, "application/json");
        request.body(body.into()).unwrap()
    }

    async fn create(served: &Served, body: &Value) -> Answer {
        send(served, post_json("/samples", serde_json::to_vec(body).unwrap())).await
    }

    async fn get(served: &Served, uri: &str) -> Answer {
        send(served, Request::get(uri).body(Body::empty()).unwrap()).await
    }

    async fn archive(served: &Served, public_id: &str) -> Answer {
        let uri = format!("/samples/{public_id}/archive");
        send(served, Request::post(uri).body(Body::empty()).unwrap()).await
    }

    fn message(text: &str) -> Value {
        json!({ "message": text })
    }

    /// The rows of `samples`, in the order they were stored, each as the JSON that Postgres makes
    /// of its columns with no Rust type in the way: each uuid as Postgres prints it, the bytes in
    /// base64, and each time in UTC to the microsecond, without the zeros that end a fraction. The
    /// secret and the note are what their columns open to under the testing keys, which the servers
    /// have, and the note `null` where its column is.
    async fn stored(client: &Client) -> Result<Vec<Value>, tokio_postgres::Error> {
        let select = r#"
            SELECT jsonb_build_object(
                'public_id', public_id::text,
                'non_empty_text', non_empty_text::text,
                'non_empty_bytea', encode(non_empty_bytea::bytea, 'base64'),
                'positive_smallint', positive_smallint::smallint,
                'positive_integer', positive_integer::integer,
                'positive_bigint', positive_bigint::bigint,
                'non_negative_smallint', non_negative_smallint::smallint,
                'non_negative_integer', non_negative_integer::integer,
                'non_negative_bigint', non_negative_bigint::bigint,
                'tautology', tautology::boolean,
                'uuidv7', uuidv7::text,
                'created_at', regexp_replace(
                    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
                    '\.?0+Z$', 'Z'),
                'archived_at', regexp_replace(
                    to_char(archived_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
                    '\.?0+Z$', 'Z')
            )::text, secret::bytea, note::bytea
            FROM samples ORDER BY id"#;
        let rows = client.query(select, &[]).await?;
        rows.iter()
            .map(|row| {
                use database::queries::samples::{NoteClass, SecretClass};

                let mut sample: Value = serde_json::from_str(row.try_get::<_, &str>(0)?).unwrap();
                let (secret, note): (Vec<u8>, Option<Vec<u8>>) = (row.try_get(1)?, row.try_get(2)?);
                let sealed = (secret.as_slice(), note.as_deref());
                let cipher = seal::testing::cipher();
                let opened = cipher.open::<(SecretClass, NoteClass), _, _>(&sealed);
                let (secret, note): (String, Option<String>) = opened.unwrap();
                sample["secret"] = json!(secret);
                sample["note"] = json!(note);
                Ok(sample)
            })
            .collect()
    }

    /// Create, get, list and archive once each, each as the database holds it after, and then an
    /// archive again, which is refused and leaves the row as it was.
    #[tokio::test]
    async fn creates_gets_lists_and_archives_a_sample_once() {
        let served = Served::start().await.unwrap();
        let look = served.look().await.unwrap();

        let created = create(&served, &taken()).await;
        assert_eq!(created.status, StatusCode::CREATED);
        let stored_once = stored(&look).await.unwrap();
        assert_eq!(stored_once, std::slice::from_ref(&created.body));
        let public_id = created.body["public_id"].as_str().unwrap();
        assert_eq!(created.location, Some(format!("/samples/{public_id}")));
        let mut values = created.body.clone();
        for made_by_the_server in ["public_id", "created_at", "archived_at"] {
            values.as_object_mut().unwrap().remove(made_by_the_server);
        }
        assert_eq!(values, taken());
        assert_eq!(created.body["archived_at"], Value::Null);

        let got = get(&served, &format!("/samples/{public_id}")).await;
        assert_eq!((got.status, got.body), (StatusCode::OK, created.body.clone()));
        let listed = get(&served, "/samples").await;
        let page = json!({ "samples": [created.body], "next_after": null });
        assert_eq!((listed.status, listed.body), (StatusCode::OK, page));

        let archived = archive(&served, public_id).await;
        assert_eq!(archived.status, StatusCode::OK);
        assert_eq!(stored(&look).await.unwrap(), std::slice::from_ref(&archived.body));
        assert!(archived.body["archived_at"].is_string(), "{}", archived.body);
        let unarchived = with_key(&archived.body, "archived_at", Value::Null);
        assert_eq!(unarchived, created.body);

        let again = archive(&served, public_id).await;
        let refusal = (StatusCode::CONFLICT, message("the sample is archived already"));
        assert_eq!((again.status, again.body), refusal);
        assert_eq!(stored(&look).await.unwrap(), std::slice::from_ref(&archived.body));
        let got = get(&served, &format!("/samples/{public_id}")).await;
        assert_eq!(got.body, archived.body);
    }

    fn with_key(body: &Value, key: &str, value: Value) -> Value {
        let mut body = body.clone();
        body[key] = value;
        body
    }

    /// Each field broken on its own, at each edge of its rule, and each refused before the
    /// feature, so it writes nothing, with a message that names the field: each that gRPC refuses,
    /// and the bytes' base64, which gRPC has no text for.
    #[tokio::test]
    async fn refuses_each_field_that_breaks_its_rule_and_writes_nothing() {
        let served = Served::start().await.unwrap();

        let refusals = [
            (with("non_empty_text", json!("")), "non_empty_text is empty"),
            (with("non_empty_text", json!("a\0b")), "non_empty_text holds a NUL character"),
            (with("non_empty_bytea", json!("")), "non_empty_bytea is empty"),
            (with("non_empty_bytea", json!("AA")), "non_empty_bytea is not base64"),
            (with("non_empty_bytea", json!("AA=")), "non_empty_bytea is not base64"),
            (with("non_empty_bytea", json!("AA-_")), "non_empty_bytea is not base64"),
            (with("non_empty_bytea", json!("not base64")), "non_empty_bytea is not base64"),
            (with("positive_smallint", json!(0)), "positive_smallint is not positive"),
            (with("positive_smallint", json!(-1)), "positive_smallint is not positive"),
            (
                with("positive_smallint", json!(32768)),
                "positive_smallint is out of a smallint's range",
            ),
            (
                with("positive_smallint", json!(-32769)),
                "positive_smallint is out of a smallint's range",
            ),
            (with("positive_integer", json!(0)), "positive_integer is not positive"),
            (with("positive_integer", json!(i32::MIN)), "positive_integer is not positive"),
            (with("positive_bigint", json!(0)), "positive_bigint is not positive"),
            (with("positive_bigint", json!(i64::MIN)), "positive_bigint is not positive"),
            (with("non_negative_smallint", json!(-1)), "non_negative_smallint is negative"),
            (
                with("non_negative_smallint", json!(32768)),
                "non_negative_smallint is out of a smallint's range",
            ),
            (with("non_negative_integer", json!(-1)), "non_negative_integer is negative"),
            (with("non_negative_bigint", json!(-1)), "non_negative_bigint is negative"),
            (with("tautology", json!(false)), "tautology is not true"),
            (with("secret", json!("")), "secret is empty"),
            (with("secret", json!("a\0b")), "secret holds a NUL character"),
            (with("note", json!("")), "note is empty"),
            (with("note", json!("a\0b")), "note holds a NUL character"),
            (with("uuidv7", json!("")), "uuidv7 is not a uuid"),
            (with("uuidv7", json!("0190a1b2-c3d4-7e5f-8a6b")), "uuidv7 is not a uuid"),
            (with("uuidv7", json!(V4)), "uuidv7 is not a version 7 uuid"),
            // Version 7's bits, of Microsoft's variant, where Postgres has no version at all.
            (
                with("uuidv7", json!("0190a1b2-c3d4-7e5f-ca6b-7c8d9e0f1a2b")),
                "uuidv7 is not a version 7 uuid",
            ),
        ];

        let mut wrong = Vec::new();
        for (index, (body, expected)) in refusals.iter().enumerate() {
            let answer = create(&served, body).await;
            let expected = (StatusCode::UNPROCESSABLE_ENTITY, message(expected));
            if (answer.status, &answer.body) != (expected.0, &expected.1) {
                wrong.push(format!("{index}: {} {}, not {expected:?}", answer.status, answer.body));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert_eq!(stored(&served.look().await.unwrap()).await.unwrap(), Vec::<Value>::new());
    }

    /// The first field that breaks its rule is the one that the message names.
    #[tokio::test]
    async fn names_the_first_field_that_breaks_its_rule() {
        let served = Served::start().await.unwrap();

        let body = with_key(&with("positive_integer", json!(0)), "tautology", json!(false));
        let answer = create(&served, &body).await;

        let refusal =
            (StatusCode::UNPROCESSABLE_ENTITY, message("positive_integer is not positive"));
        assert_eq!((answer.status, answer.body), refusal);
    }

    /// JSON that doesn't fit the body's shape is refused before any field is parsed, with 422, and
    /// a message that names the key: one left out, one that the body doesn't have, a value of the
    /// wrong type, and a number that its type can't hold. So is a body that isn't JSON, with 400,
    /// and one that doesn't say it is, with 415. None of them writes.
    #[tokio::test]
    async fn refuses_a_body_of_the_wrong_shape_naming_the_key_and_writes_nothing() {
        let served = Served::start().await.unwrap();
        let mut left_out = taken();
        left_out.as_object_mut().unwrap().remove("positive_integer");

        let shapes = [
            (left_out, "missing field `positive_integer`"),
            (with("positive_integer2", json!(1)), "unknown field `positive_integer2`"),
            (with("positive_integer", json!("1")), "positive_integer: invalid type: string"),
            (
                with("positive_integer", json!(2_147_483_648_i64)),
                "positive_integer: invalid value: integer",
            ),
            (
                with("positive_integer", json!(1.5)),
                "positive_integer: invalid type: floating point",
            ),
            (with("non_empty_bytea", json!([0])), "non_empty_bytea: invalid type: sequence"),
            (with("tautology", Value::Null), "tautology: invalid type: null"),
            (with("note", json!(1)), "note: invalid type: integer"),
            (with("notes", json!("a")), "unknown field `notes`"),
        ];
        for (body, expected) in shapes {
            let answer = create(&served, &body).await;
            assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY, "{expected}");
            let text = answer.body["message"].as_str().unwrap();
            assert!(text.contains(expected), "{text:?} says nothing of {expected:?}");
        }

        for text in ["{", "", "nope", "{\"positive_integer\": 1"] {
            let answer = send(&served, post_json("/samples", text)).await;
            assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{text:?}");
            assert!(answer.body["message"].is_string(), "{text:?}: {}", answer.body);
        }

        let untyped = serde_json::to_vec(&taken()).unwrap();
        let untyped = Request::post("/samples").body(Body::from(untyped)).unwrap();
        let answer = send(&served, untyped).await;
        assert_eq!(answer.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(answer.body["message"].is_string(), "{}", answer.body);

        assert_eq!(stored(&served.look().await.unwrap()).await.unwrap(), Vec::<Value>::new());
    }

    /// The most that a body holds, as the server documents it: 64 KiB.
    const BODY_MAX: usize = 64 * 1024;

    /// A body of 64 KiB is taken, and one a byte over it is refused with 413, whether it says its
    /// length or streams it, and writes nothing.
    #[tokio::test]
    async fn takes_a_body_up_to_the_limit_and_refuses_one_past_it() {
        let served = Served::start().await.unwrap();
        let length = serde_json::to_vec(&taken()).unwrap().len();
        // Each character added to the text is a byte more of the body.
        let text = "a".repeat(BODY_MAX - length + 1);
        let at_limit = serde_json::to_vec(&with("non_empty_text", json!(text))).unwrap();
        assert_eq!(at_limit.len(), BODY_MAX);
        let past = serde_json::to_vec(&with("non_empty_text", json!(format!("{text}a")))).unwrap();
        assert_eq!(past.len(), BODY_MAX + 1);

        let sized = send(&served, post_json("/samples", past.clone())).await;
        let chunks =
            past.chunks(1024).map(|chunk| Ok::<_, std::io::Error>(Bytes::from(chunk.to_vec())));
        let streamed = Body::from_stream(tokio_stream::iter(chunks.collect::<Vec<_>>()));
        let streamed = send(&served, post_json("/samples", streamed)).await;
        for answer in [sized, streamed] {
            assert_eq!(answer.status, StatusCode::PAYLOAD_TOO_LARGE);
            assert!(answer.body["message"].is_string(), "{}", answer.body);
        }
        let look = served.look().await.unwrap();
        assert_eq!(stored(&look).await.unwrap(), Vec::<Value>::new());

        let taken = send(&served, post_json("/samples", at_limit)).await;
        assert_eq!(taken.status, StatusCode::CREATED);
        assert_eq!(stored(&look).await.unwrap(), [taken.body]);
    }

    /// A note left out and a note of `null` are each none: `null` back, and `NULL` in the row, and
    /// no ciphertext.
    #[tokio::test]
    async fn a_note_left_out_or_null_is_none() {
        let served = Served::start().await.unwrap();
        let look = served.look().await.unwrap();
        let mut left_out = with_text("left out");
        left_out.as_object_mut().unwrap().remove("note");
        let null = with_key(&with_text("null"), "note", Value::Null);

        let mut created = Vec::new();
        for body in [left_out, null] {
            let answer = create(&served, &body).await;
            assert_eq!((answer.status, &answer.body["note"]), (StatusCode::CREATED, &Value::Null));
            created.push(answer.body);
        }
        assert_eq!(stored(&look).await.unwrap(), created);
        let nulls = "SELECT count(*) FROM samples WHERE note IS NULL";
        assert_eq!(look.query_one(nulls, &[]).await.unwrap().get::<_, i64>(0), 2);
    }

    /// A public id of no sample is 404, to a read and to an archive, which writes nothing.
    #[tokio::test]
    async fn a_public_id_of_no_sample_is_not_found() {
        let served = Served::start().await.unwrap();

        let not_found = (StatusCode::NOT_FOUND, message("no sample has that public_id"));
        let got = get(&served, &format!("/samples/{V7}")).await;
        assert_eq!((got.status, got.body), not_found);
        let archived = archive(&served, V7).await;
        assert_eq!((archived.status, archived.body), not_found);
        assert_eq!(stored(&served.look().await.unwrap()).await.unwrap(), Vec::<Value>::new());
    }

    /// A secret that another sample has, in another case, is 409, which writes nothing.
    #[tokio::test]
    async fn a_secret_that_another_sample_has_is_a_conflict() {
        let served = Served::start().await.unwrap();
        let look = served.look().await.unwrap();
        let first = create(&served, &with("secret", json!("São Paulo"))).await;
        assert_eq!(first.status, StatusCode::CREATED);

        let mut second = with("non_empty_text", json!("b"));
        second["secret"] = json!("SÃO PAULO");
        let refused = create(&served, &second).await;
        let refusal = (StatusCode::CONFLICT, message("another sample has that secret"));
        assert_eq!((refused.status, refused.body), refusal);
        assert_eq!(stored(&look).await.unwrap(), [first.body]);
    }

    /// A page that has more names where the next starts, and that one starts there. 100 is the most
    /// a page takes, and a page size left out is that most.
    #[tokio::test]
    async fn lists_in_pages_that_each_start_where_the_last_left_off() {
        let served = Served::start().await.unwrap();
        let mut created = Vec::new();
        for text in ["a", "b", "c"] {
            created.push(create(&served, &with_text(text)).await.body);
        }
        created.sort_by(|left, right| left["public_id"].as_str().cmp(&right["public_id"].as_str()));

        let first = get(&served, "/samples?page_size=2").await;
        let expected = json!({ "samples": created[..2], "next_after": created[1]["public_id"] });
        assert_eq!((first.status, &first.body), (StatusCode::OK, &expected));
        let after = first.body["next_after"].as_str().unwrap();
        let second = get(&served, &format!("/samples?page_size=2&after={after}")).await;
        let expected = json!({ "samples": created[2..], "next_after": null });
        assert_eq!((second.status, second.body), (StatusCode::OK, expected));

        let all = json!({ "samples": created, "next_after": null });
        for uri in ["/samples", "/samples?page_size=100", "/samples?page_size=3"] {
            let listed = get(&served, uri).await;
            assert_eq!((listed.status, &listed.body), (StatusCode::OK, &all), "{uri}");
        }
    }

    /// Each public id and query parameter broken on its own, refused before the feature with a
    /// message that names it, so nothing is written: 422, as in a body, for a value that breaks its
    /// rule and for a query string that isn't the parameters'. Unlike gRPC, where an unset field is
    /// 0, a page size of 0 is refused.
    #[tokio::test]
    async fn refuses_each_public_id_and_query_parameter_that_breaks_its_rule() {
        let served = Served::start().await.unwrap();
        let unprocessable = StatusCode::UNPROCESSABLE_ENTITY;

        let refusals = [
            (get(&served, "/samples/nope").await, "public_id is not a uuid"),
            (get(&served, &format!("/samples/{V4}")).await, "public_id is not a version 7 uuid"),
            (archive(&served, "nope").await, "public_id is not a uuid"),
            (archive(&served, V4).await, "public_id is not a version 7 uuid"),
            (get(&served, "/samples?page_size=0").await, "page_size is zero"),
            (get(&served, "/samples?page_size=101").await, "page_size is more than 100"),
            (get(&served, "/samples?after=").await, "after is not a uuid"),
            (get(&served, &format!("/samples?after={V4}")).await, "after is not a version 7 uuid"),
        ];
        for (answer, expected) in refusals {
            assert_eq!((answer.status, answer.body), (unprocessable, message(expected)));
        }

        let malformed = [
            ("/samples?page_size=a", "page_size"),
            ("/samples?page_size=-1", "page_size"),
            ("/samples?page_size=4294967296", "page_size"),
            ("/samples?pagesize=1", "pagesize"),
        ];
        for (uri, named) in malformed {
            let answer = get(&served, uri).await;
            assert_eq!(answer.status, unprocessable, "{uri}");
            let text = answer.body["message"].as_str().unwrap();
            assert!(text.contains(named), "{uri}: {text:?} names no {named}");
        }
        assert_eq!(stored(&served.look().await.unwrap()).await.unwrap(), Vec::<Value>::new());
    }

    /// Each time in UTC, whatever offset it was written with, with the digits of a second that it
    /// needs and none past them. A time before year 0, which a `timestamptz` holds and RFC 3339
    /// can't write, as 2 BC, is the server's failure, and says no more. The times are set from
    /// outside, as the server's clock makes none of them.
    #[tokio::test]
    async fn gives_each_time_in_utc_as_rfc_3339() {
        let served = Served::start().await.unwrap();
        let look = served.look().await.unwrap();
        let cases = [
            ("2026-11-08 10:02:56.123456-03", Some("2026-11-08T13:02:56.123456Z")),
            ("2026-11-08 13:02:56.1+00", Some("2026-11-08T13:02:56.1Z")),
            ("2026-11-08 13:02:56.000010+00", Some("2026-11-08T13:02:56.00001Z")),
            ("2026-11-08 13:02:56+00", Some("2026-11-08T13:02:56Z")),
            // 1 BC is year 0, the first that RFC 3339 writes, and 2 BC is the year before it.
            ("0001-12-31 23:59:59+00 BC", Some("0000-12-31T23:59:59Z")),
            ("0002-12-31 23:59:59+00 BC", None),
        ];

        for (index, (archived_at, expected)) in cases.into_iter().enumerate() {
            let created = create(&served, &with_text(&format!("sample {index}"))).await.body;
            let public_id = created["public_id"].as_str().unwrap();
            // Once, as `samples_archive_once` lets it.
            let update = "UPDATE samples SET archived_at = $1::text::timestamptz \
                          WHERE public_id = $2::text::uuidv7";
            let updated = look.execute(update, &[&archived_at, &public_id]).await.unwrap();
            assert_eq!(updated, 1);

            let got = get(&served, &format!("/samples/{public_id}")).await;
            let expected = expected.map_or_else(
                || (StatusCode::INTERNAL_SERVER_ERROR, message("internal error")),
                |text| (StatusCode::OK, with_key(&created, "archived_at", json!(text))),
            );
            assert_eq!((got.status, got.body), expected, "{archived_at}");
        }
    }

    /// A stored secret that doesn't open, here one whose bit was flipped from outside, is the
    /// server's failure over both transports, and says no more.
    #[tokio::test]
    async fn a_secret_that_doesnt_open_is_the_servers_failure() {
        let served = Served::start().await.unwrap();
        let mut grpc = SamplesServiceClient::connect(served.grpc_url.clone()).await.unwrap();
        let created = create(&served, &taken()).await.body;
        let public_id = created["public_id"].as_str().unwrap();
        let flip = "ALTER TABLE samples DISABLE TRIGGER samples_archive_once;
                    UPDATE samples
                      SET secret = set_byte(secret::bytea, 20, get_byte(secret::bytea, 20) # 1);
                    ALTER TABLE samples ENABLE TRIGGER samples_archive_once;";
        served.look().await.unwrap().batch_execute(flip).await.unwrap();

        let got = get(&served, &format!("/samples/{public_id}")).await;
        assert_eq!(
            (got.status, got.body),
            (StatusCode::INTERNAL_SERVER_ERROR, message("internal error"))
        );
        let request = proto::GetSampleRequest { public_id: public_id.to_owned() };
        let status = grpc.get_sample(request).await.unwrap_err();
        assert_eq!((status.code(), status.message()), (Code::Internal, "internal error"));
    }

    /// One sample, two transports: what REST makes, gRPC reads back the same, and what gRPC makes,
    /// REST does.
    #[tokio::test]
    async fn a_sample_made_over_either_transport_reads_back_over_the_other() {
        let served = Served::start().await.unwrap();
        let mut grpc = SamplesServiceClient::connect(served.grpc_url.clone()).await.unwrap();
        let look = served.look().await.unwrap();

        let over_rest = create(&served, &taken()).await.body;
        let public_id = over_rest["public_id"].as_str().unwrap().to_owned();
        let request = proto::GetSampleRequest { public_id };
        let read_over_grpc = grpc.get_sample(request).await.unwrap().into_inner().sample.unwrap();

        let request = proto::CreateSampleRequest {
            non_empty_text: "b".to_owned(),
            non_empty_bytea: vec![0, 255],
            positive_smallint: 1,
            positive_integer: 2,
            positive_bigint: 3,
            non_negative_smallint: 4,
            non_negative_integer: 5,
            non_negative_bigint: 6,
            tautology: true,
            uuidv7: V7.to_owned(),
            secret: "São Paulo".to_owned(),
            note: None,
        };
        let over_grpc = grpc.create_sample(request).await.unwrap().into_inner().sample.unwrap();
        let read_over_rest = get(&served, &format!("/samples/{}", over_grpc.public_id)).await;

        // Each as the database holds it, through the other transport's own clients.
        let [first, second] = stored(&look).await.unwrap().try_into().unwrap();
        assert_eq!(over_rest, first);
        assert_eq!((read_over_rest.status, read_over_rest.body), (StatusCode::OK, second.clone()));
        assert_eq!(grpc_as_json(&read_over_grpc), first);
        assert_eq!(grpc_as_json(&over_grpc), second);
        assert_eq!(second["non_empty_bytea"], "AP8=");
        assert_eq!((&first["secret"], &second["secret"]), (&json!(SECRET), &json!("São Paulo")));
        assert_eq!((&first["note"], &second["note"]), (&json!(NOTE), &Value::Null));

        // A refusal is the same over both, in each one's own code.
        let request = || proto::ArchiveSampleRequest { public_id: over_grpc.public_id.clone() };
        grpc.archive_sample(request()).await.unwrap();
        let refused = grpc.archive_sample(request()).await.unwrap_err();
        let over_rest = archive(&served, &over_grpc.public_id).await;
        assert_eq!(refused.code(), Code::FailedPrecondition);
        assert_eq!(
            (over_rest.status, over_rest.body),
            (StatusCode::CONFLICT, message(refused.message()))
        );
    }

    /// A gRPC sample as REST would send it, with its times in microseconds as Postgres writes them
    /// in [`stored`].
    fn grpc_as_json(sample: &proto::Sample) -> Value {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let time = |at: Option<prost_types::Timestamp>| {
            at.map(|at| {
                let microseconds =
                    i128::from(at.seconds) * 1_000_000 + i128::from(at.nanos / 1_000);
                let at =
                    time::OffsetDateTime::from_unix_timestamp_nanos(microseconds * 1_000).unwrap();
                at.format(&time::format_description::well_known::Rfc3339).unwrap()
            })
        };
        json!({
            "public_id": sample.public_id,
            "non_empty_text": sample.non_empty_text,
            "non_empty_bytea": STANDARD.encode(&sample.non_empty_bytea),
            "positive_smallint": sample.positive_smallint,
            "positive_integer": sample.positive_integer,
            "positive_bigint": sample.positive_bigint,
            "non_negative_smallint": sample.non_negative_smallint,
            "non_negative_integer": sample.non_negative_integer,
            "non_negative_bigint": sample.non_negative_bigint,
            "tautology": sample.tautology,
            "uuidv7": sample.uuidv7,
            "created_at": time(sample.created_at),
            "archived_at": time(sample.archived_at),
            "secret": sample.secret,
            "note": sample.note,
        })
    }
}
