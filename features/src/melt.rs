use sha2::Digest as _;

pub const AMOUNT_MIN: u64 = 1;

pub const AMOUNT_MAX: u64 = 1_000_000;

pub const MILLISATOSHIS_PER_SATOSHI: u64 = 1_000;

const AMOUNT_MILLI_SATOSHIS_MIN: u64 = AMOUNT_MIN * MILLISATOSHIS_PER_SATOSHI;

const AMOUNT_MILLI_SATOSHIS_MAX: u64 = AMOUNT_MAX * MILLISATOSHIS_PER_SATOSHI;

pub const QUOTE_LIFE: std::time::Duration = std::time::Duration::from_secs(600);

pub const PENDING_SETTLE_AGE: std::time::Duration = std::time::Duration::from_secs(15);

pub const PENDING_SETTLE_BATCH_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(50).unwrap();

pub const FEE_RESERVE_MIN: u64 = 2;

pub const FEE_RESERVE_PERCENT_DIVISOR: u64 = 100;

const _: () = assert!(AMOUNT_MIN >= 1);
const _: () = assert!(AMOUNT_MIN <= AMOUNT_MAX);
const _: () = assert!(AMOUNT_MILLI_SATOSHIS_MIN == 1_000);
const _: () = assert!(AMOUNT_MILLI_SATOSHIS_MAX == 1_000_000_000);
const _: () = assert!(AMOUNT_MILLI_SATOSHIS_MAX <= i64::MAX.cast_unsigned());
const _: () = assert!(
    crate::keysets::ARRAY_LENGTH_MAX == 100
        && database::queries::proofs::BATCH_MAX.get() == 100
        && database::queries::melt_quotes::CHANGE_OUTPUTS_MAX == 100
);
const _: () = assert!(
    crate::keysets::ARRAY_LENGTH_MAX_USIZE <= database::queries::keysets::KEYSET_COUNT_MAX_USIZE
);

type KeysetLookupBatch = database::queries::NonEmptyBatch<
    database::queries::keysets::KeysetIdV2,
    { database::queries::keysets::KEYSET_COUNT_MAX_USIZE },
>;

#[must_use]
pub fn fee_reserve(amount: u64) -> u64 {
    amount.div_ceil(FEE_RESERVE_PERCENT_DIVISOR).max(FEE_RESERVE_MIN)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct MeltQuoteId(database::types::Uuidv7);

impl std::fmt::Debug for MeltQuoteId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("MeltQuoteId(..)")
    }
}

impl std::fmt::Display for MeltQuoteId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&*self.0, formatter)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidMeltQuoteId;

impl std::fmt::Display for InvalidMeltQuoteId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("is not a UUIDv7 melt quote identifier")
    }
}

impl std::error::Error for InvalidMeltQuoteId {}

impl std::str::FromStr for MeltQuoteId {
    type Err = InvalidMeltQuoteId;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let parsed = uuid::Uuid::parse_str(text).map_err(|_| InvalidMeltQuoteId)?;
        let uuidv7 = database::types::Uuidv7::try_from(parsed).map_err(|_| InvalidMeltQuoteId)?;
        Ok(Self(uuidv7))
    }
}

