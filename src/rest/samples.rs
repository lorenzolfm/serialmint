use base64::Engine as _;
pub(super) fn routes() -> axum::Router<crate::state::AppState> {
    axum::Router::new()
        .route("/samples", axum::routing::post(create).get(list))
        .route("/samples/{public_id}", axum::routing::get(get_sample))
        .route("/samples/{public_id}/archive", axum::routing::post(archive))
}

impl From<crate::failure::SampleRefusal> for crate::rest::Refusal {
    fn from(refusal: crate::failure::SampleRefusal) -> Self {
        let status = match refusal {
            crate::failure::SampleRefusal::NotFound => axum::http::StatusCode::NOT_FOUND,
            crate::failure::SampleRefusal::ArchivedAlready
            | crate::failure::SampleRefusal::SecretTaken => axum::http::StatusCode::CONFLICT,
        };
        Self::new(status, refusal.message())
    }
}

fn failure_refusal(error: &scaffold::features::samples::Error) -> crate::rest::Refusal {
    match crate::failure::SampleFailure::classify(error) {
        crate::failure::SampleFailure::Database(error) => crate::rest::database_refusal(error),
        crate::failure::SampleFailure::Internal => {
            tracing::error!(%error, "a sample failed");
            crate::rest::Refusal::internal()
        },
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateBody {
    non_empty_text: String,
    non_empty_bytea: Base64,
    positive_smallint: i32,
    positive_integer: i32,
    positive_bigint: Bigint,
    non_negative_smallint: i32,
    non_negative_integer: i32,
    non_negative_bigint: Bigint,
    tautology: bool,
    uuidv7: String,
    secret: String,
    note: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(transparent)]
struct Base64(String);

impl crate::parse::FromWire<Base64> for database::types::NonEmptyBytea {
    fn from_wire(wire: Base64) -> Result<Self, String> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(wire.0)
            .map_err(|_| "is not base64".to_owned())?;
        Self::from_wire(bytes)
    }
}

#[derive(serde::Deserialize)]
#[serde(transparent)]
struct Bigint(String);

impl crate::parse::FromWire<Bigint> for database::types::PositiveBigint {
    fn from_wire(wire: Bigint) -> Result<Self, String> {
        let value = wire.0.parse::<i64>().map_err(|_| "is not a bigint".to_owned())?;
        Self::from_wire(value)
    }
}

impl crate::parse::FromWire<Bigint> for database::types::NonNegativeBigint {
    fn from_wire(wire: Bigint) -> Result<Self, String> {
        let value = wire.0.parse::<i64>().map_err(|_| "is not a bigint".to_owned())?;
        Self::from_wire(value)
    }
}

async fn create(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    body: Result<axum::Json<CreateBody>, axum::extract::rejection::JsonRejection>,
) -> Result<
    (axum::http::StatusCode, [(axum::http::header::HeaderName, String); 1], axum::Json<SampleBody>),
    crate::rest::Refusal,
> {
    let axum::Json(CreateBody {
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
    }) = body?;
    let sample = database::queries::samples::NewSample {
        non_empty_text: crate::parse::parse!(non_empty_text)?,
        non_empty_bytea: crate::parse::parse!(non_empty_bytea)?,
        positive_smallint: crate::parse::parse!(positive_smallint)?,
        positive_integer: crate::parse::parse!(positive_integer)?,
        positive_bigint: crate::parse::parse!(positive_bigint)?,
        non_negative_smallint: crate::parse::parse!(non_negative_smallint)?,
        non_negative_integer: crate::parse::parse!(non_negative_integer)?,
        non_negative_bigint: crate::parse::parse!(non_negative_bigint)?,
        tautology: crate::parse::parse!(tautology)?,
        uuidv7: crate::parse::parse!(uuidv7)?,
    };
    let secret = crate::parse::parse!(secret)?;
    let note = crate::parse::parse!(note)?;

    let (cipher, indexes) = (state.cipher.as_ref(), state.indexes.as_ref());
    match scaffold::features::samples::create(
        &state.database,
        cipher,
        indexes,
        sample,
        secret,
        note,
    )
    .await
    {
        Ok(scaffold::features::samples::CreateOutcome::Created(sample)) => {
            let location = format!("/samples/{}", uuid_text(sample.public_id));
            Ok((
                axum::http::StatusCode::CREATED,
                [(axum::http::header::LOCATION, location)],
                axum::Json(sample_body(sample.into())?),
            ))
        },
        Ok(scaffold::features::samples::CreateOutcome::SecretTaken) => {
            Err(crate::failure::SampleRefusal::SecretTaken.into())
        },
        Err(error) => Err(failure_refusal(&error)),
    }
}

async fn get_sample(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    path: Result<axum::extract::Path<String>, axum::extract::rejection::PathRejection>,
) -> Result<axum::Json<SampleBody>, crate::rest::Refusal> {
    let axum::extract::Path(public_id) = path?;
    let public_id = crate::parse::parse!(public_id)?;

    let (cipher, indexes) = (state.cipher.as_ref(), state.indexes.as_ref());
    match scaffold::features::samples::get(&state.database, cipher, indexes, public_id).await {
        Ok(scaffold::features::samples::FindOutcome::Found(sample)) => {
            assert_eq!(sample.public_id, public_id);
            Ok(axum::Json(sample_body(sample)?))
        },
        Ok(scaffold::features::samples::FindOutcome::NotFound) => {
            Err(crate::failure::SampleRefusal::NotFound.into())
        },
        Err(error) => Err(failure_refusal(&error)),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ListQuery {
    page_size: Option<u32>,
    after: Option<String>,
}

async fn list(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    query: Result<axum::extract::Query<ListQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<axum::Json<PageBody>, crate::rest::Refusal> {
    let axum::extract::Query(ListQuery { page_size, after }) = query?;
    let page_size: Option<scaffold::features::samples::PageSize> = crate::parse::parse!(page_size)?;
    let page_size = page_size.unwrap_or(scaffold::features::samples::PageSize::MAX);
    let after = crate::parse::parse!(after)?;

    let (cipher, indexes) = (state.cipher.as_ref(), state.indexes.as_ref());
    match scaffold::features::samples::list(&state.database, cipher, indexes, after, page_size)
        .await
    {
        Ok(page) => {
            let next_after = page.more_after().map(|last| uuid_text(last.public_id));
            let samples = page.into_rows().into_iter().map(sample_body);
            Ok(axum::Json(PageBody { samples: samples.collect::<Result<_, _>>()?, next_after }))
        },
        Err(error) => Err(failure_refusal(&error)),
    }
}

async fn archive(
    axum::extract::State(state): axum::extract::State<crate::state::AppState>,
    path: Result<axum::extract::Path<String>, axum::extract::rejection::PathRejection>,
) -> Result<axum::Json<SampleBody>, crate::rest::Refusal> {
    let axum::extract::Path(public_id) = path?;
    let public_id = crate::parse::parse!(public_id)?;

    let (cipher, indexes) = (state.cipher.as_ref(), state.indexes.as_ref());
    match scaffold::features::samples::archive(&state.database, cipher, indexes, public_id).await {
        Ok(scaffold::features::samples::ArchiveOutcome::Archived(sample)) => {
            Ok(axum::Json(sample_body(sample.into())?))
        },
        Ok(scaffold::features::samples::ArchiveOutcome::NotFound) => {
            Err(crate::failure::SampleRefusal::NotFound.into())
        },
        Ok(scaffold::features::samples::ArchiveOutcome::AlreadyArchived) => {
            Err(crate::failure::SampleRefusal::ArchivedAlready.into())
        },
        Err(error) => Err(failure_refusal(&error)),
    }
}

#[derive(serde::Serialize)]
struct SampleBody {
    public_id: String,
    non_empty_text: String,
    non_empty_bytea: String,
    positive_smallint: i16,
    positive_integer: i32,
    positive_bigint: String,
    non_negative_smallint: i16,
    non_negative_integer: i32,
    non_negative_bigint: String,
    tautology: bool,
    uuidv7: String,
    created_at: String,
    archived_at: Option<String>,
    secret: String,
    note: Option<String>,
}

#[derive(serde::Serialize)]
struct PageBody {
    samples: Vec<SampleBody>,
    next_after: Option<String>,
}

fn uuid_text(uuid: database::types::Uuidv7) -> String {
    uuid.hyphenated().to_string()
}

fn timestamp(at: time::OffsetDateTime) -> Result<String, crate::rest::Refusal> {
    let text = at
        .checked_to_offset(time::UtcOffset::UTC)
        .map(|utc| utc.format(&time::format_description::well_known::Rfc3339));
    match text {
        Some(Ok(text)) => Ok(text),
        Some(Err(error)) => {
            tracing::error!(%at, %error, "a time that RFC 3339 can't write");
            Err(crate::rest::Refusal::internal())
        },
        None => {
            tracing::error!(%at, "a time that UTC can't hold");
            Err(crate::rest::Refusal::internal())
        },
    }
}

fn sample_body(
    sample: scaffold::features::samples::Sample,
) -> Result<SampleBody, crate::rest::Refusal> {
    let scaffold::features::samples::Sample {
        public_id,
        created_at,
        archived_at,
        secret,
        note,
        values:
            database::queries::samples::NewSample {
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
        non_empty_bytea: base64::engine::general_purpose::STANDARD
            .encode(non_empty_bytea.into_vec()),
        positive_smallint: *positive_smallint,
        positive_integer: *positive_integer,
        positive_bigint: positive_bigint.to_string(),
        non_negative_smallint: *non_negative_smallint,
        non_negative_integer: *non_negative_integer,
        non_negative_bigint: non_negative_bigint.to_string(),
        tautology: *tautology,
        uuidv7: uuid_text(uuidv7),
        created_at: timestamp(created_at)?,
        archived_at: archived_at.map(timestamp).transpose()?,
        secret: secret.into_string(),
        note: note.map(database::types::NonEmptyText::into_string),
    })
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use seal::Open as _;
    const V7: &str = "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b";

    const V4: &str = "0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b";

    const SECRET: &str = "123.456.789-09";

    const NOTE: &str = "a note on the sample";

    fn taken() -> serde_json::Value {
        serde_json::json!({
            "non_empty_text": "a",
            "non_empty_bytea": "AA==",
            "positive_smallint": 32767,
            "positive_integer": i32::MAX,
            "positive_bigint": "1",
            "non_negative_smallint": 0,
            "non_negative_integer": 0,
            "non_negative_bigint": i64::MAX.to_string(),
            "tautology": true,
            "uuidv7": V7,
            "secret": SECRET,
            "note": NOTE,
        })
    }

    fn with(key: &str, value: serde_json::Value) -> serde_json::Value {
        let mut body = taken();
        body[key] = value;
        body
    }

    fn with_text(text: &str) -> serde_json::Value {
        let mut body = with("non_empty_text", serde_json::json!(text));
        body["secret"] = serde_json::json!(format!("the secret of {text}"));
        body
    }

    struct Answer {
        status: axum::http::StatusCode,
        location: Option<String>,
        body: serde_json::Value,
    }

    async fn send(
        served: &crate::testing::Served,
        request: axum::http::Request<axum::body::Body>,
    ) -> Answer {
        let response = served.rest(request).await;
        let status = response.status();
        let location = response.headers().get(axum::http::header::LOCATION);
        let location = location.map(|location| location.to_str().unwrap().to_owned());
        let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body = if body.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(&body).unwrap()
        };
        Answer { status, location, body }
    }

    fn post_json(
        uri: &str,
        body: impl Into<axum::body::Body>,
    ) -> axum::http::Request<axum::body::Body> {
        let request = axum::http::Request::post(uri)
            .header(axum::http::header::CONTENT_TYPE, "application/json");
        request.body(body.into()).unwrap()
    }

    async fn create(served: &crate::testing::Served, body: &serde_json::Value) -> Answer {
        send(served, post_json("/samples", serde_json::to_vec(body).unwrap())).await
    }

    async fn get(served: &crate::testing::Served, uri: &str) -> Answer {
        send(served, axum::http::Request::get(uri).body(axum::body::Body::empty()).unwrap()).await
    }

    async fn archive(served: &crate::testing::Served, public_id: &str) -> Answer {
        let uri = format!("/samples/{public_id}/archive");
        send(served, axum::http::Request::post(uri).body(axum::body::Body::empty()).unwrap()).await
    }

    fn message(text: &str) -> serde_json::Value {
        serde_json::json!({ "message": text })
    }

    async fn stored(
        client: &tokio_postgres::Client,
    ) -> Result<Vec<serde_json::Value>, tokio_postgres::Error> {
        let select = r#"
            SELECT jsonb_build_object(
                'public_id', public_id::text,
                'non_empty_text', non_empty_text::text,
                'non_empty_bytea', encode(non_empty_bytea::bytea, 'base64'),
                'positive_smallint', positive_smallint::smallint,
                'positive_integer', positive_integer::integer,
                'positive_bigint', positive_bigint::text,
                'non_negative_smallint', non_negative_smallint::smallint,
                'non_negative_integer', non_negative_integer::integer,
                'non_negative_bigint', non_negative_bigint::text,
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
                let mut sample: serde_json::Value =
                    serde_json::from_str(row.try_get::<_, &str>(0)?).unwrap();
                let (secret, note): (Vec<u8>, Option<Vec<u8>>) = (row.try_get(1)?, row.try_get(2)?);
                let sealed = (secret.as_slice(), note.as_deref());
                let cipher = seal::testing::cipher();
                let opened = cipher.open::<(
                    database::queries::samples::SecretClass,
                    database::queries::samples::NoteClass,
                ), _, _>(&sealed);
                let (secret, note): (String, Option<String>) = opened.unwrap();
                sample["secret"] = serde_json::json!(secret);
                sample["note"] = serde_json::json!(note);
                Ok(sample)
            })
            .collect()
    }

    #[tokio::test]
    async fn creates_gets_lists_and_archives_a_sample_once() {
        let served = crate::testing::Served::start().await.unwrap();
        let look = served.look().await.unwrap();

        let created = create(&served, &taken()).await;
        assert_eq!(created.status, axum::http::StatusCode::CREATED);
        let stored_once = stored(&look).await.unwrap();
        assert_eq!(stored_once, std::slice::from_ref(&created.body));
        let public_id = created.body["public_id"].as_str().unwrap();
        assert_eq!(created.location, Some(format!("/samples/{public_id}")));
        let mut values = created.body.clone();
        for made_by_the_server in ["public_id", "created_at", "archived_at"] {
            values.as_object_mut().unwrap().remove(made_by_the_server);
        }
        assert_eq!(values, taken());
        assert_eq!(created.body["archived_at"], serde_json::Value::Null);

        let got = get(&served, &format!("/samples/{public_id}")).await;
        assert_eq!((got.status, got.body), (axum::http::StatusCode::OK, created.body.clone()));
        let listed = get(&served, "/samples").await;
        let page = serde_json::json!({ "samples": [created.body], "next_after": null });
        assert_eq!((listed.status, listed.body), (axum::http::StatusCode::OK, page));

        let archived = archive(&served, public_id).await;
        assert_eq!(archived.status, axum::http::StatusCode::OK);
        assert_eq!(stored(&look).await.unwrap(), std::slice::from_ref(&archived.body));
        assert!(archived.body["archived_at"].is_string(), "{}", archived.body);
        let unarchived = with_key(&archived.body, "archived_at", serde_json::Value::Null);
        assert_eq!(unarchived, created.body);

        let again = archive(&served, public_id).await;
        let refusal = (axum::http::StatusCode::CONFLICT, message("the sample is archived already"));
        assert_eq!((again.status, again.body), refusal);
        assert_eq!(stored(&look).await.unwrap(), std::slice::from_ref(&archived.body));
        let got = get(&served, &format!("/samples/{public_id}")).await;
        assert_eq!(got.body, archived.body);
    }

    fn with_key(
        body: &serde_json::Value,
        key: &str,
        value: serde_json::Value,
    ) -> serde_json::Value {
        let mut body = body.clone();
        body[key] = value;
        body
    }

    #[tokio::test]
    async fn refuses_each_field_that_breaks_its_rule_and_writes_nothing() {
        let served = crate::testing::Served::start().await.unwrap();

        let refusals = [
            (with("non_empty_text", serde_json::json!("")), "non_empty_text is empty"),
            (
                with("non_empty_text", serde_json::json!("a\0b")),
                "non_empty_text holds a NUL character",
            ),
            (with("non_empty_bytea", serde_json::json!("")), "non_empty_bytea is empty"),
            (with("non_empty_bytea", serde_json::json!("AA")), "non_empty_bytea is not base64"),
            (with("non_empty_bytea", serde_json::json!("AA=")), "non_empty_bytea is not base64"),
            (with("non_empty_bytea", serde_json::json!("AA-_")), "non_empty_bytea is not base64"),
            (
                with("non_empty_bytea", serde_json::json!("not base64")),
                "non_empty_bytea is not base64",
            ),
            (with("positive_smallint", serde_json::json!(0)), "positive_smallint is not positive"),
            (with("positive_smallint", serde_json::json!(-1)), "positive_smallint is not positive"),
            (
                with("positive_smallint", serde_json::json!(32768)),
                "positive_smallint is out of a smallint's range",
            ),
            (
                with("positive_smallint", serde_json::json!(-32769)),
                "positive_smallint is out of a smallint's range",
            ),
            (with("positive_integer", serde_json::json!(0)), "positive_integer is not positive"),
            (
                with("positive_integer", serde_json::json!(i32::MIN)),
                "positive_integer is not positive",
            ),
            (with("positive_bigint", serde_json::json!("0")), "positive_bigint is not positive"),
            (
                with("positive_bigint", serde_json::json!(i64::MIN.to_string())),
                "positive_bigint is not positive",
            ),
            (
                with("positive_bigint", serde_json::json!("not a bigint")),
                "positive_bigint is not a bigint",
            ),
            (
                with("positive_bigint", serde_json::json!("9223372036854775808")),
                "positive_bigint is not a bigint",
            ),
            (
                with("non_negative_smallint", serde_json::json!(-1)),
                "non_negative_smallint is negative",
            ),
            (
                with("non_negative_smallint", serde_json::json!(32768)),
                "non_negative_smallint is out of a smallint's range",
            ),
            (
                with("non_negative_integer", serde_json::json!(-1)),
                "non_negative_integer is negative",
            ),
            (
                with("non_negative_bigint", serde_json::json!("-1")),
                "non_negative_bigint is negative",
            ),
            (
                with("non_negative_bigint", serde_json::json!("not a bigint")),
                "non_negative_bigint is not a bigint",
            ),
            (with("tautology", serde_json::json!(false)), "tautology is not true"),
            (with("secret", serde_json::json!("")), "secret is empty"),
            (with("secret", serde_json::json!("a\0b")), "secret holds a NUL character"),
            (with("note", serde_json::json!("")), "note is empty"),
            (with("note", serde_json::json!("a\0b")), "note holds a NUL character"),
            (with("uuidv7", serde_json::json!("")), "uuidv7 is not a uuid"),
            (with("uuidv7", serde_json::json!("0190a1b2-c3d4-7e5f-8a6b")), "uuidv7 is not a uuid"),
            (with("uuidv7", serde_json::json!(V4)), "uuidv7 is not a version 7 uuid"),
            (
                with("uuidv7", serde_json::json!("0190a1b2-c3d4-7e5f-ca6b-7c8d9e0f1a2b")),
                "uuidv7 is not a version 7 uuid",
            ),
        ];

        let mut wrong = Vec::new();
        for (index, (body, expected)) in refusals.iter().enumerate() {
            let answer = create(&served, body).await;
            let expected = (axum::http::StatusCode::UNPROCESSABLE_ENTITY, message(expected));
            if (answer.status, &answer.body) != (expected.0, &expected.1) {
                wrong.push(format!("{index}: {} {}, not {expected:?}", answer.status, answer.body));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        assert_eq!(
            stored(&served.look().await.unwrap()).await.unwrap(),
            Vec::<serde_json::Value>::new()
        );
    }

    #[tokio::test]
    async fn names_the_first_field_that_breaks_its_rule() {
        let served = crate::testing::Served::start().await.unwrap();

        let body = with_key(
            &with("positive_integer", serde_json::json!(0)),
            "tautology",
            serde_json::json!(false),
        );
        let answer = create(&served, &body).await;

        let refusal = (
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            message("positive_integer is not positive"),
        );
        assert_eq!((answer.status, answer.body), refusal);
    }

    #[tokio::test]
    async fn refuses_a_body_of_the_wrong_shape_naming_the_key_and_writes_nothing() {
        let served = crate::testing::Served::start().await.unwrap();
        let mut left_out = taken();
        left_out.as_object_mut().unwrap().remove("positive_integer");

        let shapes = [
            (left_out, "missing field `positive_integer`"),
            (with("positive_integer2", serde_json::json!(1)), "unknown field `positive_integer2`"),
            (
                with("positive_integer", serde_json::json!("1")),
                "positive_integer: invalid type: string",
            ),
            (
                with("positive_bigint", serde_json::json!(1)),
                "positive_bigint: invalid type: integer",
            ),
            (
                with("non_negative_bigint", serde_json::json!(0)),
                "non_negative_bigint: invalid type: integer",
            ),
            (
                with("positive_integer", serde_json::json!(2_147_483_648_i64)),
                "positive_integer: invalid value: integer",
            ),
            (
                with("positive_integer", serde_json::json!(1.5)),
                "positive_integer: invalid type: floating point",
            ),
            (
                with("non_empty_bytea", serde_json::json!([0])),
                "non_empty_bytea: invalid type: sequence",
            ),
            (with("tautology", serde_json::Value::Null), "tautology: invalid type: null"),
            (with("note", serde_json::json!(1)), "note: invalid type: integer"),
            (with("notes", serde_json::json!("a")), "unknown field `notes`"),
        ];
        for (body, expected) in shapes {
            let answer = create(&served, &body).await;
            assert_eq!(answer.status, axum::http::StatusCode::UNPROCESSABLE_ENTITY, "{expected}");
            let text = answer.body["message"].as_str().unwrap();
            assert!(text.contains(expected), "{text:?} says nothing of {expected:?}");
        }

        for text in ["{", "", "nope", "{\"positive_integer\": 1"] {
            let answer = send(&served, post_json("/samples", text)).await;
            assert_eq!(answer.status, axum::http::StatusCode::BAD_REQUEST, "{text:?}");
            assert!(answer.body["message"].is_string(), "{text:?}: {}", answer.body);
        }

        let untyped = serde_json::to_vec(&taken()).unwrap();
        let untyped =
            axum::http::Request::post("/samples").body(axum::body::Body::from(untyped)).unwrap();
        let answer = send(&served, untyped).await;
        assert_eq!(answer.status, axum::http::StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(answer.body["message"].is_string(), "{}", answer.body);

        assert_eq!(
            stored(&served.look().await.unwrap()).await.unwrap(),
            Vec::<serde_json::Value>::new()
        );
    }

    const BODY_MAX: usize = 64 * 1024;

    #[tokio::test]
    async fn takes_a_body_up_to_the_limit_and_refuses_one_past_it() {
        let served = crate::testing::Served::start().await.unwrap();
        let length = serde_json::to_vec(&taken()).unwrap().len();
        let text = "a".repeat(BODY_MAX - length + 1);
        let at_limit =
            serde_json::to_vec(&with("non_empty_text", serde_json::json!(text))).unwrap();
        assert_eq!(at_limit.len(), BODY_MAX);
        let past =
            serde_json::to_vec(&with("non_empty_text", serde_json::json!(format!("{text}a"))))
                .unwrap();
        assert_eq!(past.len(), BODY_MAX + 1);

        let sized = send(&served, post_json("/samples", past.clone())).await;
        let chunks = past
            .chunks(1024)
            .map(|chunk| Ok::<_, std::io::Error>(axum::body::Bytes::from(chunk.to_vec())));
        let streamed =
            axum::body::Body::from_stream(tokio_stream::iter(chunks.collect::<Vec<_>>()));
        let streamed = send(&served, post_json("/samples", streamed)).await;
        for answer in [sized, streamed] {
            assert_eq!(answer.status, axum::http::StatusCode::PAYLOAD_TOO_LARGE);
            assert!(answer.body["message"].is_string(), "{}", answer.body);
        }
        let look = served.look().await.unwrap();
        assert_eq!(stored(&look).await.unwrap(), Vec::<serde_json::Value>::new());

        let taken = send(&served, post_json("/samples", at_limit)).await;
        assert_eq!(taken.status, axum::http::StatusCode::CREATED);
        assert_eq!(stored(&look).await.unwrap(), [taken.body]);
    }

    #[tokio::test]
    async fn a_note_left_out_or_null_is_none() {
        let served = crate::testing::Served::start().await.unwrap();
        let look = served.look().await.unwrap();
        let mut left_out = with_text("left out");
        left_out.as_object_mut().unwrap().remove("note");
        let null = with_key(&with_text("null"), "note", serde_json::Value::Null);

        let mut created = Vec::new();
        for body in [left_out, null] {
            let answer = create(&served, &body).await;
            assert_eq!(
                (answer.status, &answer.body["note"]),
                (axum::http::StatusCode::CREATED, &serde_json::Value::Null)
            );
            created.push(answer.body);
        }
        assert_eq!(stored(&look).await.unwrap(), created);
        let nulls = "SELECT count(*) FROM samples WHERE note IS NULL";
        assert_eq!(look.query_one(nulls, &[]).await.unwrap().get::<_, i64>(0), 2);
    }

    #[tokio::test]
    async fn a_public_id_of_no_sample_is_not_found() {
        let served = crate::testing::Served::start().await.unwrap();

        let not_found =
            (axum::http::StatusCode::NOT_FOUND, message("no sample has that public_id"));
        let got = get(&served, &format!("/samples/{V7}")).await;
        assert_eq!((got.status, got.body), not_found);
        let archived = archive(&served, V7).await;
        assert_eq!((archived.status, archived.body), not_found);
        assert_eq!(
            stored(&served.look().await.unwrap()).await.unwrap(),
            Vec::<serde_json::Value>::new()
        );
    }

    #[tokio::test]
    async fn a_secret_that_another_sample_has_is_a_conflict() {
        let served = crate::testing::Served::start().await.unwrap();
        let look = served.look().await.unwrap();
        let first = create(&served, &with("secret", serde_json::json!("São Paulo"))).await;
        assert_eq!(first.status, axum::http::StatusCode::CREATED);

        let mut second = with("non_empty_text", serde_json::json!("b"));
        second["secret"] = serde_json::json!("SÃO PAULO");
        let refused = create(&served, &second).await;
        let refusal = (axum::http::StatusCode::CONFLICT, message("another sample has that secret"));
        assert_eq!((refused.status, refused.body), refusal);
        assert_eq!(stored(&look).await.unwrap(), [first.body]);
    }

    #[tokio::test]
    async fn lists_in_pages_that_each_start_where_the_last_left_off() {
        let served = crate::testing::Served::start().await.unwrap();
        let mut created = Vec::new();
        for text in ["a", "b", "c"] {
            created.push(create(&served, &with_text(text)).await.body);
        }
        created.sort_by(|left, right| left["public_id"].as_str().cmp(&right["public_id"].as_str()));

        let first = get(&served, "/samples?page_size=2").await;
        let expected =
            serde_json::json!({ "samples": created[..2], "next_after": created[1]["public_id"] });
        assert_eq!((first.status, &first.body), (axum::http::StatusCode::OK, &expected));
        let after = first.body["next_after"].as_str().unwrap();
        let second = get(&served, &format!("/samples?page_size=2&after={after}")).await;
        let expected = serde_json::json!({ "samples": created[2..], "next_after": null });
        assert_eq!((second.status, second.body), (axum::http::StatusCode::OK, expected));

        let all = serde_json::json!({ "samples": created, "next_after": null });
        for uri in ["/samples", "/samples?page_size=100", "/samples?page_size=3"] {
            let listed = get(&served, uri).await;
            assert_eq!((listed.status, &listed.body), (axum::http::StatusCode::OK, &all), "{uri}");
        }
    }

    #[tokio::test]
    async fn refuses_each_public_id_and_query_parameter_that_breaks_its_rule() {
        let served = crate::testing::Served::start().await.unwrap();
        let unprocessable = axum::http::StatusCode::UNPROCESSABLE_ENTITY;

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
        assert_eq!(
            stored(&served.look().await.unwrap()).await.unwrap(),
            Vec::<serde_json::Value>::new()
        );
    }

    #[tokio::test]
    async fn gives_each_time_in_utc_as_rfc_3339() {
        let served = crate::testing::Served::start().await.unwrap();
        let look = served.look().await.unwrap();
        let cases = [
            ("2099-11-08 10:02:56.123456-03", "2099-11-08T13:02:56.123456Z"),
            ("2099-11-08 13:02:56.1+00", "2099-11-08T13:02:56.1Z"),
            ("2099-11-08 13:02:56.000010+00", "2099-11-08T13:02:56.00001Z"),
            ("2099-11-08 13:02:56+00", "2099-11-08T13:02:56Z"),
        ];

        for (index, (archived_at, expected)) in cases.into_iter().enumerate() {
            let created = create(&served, &with_text(&format!("sample {index}"))).await.body;
            let public_id = created["public_id"].as_str().unwrap();
            let update = "UPDATE samples SET archived_at = $1::text::timestamptz \
                          WHERE public_id = $2::text::uuidv7";
            let updated = look.execute(update, &[&archived_at, &public_id]).await.unwrap();
            assert_eq!(updated, 1);

            let got = get(&served, &format!("/samples/{public_id}")).await;
            let expected = (
                axum::http::StatusCode::OK,
                with_key(&created, "archived_at", serde_json::json!(expected)),
            );
            assert_eq!((got.status, got.body), expected, "{archived_at}");
        }

        let year_zero = time::Date::from_calendar_date(0, time::Month::December, 31)
            .unwrap()
            .with_hms(23, 59, 59)
            .unwrap()
            .assume_utc();
        assert_eq!(
            crate::rest::samples::timestamp(year_zero).ok(),
            Some("0000-12-31T23:59:59Z".to_owned())
        );
        let before_zero = time::Date::from_calendar_date(-1, time::Month::December, 31)
            .unwrap()
            .with_hms(23, 59, 59)
            .unwrap()
            .assume_utc();
        assert!(crate::rest::samples::timestamp(before_zero).is_err());
    }

    #[tokio::test]
    async fn a_secret_that_doesnt_open_is_the_servers_failure() {
        let served = crate::testing::Served::start().await.unwrap();
        let mut grpc = crate::proto::samples_service_client::SamplesServiceClient::connect(
            served.grpc_url.clone(),
        )
        .await
        .unwrap();
        let created = create(&served, &taken()).await.body;
        let public_id = created["public_id"].as_str().unwrap();
        let flip = "UPDATE samples
                      SET secret = set_byte(secret::bytea, 20, get_byte(secret::bytea, 20) # 1)";
        served.look().await.unwrap().batch_execute(flip).await.unwrap();

        let got = get(&served, &format!("/samples/{public_id}")).await;
        assert_eq!(
            (got.status, got.body),
            (axum::http::StatusCode::INTERNAL_SERVER_ERROR, message("internal error"))
        );
        let request = crate::proto::GetSampleRequest { public_id: public_id.to_owned() };
        let status = grpc.get_sample(request).await.unwrap_err();
        assert_eq!((status.code(), status.message()), (tonic::Code::Internal, "internal error"));
    }

    #[tokio::test]
    async fn a_sample_made_over_either_transport_reads_back_over_the_other() {
        let served = crate::testing::Served::start().await.unwrap();
        let mut grpc = crate::proto::samples_service_client::SamplesServiceClient::connect(
            served.grpc_url.clone(),
        )
        .await
        .unwrap();
        let look = served.look().await.unwrap();

        let over_rest = create(&served, &taken()).await.body;
        let public_id = over_rest["public_id"].as_str().unwrap().to_owned();
        let request = crate::proto::GetSampleRequest { public_id };
        let read_over_grpc = grpc.get_sample(request).await.unwrap().into_inner().sample.unwrap();

        let request = crate::proto::CreateSampleRequest {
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

        let [first, second] = stored(&look).await.unwrap().try_into().unwrap();
        assert_eq!(over_rest, first);
        assert_eq!(
            (read_over_rest.status, read_over_rest.body),
            (axum::http::StatusCode::OK, second.clone())
        );
        assert_eq!(grpc_as_json(&read_over_grpc), first);
        assert_eq!(grpc_as_json(&over_grpc), second);
        assert_eq!(second["non_empty_bytea"], "AP8=");
        assert_eq!(
            (&first["secret"], &second["secret"]),
            (&serde_json::json!(SECRET), &serde_json::json!("São Paulo"))
        );
        assert_eq!(
            (&first["note"], &second["note"]),
            (&serde_json::json!(NOTE), &serde_json::Value::Null)
        );

        let request =
            || crate::proto::ArchiveSampleRequest { public_id: over_grpc.public_id.clone() };
        grpc.archive_sample(request()).await.unwrap();
        let refused = grpc.archive_sample(request()).await.unwrap_err();
        let over_rest = archive(&served, &over_grpc.public_id).await;
        assert_eq!(refused.code(), tonic::Code::FailedPrecondition);
        assert_eq!(
            (over_rest.status, over_rest.body),
            (axum::http::StatusCode::CONFLICT, message(refused.message()))
        );
    }

    fn grpc_as_json(sample: &crate::proto::Sample) -> serde_json::Value {
        let time = |at: Option<prost_types::Timestamp>| {
            at.map(|at| {
                let microseconds =
                    i128::from(at.seconds) * 1_000_000 + i128::from(at.nanos / 1_000);
                let at =
                    time::OffsetDateTime::from_unix_timestamp_nanos(microseconds * 1_000).unwrap();
                at.format(&time::format_description::well_known::Rfc3339).unwrap()
            })
        };
        let archived_at = match sample.archival {
            Some(crate::proto::sample::Archival::Active(())) => None,
            Some(crate::proto::sample::Archival::Archived(at)) => Some(at),
            None => panic!("sample archival unset: {sample:?}"),
        };
        serde_json::json!({
            "public_id": sample.public_id,
            "non_empty_text": sample.non_empty_text,
            "non_empty_bytea":
                base64::engine::general_purpose::STANDARD.encode(&sample.non_empty_bytea),
            "positive_smallint": sample.positive_smallint,
            "positive_integer": sample.positive_integer,
            "positive_bigint": sample.positive_bigint.to_string(),
            "non_negative_smallint": sample.non_negative_smallint,
            "non_negative_integer": sample.non_negative_integer,
            "non_negative_bigint": sample.non_negative_bigint.to_string(),
            "tautology": sample.tautology,
            "uuidv7": sample.uuidv7,
            "created_at": time(sample.created_at),
            "archived_at": time(archived_at),
            "secret": sample.secret,
            "note": sample.note,
        })
    }
}