impl MeltQuoteId {
    #[must_use]
    pub fn digest(self) -> database::queries::mint_quotes::QuoteDigest {
        database::queries::mint_quotes::QuoteDigest::from_uuidv7(self.0)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MeltQuoteSnapshot {
    pub quote: database::queries::melt_quotes::MeltQuote,
    pub change: Vec<crate::swap::IssuedSignature>,
}

pub struct MeltQuoteWatch;

impl crate::watch::Watch for MeltQuoteWatch {
    const TOPIC: crate::watch::Topic = crate::watch::Topic::new("melt-quote");

    type Key = database::queries::mint_quotes::QuoteDigest;

    type Value = MeltQuoteSnapshot;

    fn key(text: &str) -> Option<Self::Key> {
        database::queries::mint_quotes::QuoteDigest::from_hex(text).ok()
    }

    fn format_key(key: &Self::Key) -> String {
        key.to_hex()
    }

    async fn read(
        connection: &mut database::ReadConnection<'_>,
        keys: &[Self::Key],
    ) -> Result<crate::watch::Values<Self>, database::Error> {
        assert!(keys.len() <= crate::watch::READ_KEYS_MAX, "{} quote digests", keys.len());
        let quotes = database::queries::melt_quotes::find_by_digests(connection, keys).await?;
        let paid_ids: Vec<database::types::MeltQuoteId> = quotes
            .iter()
            .filter(|quote| quote.paid_at().is_some())
            .map(database::queries::melt_quotes::MeltQuote::id)
            .collect();
        let mut change_by_quote: std::collections::HashMap<i64, Vec<crate::swap::IssuedSignature>> =
            std::collections::HashMap::with_capacity(paid_ids.len());
        let ordered =
            database::queries::blind_signatures::find_by_melt_quotes_ordered(connection, &paid_ids)
                .await?;
        for (quote_id, signature) in ordered {
            change_by_quote.entry(*quote_id).or_default().push(to_issued_signature(&signature));
        }
        let mut results = Vec::with_capacity(quotes.len());
        for quote in quotes {
            let version = crate::watch::Version::new(u64::from(quote.state_version()));
            let change = change_by_quote.remove(&*quote.id()).unwrap_or_default();
            results.push((
                quote.quote_digest(),
                crate::watch::Versioned { version, value: MeltQuoteSnapshot { quote, change } },
            ));
        }
        Ok(results)
    }

    fn is_last(value: &Self::Value) -> bool {
        value.quote.paid_at().is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PayRequested {
    pub quote_digest_hex: String,
    pub state_version: u32,
}

impl crate::outbox::Message for PayRequested {
    const ADDRESS: crate::outbox::Address = crate::outbox::Address::new("melt-pay-requested");

    const KIND: crate::outbox::Kind = crate::outbox::Kind::Lasting;

    const CONCURRENCY: crate::outbox::Concurrency = crate::outbox::Concurrency::concurrent(4);
}

pub const BLANK_OUTPUT_AMOUNT: u64 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlankOutputInput {
    pub keyset_id: cashu::KeysetId,
    pub blinded_message: cashu::Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteOption {
    Amountless { amount_milli_satoshis: u64 },
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum QuoteOutcome {
    Quoted { quote_id: MeltQuoteId, quote: Box<database::queries::melt_quotes::MeltQuote> },
    InvoiceUnreadable,
    AmountlessNotSupported,
    InvoiceAmountMismatch,
    AmountNotRepresentable,
    AmountOutOfRange,
    Expired,
    AlreadyPending,
    AlreadyPaid,
}

pub async fn quote(
    database: &database::Pool,
    unit: database::queries::keysets::MintUnit,
    raw_request: String,
    option: Option<QuoteOption>,
) -> Result<QuoteOutcome, database::Error> {
    let canonical = raw_request.trim().to_ascii_lowercase();
    let Ok(stored_request) = database::queries::mint_quotes::Bolt11Invoice::new(canonical) else {
        return Ok(QuoteOutcome::InvoiceUnreadable);
    };
    let parsed: lightning_invoice::Bolt11Invoice = match stored_request.as_str().parse() {
        Ok(invoice) => invoice,
        Err(_) => return Ok(QuoteOutcome::InvoiceUnreadable),
    };
    let (amount_satoshis, melt_request) =
        match (stored_request.into_kind(), parsed.amount_milli_satoshis(), option) {
            (
                database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(invoice),
                Some(amount_milli_satoshis),
                None,
            ) => {
                let amount_satoshis = amount_milli_satoshis.div_ceil(MILLISATOSHIS_PER_SATOSHI);
                if !(AMOUNT_MIN..=AMOUNT_MAX).contains(&amount_satoshis) {
                    return Ok(QuoteOutcome::AmountOutOfRange);
                }
                (amount_satoshis, database::queries::melt_quotes::MeltRequest::Fixed(invoice))
            },
            (database::queries::mint_quotes::Bolt11InvoiceKind::Amountless(_), None, None) => {
                return Ok(QuoteOutcome::AmountlessNotSupported);
            },
            (
                database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(_),
                Some(_),
                Some(QuoteOption::Amountless { .. }),
            ) => {
                return Ok(QuoteOutcome::InvoiceAmountMismatch);
            },
            (
                database::queries::mint_quotes::Bolt11InvoiceKind::Amountless(invoice),
                None,
                Some(QuoteOption::Amountless { amount_milli_satoshis }),
            ) => match unit {
                database::queries::keysets::MintUnit::Sat => {
                    if !(AMOUNT_MILLI_SATOSHIS_MIN..=AMOUNT_MILLI_SATOSHIS_MAX)
                        .contains(&amount_milli_satoshis)
                    {
                        return Ok(QuoteOutcome::AmountOutOfRange);
                    }
                    if !amount_milli_satoshis.is_multiple_of(MILLISATOSHIS_PER_SATOSHI) {
                        return Ok(QuoteOutcome::AmountNotRepresentable);
                    }
                    let amount_satoshis = amount_milli_satoshis / MILLISATOSHIS_PER_SATOSHI;
                    assert_eq!(amount_satoshis * MILLISATOSHIS_PER_SATOSHI, amount_milli_satoshis);
                    assert!((AMOUNT_MIN..=AMOUNT_MAX).contains(&amount_satoshis));
                    let amount_milli_satoshis_positive = i64::try_from(amount_milli_satoshis)
                        .ok()
                        .and_then(|value| database::types::PositiveBigint::try_from(value).ok())
                        .unwrap_or_else(|| {
                            unreachable!("AMOUNT_MILLI_SATOSHIS_MAX fits in PositiveBigint")
                        });
                    (
                        amount_satoshis,
                        database::queries::melt_quotes::MeltRequest::Amountless {
                            invoice,
                            amount_milli_satoshis: amount_milli_satoshis_positive,
                        },
                    )
                },
            },
            (database::queries::mint_quotes::Bolt11InvoiceKind::Fixed(_), None, _)
            | (database::queries::mint_quotes::Bolt11InvoiceKind::Amountless(_), Some(_), _) => {
                unreachable!(
                    "Bolt11Invoice kind agrees with lightning_invoice::Bolt11Invoice amount"
                );
            },
        };
    let amount_positive = i64::try_from(amount_satoshis)
        .ok()
        .and_then(|value| database::types::PositiveBigint::try_from(value).ok())
        .unwrap_or_else(|| unreachable!("AMOUNT_MIN..=AMOUNT_MAX fits in PositiveBigint"));
    let reserve_satoshis = fee_reserve(amount_satoshis);
    let reserve_non_negative = i64::try_from(reserve_satoshis)
        .ok()
        .and_then(|value| database::types::NonNegativeBigint::try_from(value).ok())
        .unwrap_or_else(|| unreachable!("fee_reserve for AMOUNT_MAX fits in NonNegativeBigint"));
    let Some(expires_since_epoch) = parsed.expires_at() else {
        return Ok(QuoteOutcome::InvoiceUnreadable);
    };
    let Ok(invoice_expiry_seconds) = i64::try_from(expires_since_epoch.as_secs()) else {
        return Ok(QuoteOutcome::InvoiceUnreadable);
    };
    let Ok(invoice_expires_at) = time::OffsetDateTime::from_unix_timestamp(invoice_expiry_seconds)
    else {
        return Ok(QuoteOutcome::InvoiceUnreadable);
    };
    let hash_slice: &[u8] = parsed.payment_hash().as_ref();
    let Ok(hash_bytes) = <[u8; database::queries::mint_quotes::DIGEST_BYTES]>::try_from(hash_slice)
    else {
        return Ok(QuoteOutcome::InvoiceUnreadable);
    };
    let payment_hash = database::queries::mint_quotes::PaymentHash::new(hash_bytes);

    database
        .write(async move |connection| {
            let now = connection.now().get();
            if invoice_expires_at <= now {
                return Ok(QuoteOutcome::Expired);
            }
            if let Some(existing) = database::queries::melt_quotes::find_active_by_payment_hash(
                connection,
                payment_hash,
            )
            .await?
            {
                return Ok(if existing.paid_at().is_some() {
                    QuoteOutcome::AlreadyPaid
                } else {
                    QuoteOutcome::AlreadyPending
                });
            }
            let quote_life_end = now + QUOTE_LIFE;
            let expires_at = invoice_expires_at.min(quote_life_end);
            let quote_id = MeltQuoteId(database::types::Uuidv7::new(connection.now()));
            let digest = quote_id.digest();
            let stored = database::queries::melt_quotes::create(
                connection,
                digest,
                unit,
                amount_positive,
                reserve_non_negative,
                &melt_request,
                payment_hash,
                expires_at,
            )
            .await?;
            Ok(QuoteOutcome::Quoted { quote_id, quote: Box::new(stored) })
        })
        .await
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum FindQuoteOutcome {
    Found(Box<MeltQuoteSnapshot>),
    NotFound,
}

pub async fn find_quote(
    database: &database::Pool,
    quote_id: MeltQuoteId,
) -> Result<FindQuoteOutcome, database::Error> {
    let digest = quote_id.digest();
    database
        .read(async move |connection| {
            let Some(quote) =
                database::queries::melt_quotes::find_by_digest(connection, digest).await?
            else {
                return Ok(FindQuoteOutcome::NotFound);
            };
            let change = if quote.paid_at().is_some() {
                database::queries::blind_signatures::find_by_melt_quote_ordered(
                    connection,
                    quote.id(),
                )
                .await?
                .iter()
                .map(to_issued_signature)
                .collect()
            } else {
                Vec::new()
            };
            Ok(FindQuoteOutcome::Found(Box::new(MeltQuoteSnapshot { quote, change })))
        })
        .await
}

pub async fn watch(
    database: &database::Pool,
    hub: &crate::watch::Hub<MeltQuoteWatch>,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
) -> Result<crate::watch::Opened<MeltQuoteWatch>, database::Error> {
    hub.open(database, quote_digest).await
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum MeltOutcome {
    Sent {
        quote: Box<database::queries::melt_quotes::MeltQuote>,
    },
    Replayed {
        quote: Box<database::queries::melt_quotes::MeltQuote>,
        change: Vec<crate::swap::IssuedSignature>,
    },
    NotFound,
    QuotePending,
    AlreadyPaid,
    Expired,
    EmptyInputs,
    MaxInputsExceeded,
    MaxOutputsExceeded,
    DuplicateInputs,
    DuplicateOutputs,
    UnknownKeyset,
    InactiveKeyset,
    MultipleUnits,
    UnitMismatch,
    Unbalanced,
    ProofVerificationFailed,
    AlreadySpent,
    ProofsPending,
    OutputsAlreadySigned,
    OutputsPending,
}

#[derive(Debug)]
pub enum MeltError {
    Database(database::Error),
    Derivation(crate::keysets::KeysetDerivationError),
    HashToCurve(cashu::HashToCurveError),
    CryptoCancelled(tokio::task::JoinError),
}

impl std::fmt::Display for MeltError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "melting proofs: {error}"),
            Self::Derivation(error) => std::fmt::Display::fmt(error, formatter),
            Self::HashToCurve(error) => std::fmt::Display::fmt(error, formatter),
            Self::CryptoCancelled(error) => {
                write!(formatter, "melt cryptography was cancelled: {error}")
            },
        }
    }
}

impl std::error::Error for MeltError {}

struct PreparedInput {
    amount: database::queries::Denomination,
    keyset_id: cashu::KeysetId,
    secret: database::queries::proofs::HashedProofSecret,
    signature: cashu::Point,
    witness: Option<database::queries::proofs::ProofWitness>,
}

struct PreparedMelt {
    prepared_inputs: Vec<PreparedInput>,
    hashed_secrets: crate::swap::QueryBatch<cashu::Point>,
    outputs: Vec<BlankOutputInput>,
    blinded_messages: crate::swap::QueryBatch<cashu::Point>,
    input_sum: u64,
    request_digest: database::queries::RequestDigest,
}

enum PrepareMeltOutcome {
    Prepared(PreparedMelt),
    Refused(MeltOutcome),
}

async fn resolve_input_keysets(
    database: &database::Pool,
    mint_keys: &crate::keysets::MintKeys,
    inputs: &[crate::swap::ProofInput],
) -> Result<
    std::collections::HashMap<database::queries::keysets::KeysetIdV2, crate::keysets::CachedKeyset>,
    database::Error,
> {
    let mut distinct_keyset_ids = Vec::new();
    let mut seen_keyset_ids = std::collections::HashSet::new();
    for input in inputs {
        if let Ok(keyset_id) = database::queries::keysets::KeysetIdV2::try_from(input.keyset_id)
            && seen_keyset_ids.insert(keyset_id)
        {
            distinct_keyset_ids.push(keyset_id);
        }
    }
    if distinct_keyset_ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let (cached, missing) = mint_keys.cached_metadata(&distinct_keyset_ids);
    if missing.is_empty() {
        return Ok(cached);
    }
    let missing = KeysetLookupBatch::try_from_vec(missing)
        .unwrap_or_else(|_| unreachable!("missing is a non-empty subset of distinct_keyset_ids"));
    let loaded = database
        .read(async move |connection| {
            database::queries::keysets::find_by_keyset_ids(connection, &missing).await
        })
        .await?;
    mint_keys.cache_metadata(&loaded);
    let (refreshed, _) = mint_keys.cached_metadata(&distinct_keyset_ids);
    Ok(refreshed)
}

fn prepare_and_verify_melt(
    mint_keys: &crate::keysets::MintKeys,
    input_keysets: &std::collections::HashMap<
        database::queries::keysets::KeysetIdV2,
        crate::keysets::CachedKeyset,
    >,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    quote_id_string: &str,
    inputs: Vec<crate::swap::ProofInput>,
    outputs: Vec<BlankOutputInput>,
    now_unix: i64,
) -> Result<PrepareMeltOutcome, MeltError> {
    let mut prepared_inputs = Vec::with_capacity(inputs.len());
    let mut hashed_secrets = Vec::with_capacity(inputs.len());
    let mut seen_inputs = std::collections::HashSet::with_capacity(inputs.len());
    let mut input_sum: u64 = 0;
    for input in inputs {
        let Some(next_sum) = input_sum.checked_add(input.amount.get()) else {
            return Ok(PrepareMeltOutcome::Refused(MeltOutcome::Unbalanced));
        };
        input_sum = next_sum;
        let hashed = database::queries::proofs::HashedProofSecret::new(input.secret)
            .map_err(MeltError::HashToCurve)?;
        let hashed_secret = hashed.hashed_secret();
        if !seen_inputs.insert(hashed_secret.to_compressed_bytes()) {
            return Ok(PrepareMeltOutcome::Refused(MeltOutcome::DuplicateInputs));
        }
        hashed_secrets.push(hashed_secret);
        prepared_inputs.push(PreparedInput {
            amount: input.amount,
            keyset_id: input.keyset_id,
            secret: hashed,
            signature: input.signature,
            witness: input.witness,
        });
    }

    let mut seen_outputs = std::collections::HashSet::with_capacity(outputs.len());
    let mut blinded_messages = Vec::with_capacity(outputs.len());
    for output in &outputs {
        if !seen_outputs.insert(output.blinded_message.to_compressed_bytes()) {
            return Ok(PrepareMeltOutcome::Refused(MeltOutcome::DuplicateOutputs));
        }
        blinded_messages.push(output.blinded_message);
    }

    let mut derived_cache: std::collections::HashMap<
        database::queries::keysets::KeysetIdV2,
        std::sync::Arc<crate::keysets::DerivedKeyset>,
    > = std::collections::HashMap::new();
    for prepared in &prepared_inputs {
        let Ok(keyset_id) = database::queries::keysets::KeysetIdV2::try_from(prepared.keyset_id)
        else {
            return Ok(PrepareMeltOutcome::Refused(MeltOutcome::UnknownKeyset));
        };
        let Some(cached_keyset) = input_keysets.get(&keyset_id) else {
            return Ok(PrepareMeltOutcome::Refused(MeltOutcome::UnknownKeyset));
        };
        let derived = match derived_cache.entry(keyset_id) {
            std::collections::hash_map::Entry::Occupied(occupied) => occupied.into_mut(),
            std::collections::hash_map::Entry::Vacant(vacant) => {
                let derived =
                    mint_keys.cached_keyset_for(cached_keyset).map_err(MeltError::Derivation)?;
                vacant.insert(derived)
            },
        };
        let secret_key = derived.secret_key(prepared.amount);
        let hashed_secret = prepared.secret.hashed_secret();
        if cashu::verify_point(
            secret_key,
            cashu::PointSignature { hashed_secret: &hashed_secret, signature: &prepared.signature },
        )
        .is_err()
        {
            return Ok(PrepareMeltOutcome::Refused(MeltOutcome::ProofVerificationFailed));
        }
    }

    let condition_inputs: Vec<cashu::SpendingConditionProofInput<'_>> = prepared_inputs
        .iter()
        .map(|prepared| cashu::SpendingConditionProofInput {
            secret: prepared.secret.secret().as_str(),
            signature: prepared.signature,
            witness: prepared.witness.as_ref().map(database::queries::proofs::ProofWitness::as_str),
        })
        .collect();
    let condition_outputs: Vec<cashu::SpendingConditionOutputInput> = outputs
        .iter()
        .map(|output| cashu::SpendingConditionOutputInput {
            amount: BLANK_OUTPUT_AMOUNT,
            blinded_message: output.blinded_message,
        })
        .collect();
    if cashu::verify_spending_conditions(
        &condition_inputs,
        cashu::SpendingConditionOperation::Melt {
            outputs: &condition_outputs,
            quote_id: quote_id_string,
        },
        now_unix,
    )
    .is_err()
    {
        return Ok(PrepareMeltOutcome::Refused(MeltOutcome::ProofVerificationFailed));
    }

    let hashed_secrets = crate::swap::QueryBatch::try_from_vec(hashed_secrets)
        .unwrap_or_else(|_| unreachable!("inputs length bounded by ARRAY_LENGTH_MAX"));
    let blinded_messages = crate::swap::QueryBatch::try_from_vec(blinded_messages)
        .unwrap_or_else(|_| unreachable!("outputs length bounded by ARRAY_LENGTH_MAX"));
    let request_digest = melt_request_digest(quote_digest, &prepared_inputs, &outputs);

    Ok(PrepareMeltOutcome::Prepared(PreparedMelt {
        prepared_inputs,
        hashed_secrets,
        outputs,
        blinded_messages,
        input_sum,
        request_digest,
    }))
}

pub async fn melt(
    database: &database::Pool,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    quote_id: MeltQuoteId,
    inputs: Vec<crate::swap::ProofInput>,
    outputs: Vec<BlankOutputInput>,
) -> Result<MeltOutcome, MeltError> {
    let max_items = usize::try_from(crate::keysets::ARRAY_LENGTH_MAX)
        .unwrap_or_else(|_| unreachable!("ARRAY_LENGTH_MAX fits in usize"));
    if inputs.is_empty() {
        return Ok(MeltOutcome::EmptyInputs);
    }
    if inputs.len() > max_items {
        return Ok(MeltOutcome::MaxInputsExceeded);
    }
    if outputs.len() > max_items {
        return Ok(MeltOutcome::MaxOutputsExceeded);
    }

    let input_keysets =
        resolve_input_keysets(database, mint_keys, &inputs).await.map_err(MeltError::Database)?;

    let quote_digest = quote_id.digest();
    let quote_id_string = quote_id.to_string();
    let now_unix = database.now().get().unix_timestamp();
    let keys = std::sync::Arc::clone(mint_keys);
    let prepared = crate::admins::off_the_workers(move || {
        prepare_and_verify_melt(
            &keys,
            &input_keysets,
            quote_digest,
            &quote_id_string,
            inputs,
            outputs,
            now_unix,
        )
    })
    .await
    .map_err(|cancelled| MeltError::CryptoCancelled(cancelled.0))??;

    let PreparedMelt {
        prepared_inputs,
        hashed_secrets,
        outputs,
        blinded_messages,
        input_sum,
        request_digest,
    } = match prepared {
        PrepareMeltOutcome::Prepared(prepared) => prepared,
        PrepareMeltOutcome::Refused(outcome) => return Ok(outcome),
    };

    let hashed_secrets_for_conflict = hashed_secrets.clone();
    let blinded_messages_for_conflict = blinded_messages.clone();
    let written = database
        .write(async move |connection| {
            melt_in_transaction(
                connection,
                quote_digest,
                request_digest,
                &prepared_inputs,
                &hashed_secrets,
                &outputs,
                &blinded_messages,
                input_sum,
            )
            .await
        })
        .await;

    let outcome = match written {
        Ok(outcome) => outcome,
        Err(error) => match error.unique_violation_constraint() {
            Some(database::queries::proofs::PRIMARY_KEY_CONSTRAINT) => {
                let conflict = database
                    .read(async move |connection| {
                        if let Some(replayed) =
                            try_melt_replay(connection, quote_digest, request_digest).await?
                        {
                            return Ok(replayed);
                        }
                        let existing = database::queries::proofs::find_by_hashed_secrets(
                            connection,
                            &hashed_secrets_for_conflict,
                        )
                        .await?;
                        let any_spent = existing.iter().any(|proof| {
                            matches!(
                                proof.state(),
                                database::queries::proofs::ProofState::Spent { .. }
                            )
                        });
                        if any_spent {
                            Ok(MeltOutcome::AlreadySpent)
                        } else {
                            Ok(MeltOutcome::ProofsPending)
                        }
                    })
                    .await
                    .map_err(MeltError::Database)?;
                return Ok(conflict);
            },
            Some(database::queries::melt_quotes::ACTIVE_PAYMENT_HASH_CONSTRAINT) => {
                let conflict = database
                    .read(async move |connection| {
                        if let Some(replayed) =
                            try_melt_replay(connection, quote_digest, request_digest).await?
                        {
                            return Ok(replayed);
                        }
                        let Some(quote) = database::queries::melt_quotes::find_by_digest(
                            connection,
                            quote_digest,
                        )
                        .await?
                        else {
                            return Ok(MeltOutcome::NotFound);
                        };
                        let Some(active) =
                            database::queries::melt_quotes::find_active_by_payment_hash(
                                connection,
                                quote.payment_hash(),
                            )
                            .await?
                        else {
                            return Ok(MeltOutcome::QuotePending);
                        };
                        if active.paid_at().is_some() {
                            Ok(MeltOutcome::AlreadyPaid)
                        } else {
                            Ok(MeltOutcome::QuotePending)
                        }
                    })
                    .await
                    .map_err(MeltError::Database)?;
                return Ok(conflict);
            },
            Some(database::queries::blind_signatures::BLINDED_MESSAGES_PRIMARY_KEY_CONSTRAINT) => {
                let conflict = database
                    .read(async move |connection| {
                        if let Some(replayed) =
                            try_melt_replay(connection, quote_digest, request_digest).await?
                        {
                            return Ok(replayed);
                        }
                        let existing_signatures =
                            database::queries::blind_signatures::find_by_blinded_messages(
                                connection,
                                &blinded_messages_for_conflict,
                            )
                            .await?;
                        if existing_signatures.is_empty() {
                            Ok(MeltOutcome::OutputsPending)
                        } else {
                            Ok(MeltOutcome::OutputsAlreadySigned)
                        }
                    })
                    .await
                    .map_err(MeltError::Database)?;
                return Ok(conflict);
            },
            _ => return Err(MeltError::Database(error)),
        },
    };

    Ok(outcome)
}

async fn try_melt_replay(
    connection: &mut database::ReadConnection<'_>,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    request_digest: database::queries::RequestDigest,
) -> Result<Option<MeltOutcome>, database::Error> {
    let Some(quote) =
        database::queries::melt_quotes::find_by_digest(connection, quote_digest).await?
    else {
        return Ok(None);
    };
    if quote.request_digest() != Some(request_digest) {
        return Ok(None);
    }
    if quote.paid_at().is_some() {
        let change =
            database::queries::blind_signatures::find_by_melt_quote_ordered(connection, quote.id())
                .await?;
        return Ok(Some(MeltOutcome::Replayed {
            quote: Box::new(quote),
            change: change.iter().map(to_issued_signature).collect(),
        }));
    }
    if quote.pending_at().is_some() {
        return Ok(Some(MeltOutcome::Sent { quote: Box::new(quote) }));
    }
    Ok(None)
}

async fn melt_in_transaction(
    connection: &mut database::WriteConnection<'_>,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    request_digest: database::queries::RequestDigest,
    prepared_inputs: &[PreparedInput],
    hashed_secrets: &crate::swap::QueryBatch<cashu::Point>,
    outputs: &[BlankOutputInput],
    blinded_messages: &crate::swap::QueryBatch<cashu::Point>,
    input_sum: u64,
) -> Result<MeltOutcome, database::Error> {
    let Some(quote) =
        database::queries::melt_quotes::find_by_digest_for_update(connection, quote_digest).await?
    else {
        return Ok(MeltOutcome::NotFound);
    };
    match quote.state() {
        database::queries::melt_quotes::MeltQuoteState::Unpaid => {},
        database::queries::melt_quotes::MeltQuoteState::Pending { .. } => {
            if quote.request_digest() == Some(request_digest) {
                return Ok(MeltOutcome::Sent { quote: Box::new(quote) });
            }
            return Ok(MeltOutcome::QuotePending);
        },
        database::queries::melt_quotes::MeltQuoteState::Paid { .. } => {
            if quote.request_digest() == Some(request_digest) {
                let change = database::queries::blind_signatures::find_by_melt_quote_ordered(
                    connection,
                    quote.id(),
                )
                .await?;
                return Ok(MeltOutcome::Replayed {
                    quote: Box::new(quote),
                    change: change.iter().map(to_issued_signature).collect(),
                });
            }
            return Ok(MeltOutcome::AlreadyPaid);
        },
    }
    if quote.expires_at() <= connection.now().get() {
        return Ok(MeltOutcome::Expired);
    }
    if let Some(active) = database::queries::melt_quotes::find_active_by_payment_hash(
        connection,
        quote.payment_hash(),
    )
    .await?
    {
        return Ok(if active.paid_at().is_some() {
            MeltOutcome::AlreadyPaid
        } else {
            MeltOutcome::QuotePending
        });
    }

    let keyset_rows = database::queries::keysets::list(connection).await?;
    let by_keyset_id: std::collections::HashMap<_, _> =
        keyset_rows.iter().map(|row| (row.keyset_id(), row)).collect();

    let mut input_fees = Vec::with_capacity(prepared_inputs.len());
    let mut input_unit: Option<database::queries::keysets::MintUnit> = None;
    let mut new_pending_proofs = Vec::with_capacity(prepared_inputs.len());
    for prepared in prepared_inputs {
        let Ok(keyset_id) = database::queries::keysets::KeysetIdV2::try_from(prepared.keyset_id)
        else {
            return Ok(MeltOutcome::UnknownKeyset);
        };
        let Some(&keyset_row) = by_keyset_id.get(&keyset_id) else {
            return Ok(MeltOutcome::UnknownKeyset);
        };
        if let Some(first_unit) = input_unit {
            if keyset_row.unit() != first_unit {
                return Ok(MeltOutcome::MultipleUnits);
            }
        } else {
            input_unit = Some(keyset_row.unit());
        }
        input_fees.push(keyset_row.input_fee_parts_per_thousand().get());
        new_pending_proofs.push(database::queries::proofs::NewSpentProof {
            secret: prepared.secret.clone(),
            keyset_row_id: keyset_row.id(),
            amount: prepared.amount,
            signature: prepared.signature,
            witness: prepared.witness.clone(),
        });
    }
    if input_unit != Some(quote.unit()) {
        return Ok(MeltOutcome::UnitMismatch);
    }

    let mut output_unit: Option<database::queries::keysets::MintUnit> = None;
    let mut new_change_outputs = Vec::with_capacity(outputs.len());
    for (index, output) in outputs.iter().enumerate() {
        let Ok(keyset_id) = database::queries::keysets::KeysetIdV2::try_from(output.keyset_id)
        else {
            return Ok(MeltOutcome::UnknownKeyset);
        };
        let Some(&keyset_row) = by_keyset_id.get(&keyset_id) else {
            return Ok(MeltOutcome::UnknownKeyset);
        };
        if !keyset_row.is_active() {
            return Ok(MeltOutcome::InactiveKeyset);
        }
        if let Some(first_unit) = output_unit {
            if keyset_row.unit() != first_unit {
                return Ok(MeltOutcome::MultipleUnits);
            }
        } else {
            output_unit = Some(keyset_row.unit());
        }
        let slot = u16::try_from(index + 1)
            .unwrap_or_else(|_| unreachable!("outputs length <= 100 fits in u16"));
        new_change_outputs.push(database::queries::melt_quotes::NewChangeOutput {
            slot,
            blinded_message: output.blinded_message,
            keyset_row_id: keyset_row.id(),
        });
    }
    if let Some(unit) = output_unit
        && unit != quote.unit()
    {
        return Ok(MeltOutcome::UnitMismatch);
    }

    let Ok(input_fee) = cashu::input_fee(&input_fees) else {
        return Ok(MeltOutcome::Unbalanced);
    };
    let Some(required) = quote
        .amount()
        .checked_add(quote.fee_reserve())
        .and_then(|subtotal| subtotal.checked_add(input_fee))
    else {
        return Ok(MeltOutcome::Unbalanced);
    };
    if input_sum < required {
        return Ok(MeltOutcome::Unbalanced);
    }

    let existing_proofs =
        database::queries::proofs::find_by_hashed_secrets(connection, hashed_secrets).await?;
    if !existing_proofs.is_empty() {
        let any_spent = existing_proofs.iter().any(|proof| {
            matches!(proof.state(), database::queries::proofs::ProofState::Spent { .. })
        });
        return Ok(if any_spent { MeltOutcome::AlreadySpent } else { MeltOutcome::ProofsPending });
    }

    let existing_signatures =
        database::queries::blind_signatures::find_by_blinded_messages(connection, blinded_messages)
            .await?;
    if !existing_signatures.is_empty() {
        return Ok(MeltOutcome::OutputsAlreadySigned);
    }
    let existing_change = database::queries::melt_quotes::find_change_outputs_by_blinded_messages(
        connection,
        blinded_messages,
    )
    .await?;
    if !existing_change.is_empty() {
        return Ok(MeltOutcome::OutputsPending);
    }

    let next_state_version = quote
        .state_version()
        .checked_add(1)
        .unwrap_or_else(|| unreachable!("state_version fits in u32"));
    let outgoing = crate::outbox::Outgoing::new(&PayRequested {
        quote_digest_hex: quote_digest.to_hex(),
        state_version: next_state_version,
    })
    .unwrap_or_else(|error| unreachable!("PayRequested is small valid JSON: {error}"));
    let pay_message_id = crate::outbox::send(connection, &outgoing).await?;
    let pending_quote = database::queries::melt_quotes::mark_pending(
        connection,
        &quote,
        pay_message_id,
        Some(request_digest),
    )
    .await?
    .unwrap_or_else(|| unreachable!("FOR UPDATE lock holds unpaid quote at state_version"));
    assert_eq!(pending_quote.state_version(), next_state_version);
    new_pending_proofs
        .sort_unstable_by_key(|proof| proof.secret.hashed_secret().to_compressed_bytes());
    database::queries::proofs::insert_pending(connection, pending_quote.id(), &new_pending_proofs)
        .await?;
    database::queries::proofs::bump_state_versions(connection, hashed_secrets).await?;
    crate::watch::changed_many::<crate::swap::ProofStateWatch>(connection, hashed_secrets).await?;
    if !new_change_outputs.is_empty() {
        new_change_outputs
            .sort_unstable_by_key(|output| output.blinded_message.to_compressed_bytes());
        database::queries::melt_quotes::insert_change_outputs(
            connection,
            pending_quote.id(),
            &new_change_outputs,
        )
        .await?;
    }
    crate::watch::changed::<MeltQuoteWatch>(connection, &quote_digest).await?;

    Ok(MeltOutcome::Sent { quote: Box::new(pending_quote) })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingPayment {
    pub quote_digest: database::queries::mint_quotes::QuoteDigest,
    pub request: database::queries::melt_quotes::MeltRequest,
    pub payment_hash: database::queries::mint_quotes::PaymentHash,
    pub fee_reserve: u64,
    pub pending_at: time::OffsetDateTime,
    pub state_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum PendingPaymentOutcome {
    Pending(PendingPayment),
    NotPending,
    NotFound,
}

pub async fn pending_payment(
    database: &database::Pool,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    expected_state_version: u32,
) -> Result<PendingPaymentOutcome, database::Error> {
    database
        .read(async move |connection| {
            let Some(quote) =
                database::queries::melt_quotes::find_by_digest(connection, quote_digest).await?
            else {
                return Ok(PendingPaymentOutcome::NotFound);
            };
            let database::queries::melt_quotes::MeltQuoteState::Pending { pending_at, .. } =
                quote.state()
            else {
                return Ok(PendingPaymentOutcome::NotPending);
            };
            if quote.state_version() != expected_state_version {
                return Ok(PendingPaymentOutcome::NotPending);
            }
            Ok(PendingPaymentOutcome::Pending(PendingPayment {
                quote_digest: quote.quote_digest(),
                request: quote.melt_request().clone(),
                payment_hash: quote.payment_hash(),
                fee_reserve: quote.fee_reserve(),
                pending_at,
                state_version: quote.state_version(),
            }))
        })
        .await
}

pub async fn stale_pending_melts(
    database: &database::Pool,
    minimum_age: std::time::Duration,
    limit: std::num::NonZeroU16,
) -> Result<Vec<PendingPayment>, database::Error> {
    database
        .read(async move |connection| {
            let before = connection.now().get() - minimum_age;
            let quotes =
                database::queries::melt_quotes::list_pending_older_than(connection, before, limit)
                    .await?;
            Ok(quotes
                .into_iter()
                .map(|quote| {
                    let database::queries::melt_quotes::MeltQuoteState::Pending {
                        pending_at, ..
                    } = quote.state()
                    else {
                        unreachable!("list_pending_older_than returns only pending melts");
                    };
                    PendingPayment {
                        quote_digest: quote.quote_digest(),
                        request: quote.melt_request().clone(),
                        payment_hash: quote.payment_hash(),
                        fee_reserve: quote.fee_reserve(),
                        pending_at,
                        state_version: quote.state_version(),
                    }
                })
                .collect())
        })
        .await
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum SettleOutcome {
    Settled { quote: Box<database::queries::melt_quotes::MeltQuote>, change_count: usize },
    AlreadySettled,
    NotPending,
    NotFound,
    PreimageMismatch,
}

#[derive(Debug)]
pub enum SettleError {
    Database(database::Error),
    Derivation(crate::keysets::KeysetDerivationError),
    Dleq(cashu::DleqError),
    CryptoCancelled(tokio::task::JoinError),
}

impl std::fmt::Display for SettleError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "settling melt quote: {error}"),
            Self::Derivation(error) => std::fmt::Display::fmt(error, formatter),
            Self::Dleq(error) => std::fmt::Display::fmt(error, formatter),
            Self::CryptoCancelled(error) => {
                write!(formatter, "melt settlement cryptography was cancelled: {error}")
            },
        }
    }
}

impl std::error::Error for SettleError {}

struct ChangeOutputToSign {
    keyset: database::queries::keysets::Keyset,
    blinded_message: cashu::Point,
    denomination: database::queries::Denomination,
}

struct SettlePlan {
    expected_state_version: u32,
    pending_proofs_count: usize,
    blank_outputs_count: Option<std::num::NonZeroUsize>,
    latest_seen_at: time::OffsetDateTime,
    spent_hashed_secrets: Vec<cashu::Point>,
    change_to_sign: Vec<ChangeOutputToSign>,
}

enum SettlePreflight {
    Ready(SettlePlan),
    Early(SettleOutcome),
}

pub async fn settled(
    database: &database::Pool,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    preimage: database::queries::melt_quotes::PaymentPreimage,
    fee_paid_satoshis: u64,
) -> Result<SettleOutcome, SettleError> {
    let preflight = database
        .read(async move |connection| {
            settle_preflight(connection, quote_digest, preimage, fee_paid_satoshis).await
        })
        .await
        .map_err(SettleError::Database)?;

    let SettlePlan {
        expected_state_version,
        pending_proofs_count,
        blank_outputs_count,
        latest_seen_at,
        spent_hashed_secrets,
        change_to_sign,
    } = match preflight {
        SettlePreflight::Ready(plan) => plan,
        SettlePreflight::Early(outcome) => return Ok(outcome),
    };

    let change_batch = if change_to_sign.is_empty() {
        None
    } else {
        let keys = std::sync::Arc::clone(mint_keys);
        let change_signatures =
            crate::admins::off_the_workers(move || sign_change_outputs(&keys, change_to_sign))
                .await
                .map_err(|cancelled| SettleError::CryptoCancelled(cancelled.0))??;
        let batch = database::queries::NonEmptyBatch::try_from_vec(change_signatures)
            .unwrap_or_else(|_| {
                unreachable!("change_signatures is non-empty and <= CHANGE_OUTPUTS_MAX")
            });
        Some(batch)
    };

    database
        .write(async move |connection| {
            settle_commit(
                connection,
                quote_digest,
                preimage,
                fee_paid_satoshis,
                expected_state_version,
                pending_proofs_count,
                blank_outputs_count,
                latest_seen_at,
                &spent_hashed_secrets,
                change_batch.as_ref(),
            )
            .await
        })
        .await
        .map_err(SettleError::Database)
}

async fn settle_preflight(
    connection: &mut database::ReadConnection<'_>,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    preimage: database::queries::melt_quotes::PaymentPreimage,
    fee_paid_satoshis: u64,
) -> Result<SettlePreflight, database::Error> {
    let Some(quote) =
        database::queries::melt_quotes::find_by_digest(connection, quote_digest).await?
    else {
        return Ok(SettlePreflight::Early(SettleOutcome::NotFound));
    };
    match quote.state() {
        database::queries::melt_quotes::MeltQuoteState::Pending { .. } => {},
        database::queries::melt_quotes::MeltQuoteState::Paid { .. } => {
            return Ok(SettlePreflight::Early(SettleOutcome::AlreadySettled));
        },
        database::queries::melt_quotes::MeltQuoteState::Unpaid => {
            return Ok(SettlePreflight::Early(SettleOutcome::NotPending));
        },
    }
    if !preimage.matches(quote.payment_hash()) {
        return Ok(SettlePreflight::Early(SettleOutcome::PreimageMismatch));
    }

    let pending_proofs =
        database::queries::proofs::find_by_melt_quote(connection, quote.id()).await?;
    assert!(!pending_proofs.is_empty(), "a pending melt quote always holds its pending proofs");
    let keyset_rows = database::queries::keysets::list(connection).await?;
    let by_row_id: std::collections::HashMap<i32, database::queries::keysets::Keyset> =
        keyset_rows.into_iter().map(|row| (*row.id(), row)).collect();

    let mut input_total: u64 = 0;
    let mut input_fees = Vec::with_capacity(pending_proofs.len());
    let mut latest_seen_at = pending_proofs[0].seen_at();
    let mut spent_hashed_secrets = Vec::with_capacity(pending_proofs.len());
    for proof in &pending_proofs {
        input_total = input_total
            .checked_add(proof.amount().get())
            .unwrap_or_else(|| unreachable!("stored pending proof sum fits in u64"));
        let keyset = by_row_id
            .get(&*proof.keyset_row_id())
            .unwrap_or_else(|| unreachable!("FK enforces proof keyset exists"));
        input_fees.push(keyset.input_fee_parts_per_thousand().get());
        latest_seen_at = latest_seen_at.max(proof.seen_at());
        spent_hashed_secrets.push(proof.hashed_secret());
    }
    let input_fee = cashu::input_fee(&input_fees)
        .unwrap_or_else(|_| unreachable!("stored input fee sum fits in u64"));

    let change_satoshis = input_total
        .saturating_sub(input_fee)
        .saturating_sub(quote.amount())
        .saturating_sub(fee_paid_satoshis);
    let blank_outputs =
        database::queries::melt_quotes::find_change_outputs_by_melt_quote(connection, quote.id())
            .await?;

    let parts = decompose_change(change_satoshis);
    let skip = parts.len().saturating_sub(blank_outputs.len());
    let mut change_to_sign = Vec::with_capacity(blank_outputs.len().min(parts.len()));
    for (output, amount) in blank_outputs.iter().zip(parts.into_iter().skip(skip)) {
        let keyset = *by_row_id
            .get(&*output.keyset_row_id())
            .unwrap_or_else(|| unreachable!("FK enforces blank output keyset exists"));
        let denomination = database::queries::Denomination::new(amount)
            .unwrap_or_else(|_| unreachable!("decompose_change yields denominations"));
        change_to_sign.push(ChangeOutputToSign {
            keyset,
            blinded_message: output.blinded_message(),
            denomination,
        });
    }

    Ok(SettlePreflight::Ready(SettlePlan {
        expected_state_version: quote.state_version(),
        pending_proofs_count: pending_proofs.len(),
        blank_outputs_count: std::num::NonZeroUsize::new(blank_outputs.len()),
        latest_seen_at,
        spent_hashed_secrets,
        change_to_sign,
    }))
}

fn sign_change_outputs(
    mint_keys: &crate::keysets::MintKeys,
    change_to_sign: Vec<ChangeOutputToSign>,
) -> Result<Vec<database::queries::blind_signatures::NewBlindSignature>, SettleError> {
    let mut derived_cache: std::collections::HashMap<
        database::queries::keysets::KeysetIdV2,
        std::sync::Arc<crate::keysets::DerivedKeyset>,
    > = std::collections::HashMap::new();
    let mut change_signatures = Vec::with_capacity(change_to_sign.len());
    for item in change_to_sign {
        let derived = match derived_cache.entry(item.keyset.keyset_id()) {
            std::collections::hash_map::Entry::Occupied(occupied) => occupied.into_mut(),
            std::collections::hash_map::Entry::Vacant(vacant) => {
                let derived =
                    mint_keys.keyset_for(&item.keyset).map_err(SettleError::Derivation)?;
                vacant.insert(derived)
            },
        };
        let signed = cashu::sign_with_dleq_with_keypair(
            derived.keypair(item.denomination),
            &item.blinded_message,
        )
        .map_err(SettleError::Dleq)?;
        change_signatures.push(
            database::queries::blind_signatures::NewBlindSignature::for_melt_change(
                &item.keyset,
                item.blinded_message,
                item.denomination,
                signed,
            ),
        );
    }
    change_signatures
        .sort_unstable_by_key(|signature| signature.blinded_message().to_compressed_bytes());
    Ok(change_signatures)
}

async fn settle_commit(
    connection: &mut database::WriteConnection<'_>,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    preimage: database::queries::melt_quotes::PaymentPreimage,
    fee_paid_satoshis: u64,
    expected_state_version: u32,
    pending_proofs_count: usize,
    blank_outputs_count: Option<std::num::NonZeroUsize>,
    latest_seen_at: time::OffsetDateTime,
    spent_hashed_secrets: &[cashu::Point],
    change_batch: Option<
        &crate::swap::SwapBatch<database::queries::blind_signatures::NewBlindSignature>,
    >,
) -> Result<SettleOutcome, database::Error> {
    let Some(quote) =
        database::queries::melt_quotes::find_by_digest_for_update(connection, quote_digest).await?
    else {
        return Ok(SettleOutcome::NotFound);
    };
    match quote.state() {
        database::queries::melt_quotes::MeltQuoteState::Pending { .. } => {
            if quote.state_version() != expected_state_version {
                return Ok(SettleOutcome::NotPending);
            }
        },
        database::queries::melt_quotes::MeltQuoteState::Paid { .. } => {
            return Ok(SettleOutcome::AlreadySettled);
        },
        database::queries::melt_quotes::MeltQuoteState::Unpaid => {
            return Ok(SettleOutcome::NotPending);
        },
    }

    let change_count = change_batch.map_or(0, |batch| batch.len());
    if let Some(change_batch) = change_batch {
        database::queries::blind_signatures::insert_batch(
            connection,
            change_batch,
            database::queries::blind_signatures::SignatureQuote::Melt(quote.id()),
            None,
        )
        .await?;
    }
    if let Some(blank_outputs_count) = blank_outputs_count {
        let keep_slots = u16::try_from(change_count)
            .unwrap_or_else(|_| unreachable!("change_count <= CHANGE_OUTPUTS_MAX"));
        let deleted_unused = database::queries::melt_quotes::delete_change_outputs_after_slot(
            connection,
            quote.id(),
            keep_slots,
        )
        .await?;
        assert!(deleted_unused <= blank_outputs_count.get());
    }

    let now = connection.now().get();
    let spent_at = now.max(latest_seen_at);
    database::queries::proofs::mark_spent_by_melt_quote(
        connection,
        quote.id(),
        spent_at,
        pending_proofs_count,
    )
    .await?;
    database::queries::proofs::bump_state_versions(connection, spent_hashed_secrets).await?;
    crate::watch::changed_many::<crate::swap::ProofStateWatch>(connection, spent_hashed_secrets)
        .await?;

    match fee_paid_satoshis.saturating_sub(quote.fee_reserve()) {
        0 => {},
        excess => {
            tracing::error!(
                melt_quote_id = *quote.id(),
                fee_paid_satoshis,
                fee_reserve = quote.fee_reserve(),
                excess,
                "lightning node reported fee_paid above fee_reserve"
            );
        },
    }
    let recorded_fee_non_negative = i64::try_from(fee_paid_satoshis)
        .ok()
        .and_then(|value| database::types::NonNegativeBigint::try_from(value).ok())
        .unwrap_or_else(|| unreachable!("fee_paid_satoshis fits in NonNegativeBigint"));
    let paid_quote = database::queries::melt_quotes::mark_paid(
        connection,
        &quote,
        recorded_fee_non_negative,
        preimage,
    )
    .await?
    .unwrap_or_else(|| unreachable!("FOR UPDATE lock holds pending quote at state_version"));
    crate::watch::changed::<MeltQuoteWatch>(connection, &quote_digest).await?;

    Ok(SettleOutcome::Settled { quote: Box::new(paid_quote), change_count })
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum FailOutcome {
    Failed { quote: Box<database::queries::melt_quotes::MeltQuote> },
    DispatchInProgress,
    AlreadyPaid,
    NotPending,
    NotFound,
}

pub async fn failed(
    database: &database::Pool,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    expected_state_version: u32,
) -> Result<FailOutcome, database::Error> {
    fail_quote(database, quote_digest, expected_state_version, false).await
}

pub async fn reconcile_failed(
    database: &database::Pool,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    expected_state_version: u32,
) -> Result<FailOutcome, database::Error> {
    fail_quote(database, quote_digest, expected_state_version, true).await
}

async fn fail_quote(
    database: &database::Pool,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    expected_state_version: u32,
    check_outbox_live: bool,
) -> Result<FailOutcome, database::Error> {
    database
        .write(async move |connection| {
            let Some(quote) =
                database::queries::melt_quotes::find_by_digest_for_update(connection, quote_digest)
                    .await?
            else {
                return Ok(FailOutcome::NotFound);
            };
            let pay_message_id = match quote.state() {
                database::queries::melt_quotes::MeltQuoteState::Paid { .. } => {
                    return Ok(FailOutcome::AlreadyPaid);
                },
                database::queries::melt_quotes::MeltQuoteState::Unpaid => {
                    return Ok(FailOutcome::NotPending);
                },
                database::queries::melt_quotes::MeltQuoteState::Pending {
                    pay_message_id, ..
                } => pay_message_id,
            };
            if quote.state_version() != expected_state_version {
                return Ok(FailOutcome::NotPending);
            }
            if check_outbox_live
                && database::queries::outbox::is_live(connection, pay_message_id).await?
            {
                return Ok(FailOutcome::DispatchInProgress);
            }
            let pending_proofs =
                database::queries::proofs::find_by_melt_quote(connection, quote.id()).await?;
            let deleted_proofs =
                database::queries::proofs::delete_pending_by_melt_quote(connection, quote.id())
                    .await?;
            assert_eq!(deleted_proofs, pending_proofs.len());
            assert!(deleted_proofs > 0, "a pending melt quote holds at least one pending proof");
            let failed_hashed_secrets: Vec<cashu::Point> = pending_proofs
                .iter()
                .map(database::queries::proofs::StoredProof::hashed_secret)
                .collect();
            database::queries::proofs::bump_state_versions(connection, &failed_hashed_secrets)
                .await?;
            crate::watch::changed_many::<crate::swap::ProofStateWatch>(
                connection,
                &failed_hashed_secrets,
            )
            .await?;
            let deleted_change =
                database::queries::melt_quotes::delete_change_outputs(connection, quote.id())
                    .await?;
            assert!(
                deleted_change <= usize::from(database::queries::melt_quotes::CHANGE_OUTPUTS_MAX)
            );
            let unpaid_quote = database::queries::melt_quotes::clear_pending(connection, &quote)
                .await?
                .unwrap_or_else(|| {
                    unreachable!("FOR UPDATE lock holds pending quote at state_version")
                });
            crate::watch::changed::<MeltQuoteWatch>(connection, &quote_digest).await?;
            Ok(FailOutcome::Failed { quote: Box::new(unpaid_quote) })
        })
        .await
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingMeltsPage {
    pub melts: Vec<database::queries::melt_quotes::MeltQuote>,
    pub next_after: Option<database::queries::melt_quotes::PendingMeltCursor>,
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum ListPendingMeltsOutcome {
    Listed(PendingMeltsPage),
    NoSession,
    MustChangePassword,
    Forbidden,
}

pub async fn list_pending_melts(
    database: &database::Pool,
    token: &crate::admin_sessions::Token,
    after: Option<database::queries::melt_quotes::PendingMeltCursor>,
) -> Result<ListPendingMeltsOutcome, database::Error> {
    let digest = token.digest();
    database
        .write(async move |connection| {
            let Some(admin) = crate::admin_sessions::authenticated(connection, &digest).await?
            else {
                return Ok(ListPendingMeltsOutcome::NoSession);
            };
            let permission = crate::admin_permissions::Permission::LIST_PENDING_MELTS;
            match crate::admin_permissions::checked(connection, &admin, permission).await? {
                crate::admin_permissions::Checked::Permitted => {},
                crate::admin_permissions::Checked::Forbidden => {
                    return Ok(ListPendingMeltsOutcome::Forbidden);
                },
                crate::admin_permissions::Checked::MustChangePassword => {
                    return Ok(ListPendingMeltsOutcome::MustChangePassword);
                },
            }
            let page = database::queries::melt_quotes::list_pending_page(connection, after).await?;
            let next_after = page.more_after().map(|quote| {
                let database::queries::melt_quotes::MeltQuoteState::Pending { pending_at, .. } =
                    quote.state()
                else {
                    unreachable!("pending page only returns pending melts");
                };
                let id = database::types::PositiveBigint::try_from(*quote.id())
                    .unwrap_or_else(|_| unreachable!("identity id is positive"));
                database::queries::melt_quotes::PendingMeltCursor { pending_at, id }
            });
            Ok(ListPendingMeltsOutcome::Listed(PendingMeltsPage {
                melts: page.into_rows(),
                next_after,
            }))
        })
        .await
}

fn melt_request_digest(
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    prepared_inputs: &[PreparedInput],
    outputs: &[BlankOutputInput],
) -> database::queries::RequestDigest {
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"cashu-mint:nut19:melt:v1");
    hasher.update(quote_digest.to_hex().as_bytes());
    let input_count = u32::try_from(prepared_inputs.len())
        .unwrap_or_else(|_| unreachable!("prepared_inputs length fits in u32"));
    hasher.update(input_count.to_be_bytes());
    for prepared in prepared_inputs {
        let keyset_bytes = prepared.keyset_id.as_bytes();
        let keyset_length = u32::try_from(keyset_bytes.len())
            .unwrap_or_else(|_| unreachable!("keyset id length fits in u32"));
        hasher.update(keyset_length.to_be_bytes());
        hasher.update(keyset_bytes);
        hasher.update(prepared.amount.get().to_be_bytes());
        hasher.update(prepared.secret.hashed_secret().to_compressed_bytes());
        hasher.update(prepared.signature.to_compressed_bytes());
    }
    let output_count =
        u32::try_from(outputs.len()).unwrap_or_else(|_| unreachable!("outputs length fits in u32"));
    hasher.update(output_count.to_be_bytes());
    for output in outputs {
        let keyset_bytes = output.keyset_id.as_bytes();
        let keyset_length = u32::try_from(keyset_bytes.len())
            .unwrap_or_else(|_| unreachable!("keyset id length fits in u32"));
        hasher.update(keyset_length.to_be_bytes());
        hasher.update(keyset_bytes);
        hasher.update(BLANK_OUTPUT_AMOUNT.to_be_bytes());
        hasher.update(output.blinded_message.to_compressed_bytes());
    }
    database::queries::RequestDigest::new(hasher.finalize().into())
}

fn to_issued_signature(
    signature: &database::queries::blind_signatures::StoredBlindSignature,
) -> crate::swap::IssuedSignature {
    crate::swap::IssuedSignature {
        amount: signature.amount(),
        keyset_id: signature.keyset_id(),
        blinded_signature: signature.blinded_signature(),
        dleq: signature.dleq(),
    }
}

fn decompose_change(amount: u64) -> Vec<u64> {
    let max_denomination = 1_u64 << (crate::keysets::DENOMINATION_COUNT - 1);
    let max_count = amount / max_denomination;
    assert!(
        max_count <= u64::from(crate::keysets::ARRAY_LENGTH_MAX),
        "change amount {amount} exceeds maximum possible melt input sum"
    );
    let max_count = usize::try_from(max_count)
        .unwrap_or_else(|_| unreachable!("max_count is bounded by ARRAY_LENGTH_MAX"));
    let remaining = amount % max_denomination;
    let mut parts: Vec<u64> = cashu::decompose_power_of_two(remaining)
        .into_iter()
        .map(std::num::NonZeroU64::get)
        .collect();
    parts.extend(std::iter::repeat_n(max_denomination, max_count));
    parts
}

#[cfg(test)]
mod tests {
    use bitcoin::hashes::Hash as _;

    const WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(10);

    async fn setup(
        pool_size: u16,
    ) -> (
        database::testing::TestDatabase,
        database::Pool,
        std::sync::Arc<crate::keysets::MintKeys>,
        database::queries::keysets::ActiveKeyset,
    ) {
        let test_database = database::testing::test_database().await;
        let wait = database::WaitTimeout::new(WAIT_MAX).unwrap();
        let pool = database::testing::pool(
            test_database.url(),
            std::num::NonZeroU16::new(pool_size).unwrap(),
            wait,
        )
        .unwrap();
        let mint_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let booted =
            database::within(database::Budget::of(1), crate::keysets::boot(&pool, &mint_keys))
                .await
                .unwrap();
        let crate::keysets::BootOutcome::CreatedInitial(keyset) = booted else {
            panic!("expected CreatedInitial, got {booted:?}");
        };
        (test_database, pool, mint_keys, keyset)
    }

    fn signed_invoice(
        amount_milli_satoshis: Option<u64>,
        preimage: database::queries::melt_quotes::PaymentPreimage,
        timestamp_seconds: u64,
        expiry_seconds: u64,
    ) -> String {
        let secp = bitcoin::secp256k1::Secp256k1::new();
        let secret_key = bitcoin::secp256k1::SecretKey::from_slice(&[0x33; 32]).unwrap();
        let payment_hash =
            bitcoin::hashes::sha256::Hash::from_slice(preimage.payment_hash().as_bytes()).unwrap();
        let mut builder =
            lightning_invoice::InvoiceBuilder::new(lightning_invoice::Currency::Regtest)
                .description("melt test".to_owned())
                .payment_hash(payment_hash)
                .payment_secret(lightning_invoice::PaymentSecret([0x55; 32]))
                .duration_since_epoch(std::time::Duration::from_secs(timestamp_seconds))
                .expiry_time(std::time::Duration::from_secs(expiry_seconds))
                .min_final_cltv_expiry_delta(144);
        if let Some(amount) = amount_milli_satoshis {
            builder = builder.amount_milli_satoshis(amount);
        }
        builder
            .build_signed(|hash| secp.sign_ecdsa_recoverable(hash, &secret_key))
            .unwrap()
            .to_string()
    }

    fn make_proof(
        mint_keys: &crate::keysets::MintKeys,
        keyset: &database::queries::keysets::ActiveKeyset,
        amount: u64,
        label: &str,
    ) -> crate::swap::ProofInput {
        let derived = mint_keys.active_keyset_for(keyset).unwrap();
        let amount = database::queries::Denomination::new(amount).unwrap();
        let secret_key = derived.secret_key(amount);
        let secret_text = format!("melt-proof-secret-{label}");
        let secret = database::queries::proofs::ProofSecret::try_from(secret_text.clone()).unwrap();
        let hashed_secret = cashu::hash_to_curve(secret_text.as_bytes()).unwrap();
        let signature = cashu::sign(secret_key, &hashed_secret);
        crate::swap::ProofInput {
            amount,
            keyset_id: keyset.keyset_id().get(),
            secret,
            signature,
            witness: None,
        }
    }

    fn make_blank_output(
        keyset_id: cashu::KeysetId,
        label: &str,
    ) -> (crate::melt::BlankOutputInput, String, cashu::Scalar) {
        let secret = format!("melt-change-secret-{label}");
        let mut bytes = [0_u8; 32];
        for (slot, byte) in bytes.iter_mut().zip(label.as_bytes().iter().cycle()) {
            *slot = byte.wrapping_add(19);
        }
        bytes[0] |= 1;
        let blinding = cashu::Scalar::from_bytes(&bytes).unwrap();
        let blinded_message = cashu::blind(secret.as_bytes(), &blinding).unwrap();
        (crate::melt::BlankOutputInput { keyset_id, blinded_message }, secret, blinding)
    }

    #[tokio::test]
    async fn quote_validates_invoices_and_melt_handles_change_dleq_failure_and_pending_outputs() {
        let (_test_database, pool, mint_keys, keyset) = setup(2).await;
        let future_seconds: u64 = 2_000_000_000;
        let past_seconds: u64 = 1_700_000_000;

        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x12; 32]);
        let amountless = signed_invoice(None, preimage, future_seconds, 3600);
        let expired = signed_invoice(Some(10_000), preimage, past_seconds, 60);
        let too_large = signed_invoice(Some(2_000_000_000), preimage, future_seconds, 3600);

        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    "not-an-invoice".to_owned(),
                    None,
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::InvoiceUnreadable
        );
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    amountless,
                    None,
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::AmountlessNotSupported
        );
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    expired,
                    None,
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::Expired
        );
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    too_large,
                    None,
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::AmountOutOfRange
        );

        let valid = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                valid.clone(),
                None,
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };
        assert_eq!(quote.amount(), 10);
        assert_eq!(quote.fee_reserve(), 2);
        assert_eq!(quote.expires_at(), quote.created_at() + crate::melt::QUOTE_LIFE);
        assert_eq!(crate::melt::fee_reserve(1), 2);
        assert_eq!(crate::melt::fee_reserve(200), 2);
        assert_eq!(crate::melt::fee_reserve(201), 3);
        assert_eq!(format!("{quote_id:?}"), "MeltQuoteId(..)");
        assert_eq!(quote_id.to_string().parse::<crate::melt::MeltQuoteId>(), Ok(quote_id));
        assert_eq!(
            crate::melt::InvalidMeltQuoteId.to_string(),
            "is not a UUIDv7 melt quote identifier"
        );
        assert!(!<crate::melt::MeltQuoteWatch as crate::watch::Watch>::is_last(
            &crate::melt::MeltQuoteSnapshot { quote: (*quote).clone(), change: Vec::new() }
        ));

        let proof_16 = make_proof(&mint_keys, &keyset, 16, "main-16");
        let (blank_a, secret_a, blinding_a) =
            make_blank_output(keyset.keyset_id().get(), "blank-a");
        let (blank_b, secret_b, blinding_b) =
            make_blank_output(keyset.keyset_id().get(), "blank-b");
        let (blank_c, _, _) = make_blank_output(keyset.keyset_id().get(), "blank-c");

        let sent = database::within(
            database::Budget::of(1),
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_id,
                vec![proof_16.clone()],
                vec![blank_a, blank_b, blank_c],
            ),
        )
        .await
        .unwrap();
        let crate::melt::MeltOutcome::Sent { quote: pending_quote } = sent else {
            panic!("expected Sent, got {sent:?}");
        };
        assert_eq!(pending_quote.state_version(), 1);
        assert!(!<crate::melt::MeltQuoteWatch as crate::watch::Watch>::is_last(
            &crate::melt::MeltQuoteSnapshot { quote: (*pending_quote).clone(), change: Vec::new() }
        ));
        assert!(matches!(
            database::within(
                database::Budget::of(1),
                crate::melt::pending_payment(&pool, quote_id.digest(), 1),
            )
            .await
            .unwrap(),
            crate::melt::PendingPaymentOutcome::Pending(_)
        ));
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::pending_payment(&pool, quote_id.digest(), 0),
            )
            .await
            .unwrap(),
            crate::melt::PendingPaymentOutcome::NotPending
        );
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    valid.clone(),
                    None
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::AlreadyPending
        );

        let swap_collision = database::within(
            database::Budget::of(2),
            crate::swap::swap(
                &pool,
                &mint_keys,
                crate::swap::SwapBatch::try_from_vec(vec![make_proof(
                    &mint_keys, &keyset, 4, "swap-4",
                )])
                .unwrap(),
                crate::swap::SwapBatch::try_from_vec(vec![crate::swap::BlindedMessageInput {
                    amount: database::queries::Denomination::new(4).unwrap(),
                    keyset_id: keyset.keyset_id().get(),
                    blinded_message: blank_a.blinded_message,
                }])
                .unwrap(),
            ),
        )
        .await
        .unwrap();
        assert_eq!(swap_collision, crate::swap::SwapOutcome::OutputsPending);

        let wrong_preimage = database::queries::melt_quotes::PaymentPreimage::new([0xff; 32]);
        let mismatched = database::within(
            database::Budget::of(1),
            crate::melt::settled(&pool, &mint_keys, quote_id.digest(), wrong_preimage, 0),
        )
        .await
        .unwrap();
        assert_eq!(mismatched, crate::melt::SettleOutcome::PreimageMismatch);

        let failed = database::within(
            database::Budget::of(1),
            crate::melt::failed(&pool, quote_id.digest(), pending_quote.state_version()),
        )
        .await
        .unwrap();
        let crate::melt::FailOutcome::Failed { quote: unpaid_again } = failed else {
            panic!("expected Failed, got {failed:?}");
        };
        assert_eq!(unpaid_again.state_version(), 2);
        assert_eq!(unpaid_again.state(), database::queries::melt_quotes::MeltQuoteState::Unpaid);

        let sent_again = database::within(
            database::Budget::of(1),
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_id,
                vec![proof_16],
                vec![blank_a, blank_b, blank_c],
            ),
        )
        .await
        .unwrap();
        let crate::melt::MeltOutcome::Sent { quote: pending_again } = sent_again else {
            panic!("expected second Sent after failure, got {sent_again:?}");
        };
        assert_eq!(pending_again.state_version(), 3);

        let stale_fail = database::within(
            database::Budget::of(1),
            crate::melt::failed(&pool, quote_id.digest(), pending_quote.state_version()),
        )
        .await
        .unwrap();
        assert_eq!(stale_fail, crate::melt::FailOutcome::NotPending);

        let settled = database::within(
            database::Budget::of(2),
            crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 0),
        )
        .await
        .unwrap();
        let crate::melt::SettleOutcome::Settled { quote: paid, change_count } = settled else {
            panic!("expected Settled, got {settled:?}");
        };
        assert!(matches!(
            paid.state(),
            database::queries::melt_quotes::MeltQuoteState::Paid { .. }
        ));
        assert_eq!(paid.state_version(), 4);
        assert_eq!(change_count, 2);

        let crate::melt::FindQuoteOutcome::Found(snapshot) =
            database::within(database::Budget::of(1), crate::melt::find_quote(&pool, quote_id))
                .await
                .unwrap()
        else {
            panic!("expected Found");
        };
        assert!(<crate::melt::MeltQuoteWatch as crate::watch::Watch>::is_last(&snapshot));
        let watched = pool
            .read(async move |connection| {
                <crate::melt::MeltQuoteWatch as crate::watch::Watch>::read(
                    connection,
                    &[quote_id.digest()],
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(watched.len(), 1);
        assert_eq!(watched[0].1.value.change.len(), 2);
        let remaining_blank_c = pool
            .read(async move |connection| {
                database::queries::melt_quotes::find_change_outputs_by_blinded_messages(
                    connection,
                    &[blank_c.blinded_message],
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(remaining_blank_c, Vec::new());
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(&pool, database::queries::keysets::MintUnit::Sat, valid, None),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::AlreadyPaid
        );
        assert_eq!(snapshot.change.len(), 2);
        assert_eq!(snapshot.change[0].amount.get() + snapshot.change[1].amount.get(), 6);
        let derived = mint_keys.active_keyset_for(&keyset).unwrap();
        for (signature, (blank, secret, blinding)) in snapshot
            .change
            .iter()
            .zip([(blank_a, secret_a, blinding_a), (blank_b, secret_b, blinding_b)])
        {
            let secret_key = derived.secret_key(signature.amount);
            let public_key = secret_key.public_key();
            assert!(
                cashu::verify_dleq_blind_signature(
                    cashu::BlindSignature {
                        mint_public_key: &public_key,
                        blinded_message: &blank.blinded_message,
                        blinded_signature: &signature.blinded_signature,
                    },
                    &signature.dleq,
                )
                .is_ok()
            );
            let unblinded =
                cashu::unblind(&signature.blinded_signature, &blinding, &public_key).unwrap();
            assert!(cashu::verify(secret_key, secret.as_bytes(), &unblinded).is_ok());
        }
    }

    #[tokio::test]
    async fn concurrent_melts_of_the_same_proof_allow_only_one_winner() {
        const WORKERS: usize = 8;
        let (_test_database, pool, mint_keys, keyset) = setup(8).await;
        let future_seconds: u64 = 2_000_000_000;
        let shared_proof = make_proof(&mint_keys, &keyset, 16, "race-proof");

        let mut quote_ids = Vec::with_capacity(WORKERS);
        for index in 0..WORKERS {
            let mut bytes = [0_u8; 32];
            bytes[0] = u8::try_from(index + 1).unwrap();
            let preimage = database::queries::melt_quotes::PaymentPreimage::new(bytes);
            let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
            let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
                database::Budget::of(1),
                crate::melt::quote(&pool, database::queries::keysets::MintUnit::Sat, invoice, None),
            )
            .await
            .unwrap() else {
                panic!("expected Quoted");
            };
            quote_ids.push(quote_id);
        }

        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(WORKERS));
        let mut handles = Vec::with_capacity(WORKERS);
        for quote_id in quote_ids {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let proof = shared_proof.clone();
            let barrier = std::sync::Arc::clone(&barrier);
            handles.push(tokio::spawn(async move {
                barrier.wait().await;
                database::within(
                    database::Budget::of(2),
                    crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof], Vec::new()),
                )
                .await
                .unwrap()
            }));
        }

        let mut sent = 0_usize;
        let mut rejected = 0_usize;
        for handle in handles {
            match handle.await.unwrap() {
                crate::melt::MeltOutcome::Sent { .. } => sent += 1,
                crate::melt::MeltOutcome::ProofsPending
                | crate::melt::MeltOutcome::AlreadySpent => {
                    rejected += 1;
                },
                other => panic!("unexpected concurrent melt outcome: {other:?}"),
            }
        }
        assert_eq!(sent, 1);
        assert_eq!(rejected, WORKERS - 1);
    }

    #[test]
    fn decompose_change_caps_denominations_at_keyset_maximum() {
        let max_denomination = 1_u64 << (crate::keysets::DENOMINATION_COUNT - 1);
        let parts = crate::melt::decompose_change(max_denomination * 2 + 5);
        assert_eq!(parts, vec![1, 4, max_denomination, max_denomination]);
        assert!(parts.iter().all(|part| *part <= max_denomination));
        assert_eq!(crate::melt::decompose_change(max_denomination), vec![max_denomination]);
        assert_eq!(crate::melt::decompose_change(0), Vec::<u64>::new());
    }

    #[tokio::test]
    async fn melt_bounds_balance_cold_cache_short_expiry_and_stale_age() {
        let test_database = database::testing::test_database().await;
        let now = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(1_900_000_000));
        let clock = {
            let now = std::sync::Arc::clone(&now);
            std::sync::Arc::new(move || {
                time::OffsetDateTime::from_unix_timestamp(
                    now.load(std::sync::atomic::Ordering::SeqCst),
                )
                .unwrap()
            })
        };
        let wait = database::WaitTimeout::new(WAIT_MAX).unwrap();
        let pool = database::testing::pool_with_clock(
            test_database.url(),
            std::num::NonZeroU16::new(2).unwrap(),
            wait,
            clock,
        )
        .unwrap();
        let mint_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let crate::keysets::BootOutcome::CreatedInitial(keyset) =
            database::within(database::Budget::of(1), crate::keysets::boot(&pool, &mint_keys))
                .await
                .unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x41; 32]);
        let short_invoice = signed_invoice(Some(10_000), preimage, 1_900_000_000, 120);
        let crate::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                short_invoice,
                None,
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };
        assert_eq!(quote.expires_at(), quote.created_at() + time::Duration::seconds(120));

        let proof_8 = make_proof(&mint_keys, &keyset, 8, "bounds-8");
        let proof_4 = make_proof(&mint_keys, &keyset, 4, "bounds-4");
        let (blank, _, _) = make_blank_output(keyset.keyset_id().get(), "bounds-blank");

        assert_eq!(
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_8.clone(); 102], Vec::new())
                .await
                .unwrap(),
            crate::melt::MeltOutcome::MaxInputsExceeded
        );
        assert_eq!(
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_8.clone(); 100], Vec::new())
                .await
                .unwrap(),
            crate::melt::MeltOutcome::DuplicateInputs
        );
        assert_eq!(
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_id,
                vec![proof_8.clone()],
                vec![blank; 102],
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::MaxOutputsExceeded
        );
        assert_eq!(
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_id,
                vec![proof_8.clone()],
                vec![blank; 100],
            )
            .await
            .unwrap(),
            crate::melt::MeltOutcome::DuplicateOutputs
        );

        let cold_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let mut forged = proof_8.clone();
        forged.signature = cashu::hash_to_curve(b"forged-cold-signature").unwrap();
        assert_eq!(
            crate::melt::melt(&pool, &cold_keys, quote_id, vec![forged], Vec::new()).await.unwrap(),
            crate::melt::MeltOutcome::ProofVerificationFailed
        );

        assert_eq!(
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_8.clone()], Vec::new())
                .await
                .unwrap(),
            crate::melt::MeltOutcome::Unbalanced
        );

        let sent =
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_8, proof_4], vec![blank])
                .await
                .unwrap();
        assert!(matches!(sent, crate::melt::MeltOutcome::Sent { .. }));

        let limit = std::num::NonZeroU16::new(10).unwrap();
        now.store(1_900_000_010, std::sync::atomic::Ordering::SeqCst);
        let too_young =
            crate::melt::stale_pending_melts(&pool, std::time::Duration::from_secs(15), limit)
                .await
                .unwrap();
        assert_eq!(too_young, Vec::new());

        now.store(1_900_000_020, std::sync::atomic::Ordering::SeqCst);
        let stale =
            crate::melt::stale_pending_melts(&pool, std::time::Duration::from_secs(15), limit)
                .await
                .unwrap();
        assert_eq!(stale.len(), 1);
        assert_eq!(stale[0].quote_digest, quote_id.digest());

        let settled =
            crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 2).await.unwrap();
        assert!(matches!(settled, crate::melt::SettleOutcome::Settled { change_count: 0, .. }));
        let unused = pool
            .read(async move |connection| {
                database::queries::melt_quotes::find_change_outputs_by_blinded_messages(
                    connection,
                    &[blank.blinded_message],
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(unused, Vec::new());
    }

    async fn wait_for_peer_lock(client: &tokio_postgres::Client) {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let waiting: i64 = client
                .query_one(
                    "SELECT count(*) FROM pg_stat_activity
                     WHERE datname = current_database()
                       AND pid <> pg_backend_pid()
                       AND wait_event_type = 'Lock'",
                    &[],
                )
                .await
                .unwrap()
                .get(0);
            if waiting > 0 {
                return;
            }
            assert!(tokio::time::Instant::now() < deadline, "peer never blocked on lock");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn melt_unique_violation_races_classify_proofs_payment_hash_and_outputs() {
        let (test_database, pool, mint_keys, keyset) = setup(4).await;
        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let connection_task = tokio::spawn(async move {
            connection.await.unwrap();
        });
        let future_seconds: u64 = 2_000_000_000;

        for (index, spent, expected) in [
            (0_u8, true, crate::melt::MeltOutcome::AlreadySpent),
            (1_u8, false, crate::melt::MeltOutcome::ProofsPending),
        ] {
            let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x50 + index; 32]);
            let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
            let crate::melt::QuoteOutcome::Quoted { quote_id, .. } =
                crate::melt::quote(&pool, database::queries::keysets::MintUnit::Sat, invoice, None)
                    .await
                    .unwrap()
            else {
                panic!("expected Quoted");
            };
            let proof = make_proof(&mint_keys, &keyset, 16, &format!("race-proof-{index}"));
            let secret_text = proof.secret.as_str().to_owned();
            let hashed_secret =
                database::queries::proofs::HashedProofSecret::new(proof.secret.clone())
                    .unwrap()
                    .hashed_secret();

            client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
            if spent {
                client
                    .execute(
                        "INSERT INTO proofs (
                           hashed_secret, keyset_id, amount, secret, signature, seen_at, spent_at
                         ) VALUES ($1::bytea, $2, 16, $3::text, $4::bytea, now(), now())",
                        &[
                            &hashed_secret.to_compressed_bytes().as_slice(),
                            &*keyset.id(),
                            &secret_text,
                            &proof.signature.to_compressed_bytes().as_slice(),
                        ],
                    )
                    .await
                    .unwrap();
            } else {
                let holder_quote_id: i64 = client
                    .query_one(
                        "INSERT INTO melt_quotes (
                           quote_sha256, unit, amount, fee_reserve, request, payment_hash,
                           created_at, expires_at, state_version
                         ) VALUES ($1::bytea, 'sat', 10, 2, 'lnbc100n1p0held', $2::bytea,
                           now(), now() + INTERVAL '10 minutes', 0)
                         RETURNING id",
                        &[&[0x60 + index; 32].as_slice(), &[0x70 + index; 32].as_slice()],
                    )
                    .await
                    .unwrap()
                    .get(0);
                client
                    .execute(
                        "INSERT INTO proofs (
                           hashed_secret, keyset_id, amount, secret, signature, seen_at,
                           spent_at, melt_quote_id
                         ) VALUES ($1::bytea, $2, 16, $3::text, $4::bytea, now(), NULL, $5)",
                        &[
                            &hashed_secret.to_compressed_bytes().as_slice(),
                            &*keyset.id(),
                            &secret_text,
                            &proof.signature.to_compressed_bytes().as_slice(),
                            &holder_quote_id,
                        ],
                    )
                    .await
                    .unwrap();
            }
            let task = tokio::spawn({
                let pool = pool.clone();
                let mint_keys = std::sync::Arc::clone(&mint_keys);
                async move {
                    crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof], Vec::new()).await
                }
            });
            wait_for_peer_lock(&client).await;
            client.batch_execute("COMMIT").await.unwrap();
            assert_eq!(task.await.unwrap().unwrap(), expected);
        }

        for (index, paid, expected) in [
            (0_u8, false, crate::melt::MeltOutcome::QuotePending),
            (1_u8, true, crate::melt::MeltOutcome::AlreadyPaid),
        ] {
            let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x80 + index; 32]);
            let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
            let crate::melt::QuoteOutcome::Quoted { quote_id: first_id, quote: first_quote } =
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    invoice.clone(),
                    None,
                )
                .await
                .unwrap()
            else {
                panic!("expected first Quoted");
            };
            let crate::melt::QuoteOutcome::Quoted { quote_id: second_id, .. } =
                crate::melt::quote(&pool, database::queries::keysets::MintUnit::Sat, invoice, None)
                    .await
                    .unwrap()
            else {
                panic!("expected second Quoted");
            };
            assert_ne!(first_id, second_id);
            let proof = make_proof(&mint_keys, &keyset, 16, &format!("race-hash-{index}"));

            client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
            if paid {
                client
                    .execute(
                        "UPDATE melt_quotes
                            SET pending_at = now(),
                                paid_at = now(),
                                fee_paid = 0,
                                preimage = $1::bytea,
                                state_version = 2
                          WHERE id = $2",
                        &[&preimage.as_bytes().as_slice(), &*first_quote.id()],
                    )
                    .await
                    .unwrap();
            } else {
                client
                    .execute(
                        "UPDATE melt_quotes
                            SET pending_at = now(),
                                pay_message_id = 1,
                                state_version = 1
                          WHERE id = $1",
                        &[&*first_quote.id()],
                    )
                    .await
                    .unwrap();
            }
            let task = tokio::spawn({
                let pool = pool.clone();
                let mint_keys = std::sync::Arc::clone(&mint_keys);
                async move {
                    crate::melt::melt(&pool, &mint_keys, second_id, vec![proof], Vec::new()).await
                }
            });
            wait_for_peer_lock(&client).await;
            client.batch_execute("COMMIT").await.unwrap();
            assert_eq!(task.await.unwrap().unwrap(), expected);
        }

        for (index, signed_output, expected) in [
            (0_u8, true, crate::melt::MeltOutcome::OutputsAlreadySigned),
            (1_u8, false, crate::melt::MeltOutcome::OutputsPending),
        ] {
            let preimage = database::queries::melt_quotes::PaymentPreimage::new([0xa0 + index; 32]);
            let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
            let crate::melt::QuoteOutcome::Quoted { quote_id, .. } =
                crate::melt::quote(&pool, database::queries::keysets::MintUnit::Sat, invoice, None)
                    .await
                    .unwrap()
            else {
                panic!("expected Quoted");
            };
            let proof = make_proof(&mint_keys, &keyset, 16, &format!("race-out-proof-{index}"));
            let (blank, _, _) =
                make_blank_output(keyset.keyset_id().get(), &format!("race-out-blank-{index}"));

            client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
            client
                .execute(
                    "INSERT INTO blinded_messages (blinded_message) VALUES ($1::bytea)",
                    &[&blank.blinded_message.to_compressed_bytes().as_slice()],
                )
                .await
                .unwrap();
            let task = tokio::spawn({
                let pool = pool.clone();
                let mint_keys = std::sync::Arc::clone(&mint_keys);
                async move {
                    crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof], vec![blank]).await
                }
            });
            wait_for_peer_lock(&client).await;
            if signed_output {
                let derived = mint_keys.active_keyset_for(&keyset).unwrap();
                let denomination = database::queries::Denomination::new(4).unwrap();
                let signed =
                    cashu::sign_with_dleq(derived.secret_key(denomination), &blank.blinded_message)
                        .unwrap();
                client
                    .execute(
                        "INSERT INTO blind_signatures (
                           blinded_message, keyset_id, amount, blinded_signature,
                           dleq_challenge, dleq_response, created_at
                         ) VALUES ($1::bytea, $2, 4, $3::bytea, $4::bytea, $5::bytea, now())",
                        &[
                            &blank.blinded_message.to_compressed_bytes().as_slice(),
                            &*keyset.id(),
                            &signed.blinded_signature.to_compressed_bytes().as_slice(),
                            &signed.dleq.e.to_bytes().as_slice(),
                            &signed.dleq.s.to_bytes().as_slice(),
                        ],
                    )
                    .await
                    .unwrap();
            } else {
                let holder_quote_id: i64 = client
                    .query_one(
                        "INSERT INTO melt_quotes (
                           quote_sha256, unit, amount, fee_reserve, request, payment_hash,
                           created_at, expires_at, state_version
                         ) VALUES ($1::bytea, 'sat', 10, 2, 'lnbc100n1p0uheld', $2::bytea,
                           now(), now() + INTERVAL '10 minutes', 0)
                         RETURNING id",
                        &[&[0xb0 + index; 32].as_slice(), &[0xc0 + index; 32].as_slice()],
                    )
                    .await
                    .unwrap()
                    .get(0);
                client
                    .execute(
                        "INSERT INTO melt_change_outputs (
                           melt_quote_id, slot, blinded_message, keyset_id
                         ) VALUES ($1, 1, $2::bytea, $3)",
                        &[
                            &holder_quote_id,
                            &blank.blinded_message.to_compressed_bytes().as_slice(),
                            &*keyset.id(),
                        ],
                    )
                    .await
                    .unwrap();
            }
            client.batch_execute("COMMIT").await.unwrap();
            assert_eq!(task.await.unwrap().unwrap(), expected);
        }

        drop(client);
        connection_task.await.unwrap();
    }

    #[tokio::test]
    async fn concurrent_melt_and_swap_with_same_blinded_message_allow_only_one_winner() {
        let (_test_database, pool, mint_keys, keyset) = setup(4).await;
        let future_seconds: u64 = 2_000_000_000;
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x31; 32]);
        let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(&pool, database::queries::keysets::MintUnit::Sat, invoice, None),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };

        let melt_proof = make_proof(&mint_keys, &keyset, 16, "cross-table-melt");
        let swap_proof = make_proof(&mint_keys, &keyset, 4, "cross-table-swap");
        let (shared_blank, _, _) =
            make_blank_output(keyset.keyset_id().get(), "cross-table-shared");
        let shared_swap_out = crate::swap::BlindedMessageInput {
            amount: database::queries::Denomination::new(4).unwrap(),
            keyset_id: keyset.keyset_id().get(),
            blinded_message: shared_blank.blinded_message,
        };

        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let melt_task = {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let barrier = std::sync::Arc::clone(&barrier);
            tokio::spawn(async move {
                barrier.wait().await;
                database::within(
                    database::Budget::of(2),
                    crate::melt::melt(
                        &pool,
                        &mint_keys,
                        quote_id,
                        vec![melt_proof],
                        vec![shared_blank],
                    ),
                )
                .await
                .unwrap()
            })
        };
        let swap_task = {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let barrier = std::sync::Arc::clone(&barrier);
            tokio::spawn(async move {
                barrier.wait().await;
                database::within(
                    database::Budget::of(3),
                    crate::swap::swap(
                        &pool,
                        &mint_keys,
                        crate::swap::SwapBatch::try_from_vec(vec![swap_proof]).unwrap(),
                        crate::swap::SwapBatch::try_from_vec(vec![shared_swap_out]).unwrap(),
                    ),
                )
                .await
                .unwrap()
            })
        };

        let melt_result = melt_task.await.unwrap();
        let swap_result = swap_task.await.unwrap();
        match (melt_result, swap_result) {
            (crate::melt::MeltOutcome::Sent { .. }, crate::swap::SwapOutcome::OutputsPending) => {
                let settled = database::within(
                    database::Budget::of(2),
                    crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 0),
                )
                .await
                .unwrap();
                assert!(matches!(settled, crate::melt::SettleOutcome::Settled { .. }));
            },
            (
                crate::melt::MeltOutcome::OutputsAlreadySigned,
                crate::swap::SwapOutcome::Swapped(_),
            ) => {},
            other => panic!("unexpected cross-table race result: {other:?}"),
        }
    }

    #[tokio::test]
    async fn concurrent_same_quote_melts_concurrent_settles_and_fee_above_reserve_succeed_cleanly()
    {
        let (_test_database, pool, mint_keys, keyset) = setup(4).await;
        let future_seconds: u64 = 2_000_000_000;
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x32; 32]);
        let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(&pool, database::queries::keysets::MintUnit::Sat, invoice, None),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };

        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let mut melt_handles = Vec::new();
        for index in 0..2 {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let proof = make_proof(&mint_keys, &keyset, 16, &format!("same-quote-{index}"));
            let barrier = std::sync::Arc::clone(&barrier);
            melt_handles.push(tokio::spawn(async move {
                barrier.wait().await;
                database::within(
                    database::Budget::of(2),
                    crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof], Vec::new()),
                )
                .await
                .unwrap()
            }));
        }
        let mut sent = 0_usize;
        let mut pending = 0_usize;
        for handle in melt_handles {
            match handle.await.unwrap() {
                crate::melt::MeltOutcome::Sent { .. } => sent += 1,
                crate::melt::MeltOutcome::QuotePending => pending += 1,
                other => panic!("unexpected same-quote melt outcome: {other:?}"),
            }
        }
        assert_eq!(sent, 1);
        assert_eq!(pending, 1);

        let settle_barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let mut settle_handles = Vec::new();
        for _ in 0..2 {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let settle_barrier = std::sync::Arc::clone(&settle_barrier);
            settle_handles.push(tokio::spawn(async move {
                settle_barrier.wait().await;
                database::within(
                    database::Budget::of(2),
                    crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 10),
                )
                .await
                .unwrap()
            }));
        }
        let mut settled_count = 0_usize;
        let mut already_settled = 0_usize;
        for handle in settle_handles {
            match handle.await.unwrap() {
                crate::melt::SettleOutcome::Settled { quote, change_count } => {
                    assert_eq!(quote.fee_paid(), Some(10));
                    assert_eq!(change_count, 0);
                    settled_count += 1;
                },
                crate::melt::SettleOutcome::AlreadySettled => already_settled += 1,
                other => panic!("unexpected concurrent settle outcome: {other:?}"),
            }
        }
        assert_eq!(settled_count, 1);
        assert_eq!(already_settled, 1);
    }

    #[tokio::test]
    async fn melt_replay_and_try_melt_replay_distinguish_matching_and_mismatched_digests() {
        let (_test_database, pool, mint_keys, keyset) = setup(4).await;
        let future_seconds: u64 = 2_000_000_000;
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x49; 32]);
        let invoice = signed_invoice(Some(8_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(&pool, database::queries::keysets::MintUnit::Sat, invoice, None),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };

        let proof_a = make_proof(&mint_keys, &keyset, 16, "melt-replay-a");
        let proof_b = make_proof(&mint_keys, &keyset, 16, "melt-replay-b");
        let (change_output, _, _) =
            make_blank_output(keyset.keyset_id().get(), "melt-replay-change");

        let sent = database::within(
            database::Budget::of(2),
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_id,
                vec![proof_a.clone()],
                vec![change_output],
            ),
        )
        .await
        .unwrap();
        let crate::melt::MeltOutcome::Sent { quote: pending_quote } = sent else {
            panic!("expected Sent, got {sent:?}");
        };
        let matching_digest = pending_quote.request_digest().unwrap();
        let wrong_digest = database::queries::RequestDigest::new([0xff; 32]);

        let (pending_match, pending_mismatch) = pool
            .read(async move |connection| {
                let matched =
                    super::try_melt_replay(connection, quote_id.digest(), matching_digest).await?;
                let mismatched =
                    super::try_melt_replay(connection, quote_id.digest(), wrong_digest).await?;
                Ok((matched, mismatched))
            })
            .await
            .unwrap();
        assert!(matches!(pending_match, Some(crate::melt::MeltOutcome::Sent { .. })));
        assert_eq!(pending_mismatch, None);

        let replayed_pending = database::within(
            database::Budget::of(2),
            crate::melt::melt(
                &pool,
                &mint_keys,
                quote_id,
                vec![proof_a.clone()],
                vec![change_output],
            ),
        )
        .await
        .unwrap();
        assert!(matches!(replayed_pending, crate::melt::MeltOutcome::Sent { .. }));

        let settled = database::within(
            database::Budget::of(2),
            crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 2),
        )
        .await
        .unwrap();
        assert!(matches!(settled, crate::melt::SettleOutcome::Settled { change_count: 1, .. }));

        let (paid_match, paid_mismatch) = pool
            .read(async move |connection| {
                let matched =
                    super::try_melt_replay(connection, quote_id.digest(), matching_digest).await?;
                let mismatched =
                    super::try_melt_replay(connection, quote_id.digest(), wrong_digest).await?;
                Ok((matched, mismatched))
            })
            .await
            .unwrap();
        assert!(matches!(
            paid_match,
            Some(crate::melt::MeltOutcome::Replayed { ref change, .. }) if change.len() == 1
        ));
        assert_eq!(paid_mismatch, None);

        let replayed_paid = database::within(
            database::Budget::of(2),
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_a], vec![change_output]),
        )
        .await
        .unwrap();
        assert!(matches!(
            replayed_paid,
            crate::melt::MeltOutcome::Replayed { ref change, .. } if change.len() == 1
        ));

        let mismatched_paid = database::within(
            database::Budget::of(2),
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_b], vec![change_output]),
        )
        .await
        .unwrap();
        assert_eq!(mismatched_paid, crate::melt::MeltOutcome::AlreadyPaid);
    }

    #[tokio::test]
    async fn amountless_quote_validates_bounds_divisibility_conflicts_and_propagates_msat() {
        let (_test_database, pool, mint_keys, keyset) = setup(2).await;
        let future_seconds: u64 = 2_000_000_000;

        let preimage_fixed = database::queries::melt_quotes::PaymentPreimage::new([0x71; 32]);
        let fixed_invoice = signed_invoice(Some(10_000), preimage_fixed, future_seconds, 3600);
        for amount_milli_satoshis in [5_000, 10_000] {
            assert_eq!(
                database::within(
                    database::Budget::of(1),
                    crate::melt::quote(
                        &pool,
                        database::queries::keysets::MintUnit::Sat,
                        fixed_invoice.clone(),
                        Some(crate::melt::QuoteOption::Amountless { amount_milli_satoshis }),
                    ),
                )
                .await
                .unwrap(),
                crate::melt::QuoteOutcome::InvoiceAmountMismatch
            );
        }

        let preimage_amountless = database::queries::melt_quotes::PaymentPreimage::new([0x72; 32]);
        let amountless_invoice = signed_invoice(None, preimage_amountless, future_seconds, 3600);
        assert_eq!(
            database::within(
                database::Budget::of(1),
                crate::melt::quote(
                    &pool,
                    database::queries::keysets::MintUnit::Sat,
                    amountless_invoice.clone(),
                    None,
                ),
            )
            .await
            .unwrap(),
            crate::melt::QuoteOutcome::AmountlessNotSupported
        );

        for out_of_range in [0, 999, 1_000_000_001, 1_000_001_000] {
            assert_eq!(
                database::within(
                    database::Budget::of(1),
                    crate::melt::quote(
                        &pool,
                        database::queries::keysets::MintUnit::Sat,
                        amountless_invoice.clone(),
                        Some(crate::melt::QuoteOption::Amountless {
                            amount_milli_satoshis: out_of_range,
                        }),
                    ),
                )
                .await
                .unwrap(),
                crate::melt::QuoteOutcome::AmountOutOfRange,
                "expected AmountOutOfRange for {out_of_range} msat"
            );
        }

        for fractional in [1_001, 1_500, 999_999_999] {
            assert_eq!(
                database::within(
                    database::Budget::of(1),
                    crate::melt::quote(
                        &pool,
                        database::queries::keysets::MintUnit::Sat,
                        amountless_invoice.clone(),
                        Some(crate::melt::QuoteOption::Amountless {
                            amount_milli_satoshis: fractional,
                        }),
                    ),
                )
                .await
                .unwrap(),
                crate::melt::QuoteOutcome::AmountNotRepresentable,
                "expected AmountNotRepresentable for {fractional} msat"
            );
        }

        let crate::melt::QuoteOutcome::Quoted { quote: min_quote, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                amountless_invoice.to_ascii_uppercase(),
                Some(crate::melt::QuoteOption::Amountless { amount_milli_satoshis: 1_000 }),
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted at minimum amount");
        };
        assert_eq!(min_quote.amount(), 1);
        assert_eq!(min_quote.fee_reserve(), 2);
        assert_eq!(
            min_quote.amountless_amount_milli_satoshis(),
            Some(database::types::PositiveBigint::try_from(1_000).unwrap())
        );

        let crate::melt::QuoteOutcome::Quoted { quote: max_quote, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                amountless_invoice.clone(),
                Some(crate::melt::QuoteOption::Amountless { amount_milli_satoshis: 1_000_000_000 }),
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted at maximum amount");
        };
        assert_eq!(max_quote.amount(), 1_000_000);
        assert_eq!(max_quote.fee_reserve(), 10_000);
        assert_eq!(
            max_quote.amountless_amount_milli_satoshis(),
            Some(database::types::PositiveBigint::try_from(1_000_000_000).unwrap())
        );

        let crate::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
            database::Budget::of(1),
            crate::melt::quote(
                &pool,
                database::queries::keysets::MintUnit::Sat,
                amountless_invoice,
                Some(crate::melt::QuoteOption::Amountless { amount_milli_satoshis: 250_000 }),
            ),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted at 250_000 msat");
        };
        let expected_250k = database::types::PositiveBigint::try_from(250_000).unwrap();
        assert_eq!(quote.amount(), 250);
        assert_eq!(quote.fee_reserve(), 3);
        assert_eq!(quote.amountless_amount_milli_satoshis(), Some(expected_250k));

        let proof_256 = make_proof(&mint_keys, &keyset, 256, "amountless-256");
        let sent = database::within(
            database::Budget::of(1),
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof_256], Vec::new()),
        )
        .await
        .unwrap();
        let crate::melt::MeltOutcome::Sent { quote: pending } = sent else {
            panic!("expected Sent, got {sent:?}");
        };
        let crate::melt::PendingPaymentOutcome::Pending(pending_payment) = database::within(
            database::Budget::of(1),
            crate::melt::pending_payment(&pool, quote_id.digest(), pending.state_version()),
        )
        .await
        .unwrap() else {
            panic!("expected PendingPayment");
        };
        assert_eq!(pending_payment.request.amountless_amount_milli_satoshis(), Some(expected_250k));
        assert_eq!(pending_payment.fee_reserve, 3);

        let stale = database::within(
            database::Budget::of(1),
            crate::melt::stale_pending_melts(
                &pool,
                std::time::Duration::ZERO,
                std::num::NonZeroU16::new(10).unwrap(),
            ),
        )
        .await
        .unwrap();
        assert_eq!(stale.len(), 1);
        assert_eq!(stale[0].request.amountless_amount_milli_satoshis(), Some(expected_250k));
    }

    #[tokio::test]
    async fn concurrent_settles_with_change_return_one_settled_and_one_already_settled() {
        let (_test_database, pool, mint_keys, keyset) = setup(4).await;
        let future_seconds: u64 = 2_000_000_000;
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x7a; 32]);
        let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, .. } = database::within(
            database::Budget::of(1),
            crate::melt::quote(&pool, database::queries::keysets::MintUnit::Sat, invoice, None),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };

        let proof = make_proof(&mint_keys, &keyset, 16, "conc-settle-change-16");
        let (blank_a, secret_a, blinding_a) =
            make_blank_output(keyset.keyset_id().get(), "conc-settle-change-a");
        let (blank_b, secret_b, blinding_b) =
            make_blank_output(keyset.keyset_id().get(), "conc-settle-change-b");
        let sent = database::within(
            database::Budget::of(2),
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof], vec![blank_a, blank_b]),
        )
        .await
        .unwrap();
        assert!(matches!(sent, crate::melt::MeltOutcome::Sent { .. }));

        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let barrier = std::sync::Arc::clone(&barrier);
            handles.push(tokio::spawn(async move {
                barrier.wait().await;
                database::within(
                    database::Budget::of(2),
                    crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 0),
                )
                .await
                .unwrap()
            }));
        }

        let mut settled_count = 0_usize;
        let mut already_settled = 0_usize;
        for handle in handles {
            match handle.await.unwrap() {
                crate::melt::SettleOutcome::Settled { change_count, .. } => {
                    assert_eq!(change_count, 2);
                    settled_count += 1;
                },
                crate::melt::SettleOutcome::AlreadySettled => already_settled += 1,
                other => panic!("unexpected concurrent settle outcome: {other:?}"),
            }
        }
        assert_eq!(settled_count, 1);
        assert_eq!(already_settled, 1);

        let crate::melt::FindQuoteOutcome::Found(snapshot) =
            database::within(database::Budget::of(1), crate::melt::find_quote(&pool, quote_id))
                .await
                .unwrap()
        else {
            panic!("expected Found");
        };
        assert_eq!(snapshot.change.len(), 2);
        assert_eq!(snapshot.change[0].amount.get() + snapshot.change[1].amount.get(), 6);
        let derived = mint_keys.active_keyset_for(&keyset).unwrap();
        for (signature, (blank, secret, blinding)) in snapshot
            .change
            .iter()
            .zip([(blank_a, secret_a, blinding_a), (blank_b, secret_b, blinding_b)])
        {
            let keypair = derived.keypair(signature.amount);
            let public_key = keypair.public_key();
            assert!(
                cashu::verify_dleq_blind_signature(
                    cashu::BlindSignature {
                        mint_public_key: &public_key,
                        blinded_message: &blank.blinded_message,
                        blinded_signature: &signature.blinded_signature,
                    },
                    &signature.dleq,
                )
                .is_ok()
            );
            let unblinded =
                cashu::unblind(&signature.blinded_signature, &blinding, &public_key).unwrap();
            assert!(cashu::verify(keypair.secret_key(), secret.as_bytes(), &unblinded).is_ok());
        }
    }

    #[tokio::test]
    async fn settle_returns_not_pending_without_persisting_signatures_when_unpaid_before_commit() {
        let (test_database, pool, mint_keys, keyset) = setup(4).await;
        let future_seconds: u64 = 2_000_000_000;
        let preimage = database::queries::melt_quotes::PaymentPreimage::new([0x7b; 32]);
        let invoice = signed_invoice(Some(10_000), preimage, future_seconds, 3600);
        let crate::melt::QuoteOutcome::Quoted { quote_id, quote } = database::within(
            database::Budget::of(1),
            crate::melt::quote(&pool, database::queries::keysets::MintUnit::Sat, invoice, None),
        )
        .await
        .unwrap() else {
            panic!("expected Quoted");
        };

        let proof = make_proof(&mint_keys, &keyset, 16, "unpaid-race-16");
        let (blank_a, _, _) = make_blank_output(keyset.keyset_id().get(), "unpaid-race-a");
        let (blank_b, _, _) = make_blank_output(keyset.keyset_id().get(), "unpaid-race-b");
        let sent = database::within(
            database::Budget::of(2),
            crate::melt::melt(&pool, &mint_keys, quote_id, vec![proof], vec![blank_a, blank_b]),
        )
        .await
        .unwrap();
        assert!(matches!(sent, crate::melt::MeltOutcome::Sent { .. }));

        let (client, connection) =
            tokio_postgres::connect(test_database.url(), tokio_postgres::NoTls).await.unwrap();
        let connection_task = tokio::spawn(async move {
            connection.await.unwrap();
        });

        client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
        let locked_id: i64 = client
            .query_one("SELECT id FROM melt_quotes WHERE id = $1 FOR UPDATE", &[&*quote.id()])
            .await
            .unwrap()
            .get(0);
        assert_eq!(locked_id, *quote.id());

        let settle_task = tokio::spawn({
            let pool = pool.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            async move {
                database::within(
                    database::Budget::of(2),
                    crate::melt::settled(&pool, &mint_keys, quote_id.digest(), preimage, 0),
                )
                .await
                .unwrap()
            }
        });

        wait_for_peer_lock(&client).await;

        client
            .execute("DELETE FROM proofs WHERE melt_quote_id = $1", &[&*quote.id()])
            .await
            .unwrap();
        client
            .execute("DELETE FROM melt_change_outputs WHERE melt_quote_id = $1", &[&*quote.id()])
            .await
            .unwrap();
        client
            .execute(
                "UPDATE melt_quotes
                    SET pending_at = NULL,
                        pay_message_id = NULL,
                        request_digest = NULL,
                        state_version = state_version + 1
                  WHERE id = $1",
                &[&*quote.id()],
            )
            .await
            .unwrap();
        client.batch_execute("COMMIT").await.unwrap();

        let outcome = settle_task.await.unwrap();
        assert_eq!(outcome, crate::melt::SettleOutcome::NotPending);

        let persisted = pool
            .read(async move |connection| {
                database::queries::blind_signatures::find_by_melt_quote_ordered(
                    connection,
                    quote.id(),
                )
                .await
            })
            .await
            .unwrap();
        assert_eq!(persisted, Vec::new());

        drop(client);
        connection_task.await.unwrap();
    }
}
