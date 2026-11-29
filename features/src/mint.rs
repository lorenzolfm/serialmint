use sha2::Digest as _;

pub const AMOUNT_MIN: u64 = 1;

pub const AMOUNT_MAX: u64 = 1_000_000;

pub const QUOTE_LIFE: std::time::Duration = std::time::Duration::from_mins(10);

pub const INVOICE_REQUEST_TIME_TO_LIVE: crate::outbox::TimeToLive =
    crate::outbox::TimeToLive::new(std::time::Duration::from_secs(30));

pub const SETTLED_BATCH_MAX: usize = 100;

const _: () = assert!(
    crate::keysets::MAX_ARRAY_LENGTH == 100
        && database::queries::mint_quotes::BATCH_MAX.get() == 100
        && database::queries::blind_signatures::BATCH_MAX.get() == 100
        && SETTLED_BATCH_MAX == 100
);

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct QuoteId(database::types::Uuidv7);

impl std::fmt::Debug for QuoteId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("QuoteId(..)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidQuoteId;

impl std::fmt::Display for InvalidQuoteId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("is not a valid UUIDv7 mint quote id")
    }
}

impl std::error::Error for InvalidQuoteId {}

impl QuoteId {
    pub fn parse(text: &str) -> Result<Self, InvalidQuoteId> {
        let parsed = uuid::Uuid::try_parse(text).map_err(|_| InvalidQuoteId)?;
        let uuidv7 = database::types::Uuidv7::try_from(parsed).map_err(|_| InvalidQuoteId)?;
        Ok(Self(uuidv7))
    }

    #[must_use]
    pub fn digest(self) -> database::queries::mint_quotes::QuoteDigest {
        database::queries::mint_quotes::QuoteDigest::from_uuidv7(self.0)
    }

    #[must_use]
    pub fn to_hyphenated_string(self) -> String {
        self.0.hyphenated().to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MintQuoteState {
    Unpaid,
    Paid,
    Issued,
}

impl MintQuoteState {
    #[must_use]
    pub const fn from_quote(quote: &database::queries::mint_quotes::MintQuote) -> Self {
        if quote.issued_at().is_some() {
            Self::Issued
        } else if quote.paid_at().is_some() {
            Self::Paid
        } else {
            Self::Unpaid
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unpaid => "UNPAID",
            Self::Paid => "PAID",
            Self::Issued => "ISSUED",
        }
    }
}

pub struct MintQuoteWatch;

impl crate::watch::Watch for MintQuoteWatch {
    const TOPIC: crate::watch::Topic = crate::watch::Topic::new("mint-quote");

    type Key = database::queries::mint_quotes::QuoteDigest;

    type Value = database::queries::mint_quotes::MintQuote;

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
        let quotes = database::queries::mint_quotes::find_by_digests(connection, keys).await?;
        let versioned = quotes
            .into_iter()
            .map(|quote| {
                let seconds = u64::try_from(quote.updated_at().unix_timestamp())
                    .unwrap_or_else(|_| unreachable!("mint quote updated_at is past UNIX epoch"));
                let version = crate::watch::Version::new(seconds);
                (quote.quote_digest(), crate::watch::Versioned { version, value: quote })
            })
            .collect();
        Ok(versioned)
    }

    fn is_last(quote: &Self::Value) -> bool {
        quote.issued_at().is_some()
    }
}

pub async fn watch(
    database: &database::Pool,
    hub: &crate::watch::Hub<MintQuoteWatch>,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
) -> Result<crate::watch::Opened<MintQuoteWatch>, database::Error> {
    hub.open(database, quote_digest).await
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InvoiceRequested {
    pub quote_digest_hex: String,
}

impl crate::outbox::Message for InvoiceRequested {
    const ADDRESS: crate::outbox::Address = crate::outbox::Address::new("mint-invoice-requested");
    const KIND: crate::outbox::Kind = crate::outbox::Kind::Expiring(INVOICE_REQUEST_TIME_TO_LIVE);
    const CONCURRENCY: crate::outbox::Concurrency = crate::outbox::Concurrency::concurrent(4);
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum QuoteOutcome {
    Quoted { quote_id: QuoteId, quote: Box<database::queries::mint_quotes::MintQuote> },
    AmountOutOfRange,
}

pub async fn quote(
    database: &database::Pool,
    unit: database::queries::keysets::MintUnit,
    amount: u64,
    description: Option<database::queries::mint_quotes::QuoteDescription>,
    pubkey: Option<cashu::Point>,
) -> Result<QuoteOutcome, database::Error> {
    if !(AMOUNT_MIN..=AMOUNT_MAX).contains(&amount) {
        return Ok(QuoteOutcome::AmountOutOfRange);
    }
    let amount_i64 =
        i64::try_from(amount).unwrap_or_else(|_| unreachable!("AMOUNT_MAX fits in i64"));
    let positive = database::types::PositiveBigint::try_from(amount_i64)
        .unwrap_or_else(|_| unreachable!("AMOUNT_MIN is positive"));

    let (quote_id, stored) = database
        .write(async move |connection| {
            let quote_id = QuoteId(database::types::Uuidv7::new(connection.now()));
            let digest = quote_id.digest();
            let stored = database::queries::mint_quotes::create(
                connection,
                digest,
                unit,
                positive,
                description.as_ref(),
                pubkey,
                QUOTE_LIFE,
            )
            .await?;
            let outgoing = crate::outbox::Outgoing::new(&InvoiceRequested {
                quote_digest_hex: digest.to_hex(),
            })
            .unwrap_or_else(|error| unreachable!("InvoiceRequested is small valid JSON: {error}"));
            crate::outbox::send(connection, &outgoing).await?;
            Ok((quote_id, stored))
        })
        .await?;

    Ok(QuoteOutcome::Quoted { quote_id, quote: Box::new(stored) })
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum FindQuoteOutcome {
    Found(Box<database::queries::mint_quotes::MintQuote>),
    NotFound,
}

pub async fn find_quote(
    database: &database::Pool,
    quote_id: QuoteId,
) -> Result<FindQuoteOutcome, database::Error> {
    let quote_digest = quote_id.digest();
    let found = database
        .read(async move |connection| {
            database::queries::mint_quotes::find_by_digest(connection, quote_digest).await
        })
        .await?;
    Ok(match found {
        Some(quote) => FindQuoteOutcome::Found(Box::new(quote)),
        None => FindQuoteOutcome::NotFound,
    })
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum PendingInvoiceOutcome {
    Pending { amount: u64, description: Option<String>, remaining_expiry_seconds: u64 },
    AlreadyHasInvoice,
    Expired,
    NotFound,
}

pub async fn pending_invoice(
    database: &database::Pool,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
) -> Result<PendingInvoiceOutcome, database::Error> {
    database
        .read(async move |connection| {
            let Some(quote) =
                database::queries::mint_quotes::find_by_digest(connection, quote_digest).await?
            else {
                return Ok(PendingInvoiceOutcome::NotFound);
            };
            if quote.request().is_some() {
                return Ok(PendingInvoiceOutcome::AlreadyHasInvoice);
            }
            let remaining_seconds = (quote.expires_at() - connection.now().get()).whole_seconds();
            let Ok(remaining_expiry_seconds) = u64::try_from(remaining_seconds) else {
                return Ok(PendingInvoiceOutcome::Expired);
            };
            if remaining_expiry_seconds == 0 {
                return Ok(PendingInvoiceOutcome::Expired);
            }
            Ok(PendingInvoiceOutcome::Pending {
                amount: quote.amount(),
                description: quote.description().map(str::to_owned),
                remaining_expiry_seconds,
            })
        })
        .await
}

#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub enum RecordInvoiceOutcome {
    Recorded(Box<database::queries::mint_quotes::MintQuote>),
    AlreadyHasInvoice(Box<database::queries::mint_quotes::MintQuote>),
    NotFound,
}

pub async fn record_invoice(
    database: &database::Pool,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    request: database::queries::mint_quotes::Bolt11Invoice,
    payment_hash: database::queries::mint_quotes::PaymentHash,
) -> Result<RecordInvoiceOutcome, database::Error> {
    database
        .write(async move |connection| {
            let Some(quote) =
                database::queries::mint_quotes::find_by_digest(connection, quote_digest).await?
            else {
                return Ok(RecordInvoiceOutcome::NotFound);
            };
            if quote.request().is_some() {
                return Ok(RecordInvoiceOutcome::AlreadyHasInvoice(Box::new(quote)));
            }
            let updated = database::queries::mint_quotes::record_invoice(
                connection,
                &quote,
                &request,
                payment_hash,
            )
            .await?;
            crate::watch::changed::<MintQuoteWatch>(connection, &quote_digest).await?;
            Ok(RecordInvoiceOutcome::Recorded(Box::new(updated)))
        })
        .await
}

pub async fn read_cursor(database: &database::Pool) -> Result<u64, database::Error> {
    let cursor = database
        .read(async |connection| database::queries::lightning_cursor::read(connection).await)
        .await?;
    Ok(cursor.map_or(0, |cursor| cursor.settle_index()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettledInvoice {
    pub payment_hash: database::queries::mint_quotes::PaymentHash,
    pub amount_paid_satoshis: u64,
    pub settle_index: database::types::NonNegativeBigint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct PaidOutcome {
    pub credited: usize,
    pub cursor: Option<u64>,
}

pub async fn paid(
    database: &database::Pool,
    settled: Vec<SettledInvoice>,
) -> Result<PaidOutcome, database::Error> {
    assert!(
        settled.len() <= SETTLED_BATCH_MAX,
        "settled batch {} exceeds SETTLED_BATCH_MAX",
        settled.len()
    );
    if settled.is_empty() {
        return Ok(PaidOutcome { credited: 0, cursor: None });
    }
    let max_settle_index_raw =
        settled.iter().map(|invoice| *invoice.settle_index).max().unwrap_or(0);
    let max_settle_index_stored =
        database::types::NonNegativeBigint::try_from(max_settle_index_raw)
            .unwrap_or_else(|_| unreachable!("settle_index is non-negative"));

    database
        .write(async move |connection| {
            let mut amount_by_hash = std::collections::HashMap::with_capacity(settled.len());
            let mut unique_hashes = Vec::with_capacity(settled.len());
            for invoice in &settled {
                if invoice.amount_paid_satoshis == 0 {
                    continue;
                }
                match amount_by_hash.entry(invoice.payment_hash) {
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        slot.insert(invoice.amount_paid_satoshis);
                        unique_hashes.push(invoice.payment_hash);
                    },
                    std::collections::hash_map::Entry::Occupied(mut slot) => {
                        let current = *slot.get();
                        if invoice.amount_paid_satoshis > current {
                            slot.insert(invoice.amount_paid_satoshis);
                        }
                    },
                }
            }
            let mut quotes =
                database::queries::mint_quotes::find_by_payment_hashes(connection, &unique_hashes)
                    .await?;
            quotes.sort_unstable_by_key(|quote| *quote.id());

            let mut credited = 0_usize;
            for quote in &quotes {
                if quote.paid_at().is_some() {
                    continue;
                }
                let Some(payment_hash) = quote.payment_hash() else {
                    continue;
                };
                let Some(&amount_paid_satoshis) = amount_by_hash.get(&payment_hash) else {
                    continue;
                };
                let credit_amount = amount_paid_satoshis.min(quote.amount());
                let credit_i64 = i64::try_from(credit_amount)
                    .unwrap_or_else(|_| unreachable!("quote amount fits in i64"));
                let credit_positive = database::types::PositiveBigint::try_from(credit_i64)
                    .unwrap_or_else(|_| unreachable!("credit_amount is positive"));
                let updated =
                    database::queries::mint_quotes::mark_paid(connection, quote, credit_positive)
                        .await?;
                crate::watch::changed::<MintQuoteWatch>(connection, &updated.quote_digest())
                    .await?;
                credited += 1;
            }

            let cursor =
                database::queries::lightning_cursor::advance(connection, max_settle_index_stored)
                    .await?;
            Ok(PaidOutcome { credited, cursor: Some(cursor.settle_index()) })
        })
        .await
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum MintOutcome {
    Minted(Vec<crate::swap::IssuedSignature>),
    EmptyOutputs,
    MaxOutputsExceeded,
    DuplicateOutputs,
    NotFound,
    NotPaid,
    Expired,
    AlreadyIssued,
    InvalidSignature,
    UnknownKeyset,
    InactiveKeyset,
    MultipleUnits,
    UnitMismatch,
    AmountOutOfRange,
    Unbalanced,
    AlreadySigned,
    OutputsPending,
}

#[derive(Debug)]
pub enum MintError {
    Database(database::Error),
    Derivation(crate::keysets::KeysetDerivationError),
    Dleq(cashu::DleqError),
}

impl std::fmt::Display for MintError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "minting proofs: {error}"),
            Self::Derivation(error) => std::fmt::Display::fmt(error, formatter),
            Self::Dleq(error) => std::fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for MintError {}

enum MintInternalError {
    Derivation(crate::keysets::KeysetDerivationError),
    Dleq(cashu::DleqError),
}

#[derive(Clone)]
struct PreparedOutput {
    output: crate::swap::BlindedMessageInput,
    precomputed: Option<(cashu::Point, cashu::DleqProof)>,
}

pub async fn mint(
    database: &database::Pool,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    quote_id: QuoteId,
    outputs: Vec<crate::swap::BlindedMessageInput>,
    signature: Option<cashu::SchnorrSignature>,
) -> Result<MintOutcome, MintError> {
    let max_items = usize::try_from(crate::keysets::MAX_ARRAY_LENGTH)
        .unwrap_or_else(|_| unreachable!("MAX_ARRAY_LENGTH fits in usize"));
    if outputs.is_empty() {
        return Ok(MintOutcome::EmptyOutputs);
    }
    if outputs.len() > max_items {
        return Ok(MintOutcome::MaxOutputsExceeded);
    }

    let mut prepared_outputs = Vec::with_capacity(outputs.len());
    let mut seen_outputs = std::collections::HashSet::with_capacity(outputs.len());
    let mut output_sum: u64 = 0;
    for output in outputs {
        if database::queries::Denomination::new(output.amount).is_err() {
            return Ok(MintOutcome::AmountOutOfRange);
        }
        let Some(next_sum) = output_sum.checked_add(output.amount) else {
            return Ok(MintOutcome::Unbalanced);
        };
        output_sum = next_sum;
        if !seen_outputs.insert(output.blinded_message.to_compressed_bytes()) {
            return Ok(MintOutcome::DuplicateOutputs);
        }

        let precomputed = if let Some(derived) = mint_keys.cached_keyset(output.keyset_id) {
            if let Some(secret_key) = derived.secret_key(output.amount) {
                let blinded_signature = cashu::sign(secret_key, &output.blinded_message);
                let dleq =
                    cashu::prove_dleq(secret_key, &output.blinded_message, &blinded_signature)
                        .map_err(MintError::Dleq)?;
                Some((blinded_signature, dleq))
            } else {
                None
            }
        } else {
            None
        };

        prepared_outputs.push(PreparedOutput { output, precomputed });
    }

    let quote_digest = quote_id.digest();
    let quote_id_string = quote_id.to_hyphenated_string();
    let request_digest = mint_request_digest(quote_digest, &prepared_outputs);
    let mint_keys = std::sync::Arc::clone(mint_keys);
    let prepared_for_write = prepared_outputs.clone();
    let quote_id_for_write = quote_id_string.clone();
    let outcome = database
        .write(async move |connection| {
            execute_mint_transaction(
                connection,
                &mint_keys,
                quote_digest,
                &quote_id_for_write,
                request_digest,
                &prepared_for_write,
                output_sum,
                signature,
            )
            .await
        })
        .await;

    match outcome {
        Ok(Ok(mint_outcome)) => Ok(mint_outcome),
        Ok(Err(MintInternalError::Derivation(error))) => Err(MintError::Derivation(error)),
        Ok(Err(MintInternalError::Dleq(error))) => Err(MintError::Dleq(error)),
        Err(error) => {
            if error.unique_violation_constraint()
                == Some(database::queries::blind_signatures::PRIMARY_KEY_CONSTRAINT)
            {
                return classify_mint_signature_conflict(
                    database,
                    quote_digest,
                    quote_id_string,
                    request_digest,
                    prepared_outputs,
                    signature,
                )
                .await;
            }
            Err(MintError::Database(error))
        },
    }
}

async fn classify_mint_signature_conflict(
    database: &database::Pool,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    quote_id_string: String,
    request_digest: database::queries::RequestDigest,
    prepared_outputs: Vec<PreparedOutput>,
    signature: Option<cashu::SchnorrSignature>,
) -> Result<MintOutcome, MintError> {
    let blinded_messages: Vec<cashu::Point> =
        prepared_outputs.iter().map(|prepared| prepared.output.blinded_message).collect();
    let replayed = database
        .read(async move |connection| {
            let Some(quote) =
                database::queries::mint_quotes::find_by_digest(connection, quote_digest).await?
            else {
                return Ok(None);
            };
            if verify_quote_pubkey(&quote, &quote_id_string, &prepared_outputs, signature).is_err()
            {
                return Ok(None);
            }
            let existing_signatures =
                database::queries::blind_signatures::find_by_blinded_messages(
                    connection,
                    &blinded_messages,
                )
                .await?;
            Ok(match_mint_replay(
                quote.id(),
                request_digest,
                &prepared_outputs,
                &existing_signatures,
            ))
        })
        .await
        .map_err(MintError::Database)?;
    match replayed {
        Some(signatures) => Ok(MintOutcome::Minted(signatures)),
        None => Ok(MintOutcome::AlreadySigned),
    }
}

fn verify_quote_pubkey(
    quote: &database::queries::mint_quotes::MintQuote,
    quote_id_string: &str,
    prepared_outputs: &[PreparedOutput],
    signature: Option<cashu::SchnorrSignature>,
) -> Result<(), ()> {
    let Some(pubkey) = quote.pubkey() else {
        return Ok(());
    };
    let Some(signature) = signature else {
        return Err(());
    };
    let nut20_outputs: Vec<cashu::MintQuoteOutput> = prepared_outputs
        .iter()
        .map(|prepared| cashu::MintQuoteOutput {
            amount: prepared.output.amount,
            blinded_message: prepared.output.blinded_message,
        })
        .collect();
    cashu::verify_mint_quote_signature(&pubkey, quote_id_string, &nut20_outputs, &signature)
        .map_err(|_| ())
}

async fn execute_mint_transaction(
    connection: &mut database::WriteConnection<'_>,
    mint_keys: &crate::keysets::MintKeys,
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    quote_id_string: &str,
    request_digest: database::queries::RequestDigest,
    prepared_outputs: &[PreparedOutput],
    output_sum: u64,
    signature: Option<cashu::SchnorrSignature>,
) -> Result<Result<MintOutcome, MintInternalError>, database::Error> {
    let Some(quote) =
        database::queries::mint_quotes::find_by_digest(connection, quote_digest).await?
    else {
        return Ok(Ok(MintOutcome::NotFound));
    };

    if verify_quote_pubkey(&quote, quote_id_string, prepared_outputs, signature).is_err() {
        return Ok(Ok(MintOutcome::InvalidSignature));
    }

    let blinded_messages: Vec<cashu::Point> =
        prepared_outputs.iter().map(|prepared| prepared.output.blinded_message).collect();
    let existing_signatures = database::queries::blind_signatures::find_by_blinded_messages(
        connection,
        &blinded_messages,
    )
    .await?;
    if quote.amount_issued() > 0
        && let Some(replayed) =
            match_mint_replay(quote.id(), request_digest, prepared_outputs, &existing_signatures)
    {
        return Ok(Ok(MintOutcome::Minted(replayed)));
    }

    if quote.issued_at().is_some() {
        return Ok(Ok(MintOutcome::AlreadyIssued));
    }
    if quote.amount_paid() == 0 {
        if connection.now().get() >= quote.expires_at() {
            return Ok(Ok(MintOutcome::Expired));
        }
        return Ok(Ok(MintOutcome::NotPaid));
    }

    if output_sum > quote.mintable_amount() {
        return Ok(Ok(MintOutcome::Unbalanced));
    }

    let keysets = database::queries::keysets::list(connection).await?;
    let keysets_by_id: std::collections::HashMap<
        cashu::KeysetId,
        &database::queries::keysets::Keyset,
    > = keysets.iter().map(|keyset| (keyset.keyset_id(), keyset)).collect();

    let mut output_unit: Option<database::queries::keysets::MintUnit> = None;
    let mut output_denominations = Vec::with_capacity(prepared_outputs.len());
    for prepared in prepared_outputs {
        let Some(keyset) = keysets_by_id.get(&prepared.output.keyset_id) else {
            return Ok(Ok(MintOutcome::UnknownKeyset));
        };
        if !keyset.is_active() {
            return Ok(Ok(MintOutcome::InactiveKeyset));
        }
        match output_unit {
            None => output_unit = Some(keyset.unit()),
            Some(unit) if unit != keyset.unit() => return Ok(Ok(MintOutcome::MultipleUnits)),
            Some(_) => {},
        }
        let Ok(denomination) = database::queries::Denomination::new(prepared.output.amount) else {
            return Ok(Ok(MintOutcome::AmountOutOfRange));
        };
        output_denominations.push((denomination, *keyset));
    }
    if let Some(unit) = output_unit
        && unit != quote.unit()
    {
        return Ok(Ok(MintOutcome::UnitMismatch));
    }

    if !existing_signatures.is_empty() {
        return Ok(Ok(MintOutcome::AlreadySigned));
    }
    let pending_change = database::queries::melt_quotes::find_change_outputs_by_blinded_messages(
        connection,
        &blinded_messages,
    )
    .await?;
    if !pending_change.is_empty() {
        return Ok(Ok(MintOutcome::OutputsPending));
    }

    let mut new_signatures = Vec::with_capacity(prepared_outputs.len());
    let mut issued = Vec::with_capacity(prepared_outputs.len());
    for (prepared, (denomination, keyset)) in prepared_outputs.iter().zip(output_denominations) {
        let (blinded_signature, dleq) = if let Some(precomputed) = prepared.precomputed {
            precomputed
        } else {
            let derived = match mint_keys.keyset_for(keyset) {
                Ok(derived) => derived,
                Err(error) => return Ok(Err(MintInternalError::Derivation(error))),
            };
            let Some(secret_key) = derived.secret_key(prepared.output.amount) else {
                return Ok(Ok(MintOutcome::AmountOutOfRange));
            };
            let blinded_signature = cashu::sign(secret_key, &prepared.output.blinded_message);
            let dleq = match cashu::prove_dleq(
                secret_key,
                &prepared.output.blinded_message,
                &blinded_signature,
            ) {
                Ok(dleq) => dleq,
                Err(error) => return Ok(Err(MintInternalError::Dleq(error))),
            };
            (blinded_signature, dleq)
        };

        new_signatures.push(database::queries::blind_signatures::NewBlindSignature {
            blinded_message: prepared.output.blinded_message,
            keyset_row_id: keyset.id(),
            amount: denomination,
            blinded_signature,
            dleq,
        });
        issued.push(crate::swap::IssuedSignature {
            amount: prepared.output.amount,
            keyset_id: prepared.output.keyset_id,
            blinded_signature,
            dleq,
        });
    }

    new_signatures
        .sort_unstable_by_key(|signature| signature.blinded_message.to_compressed_bytes());
    database::queries::blind_signatures::insert_batch(
        connection,
        &new_signatures,
        database::queries::blind_signatures::SignatureQuote::Mint(quote.id()),
        Some(request_digest),
    )
    .await?;

    let next_issued = quote
        .amount_issued()
        .checked_add(output_sum)
        .unwrap_or_else(|| unreachable!("output_sum <= mintable_amount"));
    let next_issued_i64 =
        i64::try_from(next_issued).unwrap_or_else(|_| unreachable!("amount fits in i64"));
    let next_issued_positive = database::types::PositiveBigint::try_from(next_issued_i64)
        .unwrap_or_else(|_| unreachable!("next_issued is positive"));
    let updated =
        database::queries::mint_quotes::record_issuance(connection, &quote, next_issued_positive)
            .await?;
    assert_eq!(updated.amount_issued(), next_issued);
    crate::watch::changed::<MintQuoteWatch>(connection, &quote_digest).await?;

    Ok(Ok(MintOutcome::Minted(issued)))
}

fn mint_request_digest(
    quote_digest: database::queries::mint_quotes::QuoteDigest,
    prepared_outputs: &[PreparedOutput],
) -> database::queries::RequestDigest {
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"serialmint:nut19:mint:v1");
    hasher.update(quote_digest.to_hex().as_bytes());
    let output_count = u32::try_from(prepared_outputs.len())
        .unwrap_or_else(|_| unreachable!("prepared_outputs length fits in u32"));
    hasher.update(output_count.to_be_bytes());
    for prepared in prepared_outputs {
        hasher.update(prepared.output.amount.to_be_bytes());
        let keyset_bytes = prepared.output.keyset_id.as_bytes();
        let keyset_length = u32::try_from(keyset_bytes.len())
            .unwrap_or_else(|_| unreachable!("keyset id length fits in u32"));
        hasher.update(keyset_length.to_be_bytes());
        hasher.update(keyset_bytes);
        hasher.update(prepared.output.blinded_message.to_compressed_bytes());
    }
    database::queries::RequestDigest::new(hasher.finalize().into())
}

fn match_mint_replay(
    quote_id: database::types::MintQuoteId,
    request_digest: database::queries::RequestDigest,
    prepared_outputs: &[PreparedOutput],
    stored: &[database::queries::blind_signatures::StoredBlindSignature],
) -> Option<Vec<crate::swap::IssuedSignature>> {
    if stored.len() != prepared_outputs.len() {
        return None;
    }
    let by_blinded_message: std::collections::HashMap<
        [u8; cashu::POINT_COMPRESSED_BYTES],
        &database::queries::blind_signatures::StoredBlindSignature,
    > = stored
        .iter()
        .map(|signature| (signature.blinded_message().to_compressed_bytes(), signature))
        .collect();
    let mut replayed = Vec::with_capacity(prepared_outputs.len());
    for prepared in prepared_outputs {
        let matched =
            by_blinded_message.get(&prepared.output.blinded_message.to_compressed_bytes())?;
        if matched.mint_quote_id() != Some(quote_id)
            || matched.request_digest() != Some(request_digest)
            || matched.amount() != prepared.output.amount
            || matched.keyset_id() != prepared.output.keyset_id
        {
            return None;
        }
        replayed.push(crate::swap::IssuedSignature {
            amount: matched.amount(),
            keyset_id: matched.keyset_id(),
            blinded_signature: matched.blinded_signature(),
            dleq: matched.dleq(),
        });
    }
    Some(replayed)
}

#[cfg(test)]
mod tests {
    const CONNECTION_WAIT_MAX: database::WaitTimeout =
        database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap();

    const START_UNIX: i64 = 1_762_600_000;

    async fn setup_with_clock(
        connections: u16,
        clock: std::sync::Arc<dyn Fn() -> time::OffsetDateTime + Send + Sync>,
    ) -> (
        database::testing::TestDatabase,
        database::Pool,
        std::sync::Arc<crate::keysets::MintKeys>,
        database::queries::keysets::Keyset,
    ) {
        let test_database = database::testing::test_database().await;
        let database = database::testing::pool_with_clock(
            test_database.url(),
            std::num::NonZeroU16::new(connections).unwrap(),
            CONNECTION_WAIT_MAX,
            clock,
        )
        .unwrap();
        let mint_keys =
            std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap());
        let booted = crate::keysets::boot(&database, &mint_keys).await.unwrap();
        let crate::keysets::BootOutcome::CreatedInitial(keyset) = booted else {
            panic!("expected initial keyset creation: {booted:?}");
        };
        (test_database, database, mint_keys, keyset)
    }

    async fn setup(
        connections: u16,
    ) -> (
        database::testing::TestDatabase,
        database::Pool,
        std::sync::Arc<crate::keysets::MintKeys>,
        database::queries::keysets::Keyset,
    ) {
        let now = time::OffsetDateTime::from_unix_timestamp(START_UNIX).unwrap();
        setup_with_clock(connections, std::sync::Arc::new(move || now)).await
    }

    fn make_output(
        keyset_id: cashu::KeysetId,
        amount: u64,
        label: &str,
    ) -> (crate::swap::BlindedMessageInput, cashu::Scalar, String) {
        let secret = format!("mint-secret-{label}");
        let mut blinding_bytes = [0_u8; 32];
        for (slot, byte) in blinding_bytes.iter_mut().zip(label.as_bytes().iter().cycle()) {
            *slot = byte.wrapping_add(17);
        }
        blinding_bytes[0] |= 1;
        let blinding = cashu::Scalar::from_bytes(&blinding_bytes).unwrap();
        let blinded_message = cashu::blind(secret.as_bytes(), &blinding).unwrap();
        (crate::swap::BlindedMessageInput { amount, keyset_id, blinded_message }, blinding, secret)
    }

    #[tokio::test]
    async fn quote_record_invoice_paid_and_partial_then_full_mint_with_dleq() {
        let (_test_database, database, mint_keys, keyset) = setup(2).await;

        assert_eq!(
            crate::mint::quote(&database, database::queries::keysets::MintUnit::Sat, 0, None, None)
                .await
                .unwrap(),
            crate::mint::QuoteOutcome::AmountOutOfRange
        );
        assert_eq!(
            crate::mint::quote(
                &database,
                database::queries::keysets::MintUnit::Sat,
                crate::mint::AMOUNT_MAX + 1,
                None,
                None,
            )
            .await
            .unwrap(),
            crate::mint::QuoteOutcome::AmountOutOfRange
        );

        let description =
            database::queries::mint_quotes::QuoteDescription::new("latte".to_owned()).unwrap();
        let crate::mint::QuoteOutcome::Quoted { quote_id, quote } = crate::mint::quote(
            &database,
            database::queries::keysets::MintUnit::Sat,
            10,
            Some(description),
            None,
        )
        .await
        .unwrap() else {
            panic!("expected quoted");
        };
        assert_eq!(format!("{quote_id:?}"), "QuoteId(..)");
        assert_eq!(quote.amount(), 10);
        assert_eq!(quote.description(), Some("latte"));
        assert_eq!(
            crate::mint::MintQuoteState::from_quote(&quote),
            crate::mint::MintQuoteState::Unpaid
        );

        let (output_eight, blinding_eight, _secret_eight) =
            make_output(keyset.keyset_id(), 8, "eight");
        let (output_two, blinding_two, _secret_two) = make_output(keyset.keyset_id(), 2, "two");

        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, vec![output_eight], None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::NotPaid
        );

        let invoice = database::queries::mint_quotes::Bolt11Invoice::new(
            "lnbc100n1p0mintfeaturetest".to_owned(),
        )
        .unwrap();
        let payment_hash = database::queries::mint_quotes::PaymentHash::new([0x33; 32]);
        let recorded = crate::mint::record_invoice(
            &database,
            quote_id.digest(),
            invoice.clone(),
            payment_hash,
        )
        .await
        .unwrap();
        let crate::mint::RecordInvoiceOutcome::Recorded(with_invoice) = recorded else {
            panic!("expected Recorded: {recorded:?}");
        };
        assert_eq!(with_invoice.request(), Some(&invoice));
        assert!(with_invoice.updated_at().unix_timestamp() > quote.updated_at().unix_timestamp());

        let idempotent =
            crate::mint::record_invoice(&database, quote_id.digest(), invoice, payment_hash)
                .await
                .unwrap();
        assert!(matches!(idempotent, crate::mint::RecordInvoiceOutcome::AlreadyHasInvoice(_)));

        let index_42 = database::types::NonNegativeBigint::try_from(42).unwrap();
        let paid = crate::mint::paid(
            &database,
            vec![crate::mint::SettledInvoice {
                payment_hash,
                amount_paid_satoshis: 10,
                settle_index: index_42,
            }],
        )
        .await
        .unwrap();
        assert_eq!(paid, crate::mint::PaidOutcome { credited: 1, cursor: Some(42) });
        assert_eq!(crate::mint::read_cursor(&database).await.unwrap(), 42);

        let crate::mint::FindQuoteOutcome::Found(after_paid) =
            crate::mint::find_quote(&database, quote_id).await.unwrap()
        else {
            panic!("expected quote");
        };
        assert_eq!(
            crate::mint::MintQuoteState::from_quote(&after_paid),
            crate::mint::MintQuoteState::Paid
        );
        assert!(!<crate::mint::MintQuoteWatch as crate::watch::Watch>::is_last(&after_paid));
        assert!(
            after_paid.updated_at().unix_timestamp() > with_invoice.updated_at().unix_timestamp()
        );

        let first_mint =
            crate::mint::mint(&database, &mint_keys, quote_id, vec![output_eight], None)
                .await
                .unwrap();
        let crate::mint::MintOutcome::Minted(first_signatures) = first_mint else {
            panic!("expected Minted: {first_mint:?}");
        };
        assert_eq!(first_signatures.len(), 1);
        let derived = mint_keys.cached_keyset(keyset.keyset_id()).unwrap();
        let public_key_eight = derived.public_keys()[&8];
        cashu::verify_dleq_blind_signature(
            &public_key_eight,
            &output_eight.blinded_message,
            &first_signatures[0].blinded_signature,
            &first_signatures[0].dleq,
        )
        .unwrap();
        assert!(
            cashu::unblind(
                &first_signatures[0].blinded_signature,
                &blinding_eight,
                &public_key_eight,
            )
            .is_ok()
        );

        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, vec![output_eight], None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::Minted(first_signatures)
        );
        let (output_eight_fresh, _, _) = make_output(keyset.keyset_id(), 8, "mint-eight-fresh");
        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, vec![output_eight_fresh], None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::Unbalanced
        );

        let crate::mint::FindQuoteOutcome::Found(after_partial) =
            crate::mint::find_quote(&database, quote_id).await.unwrap()
        else {
            panic!("expected quote");
        };
        assert_eq!(after_partial.amount_issued(), 8);
        assert_eq!(
            crate::mint::MintQuoteState::from_quote(&after_partial),
            crate::mint::MintQuoteState::Paid
        );
        assert!(!<crate::mint::MintQuoteWatch as crate::watch::Watch>::is_last(&after_partial));
        assert!(
            after_partial.updated_at().unix_timestamp() > after_paid.updated_at().unix_timestamp()
        );

        let second_mint =
            crate::mint::mint(&database, &mint_keys, quote_id, vec![output_two], None)
                .await
                .unwrap();
        let crate::mint::MintOutcome::Minted(second_signatures) = second_mint else {
            panic!("expected Minted: {second_mint:?}");
        };
        let public_key_two = derived.public_keys()[&2];
        assert!(
            cashu::unblind(
                &second_signatures[0].blinded_signature,
                &blinding_two,
                &public_key_two,
            )
            .is_ok()
        );

        let crate::mint::FindQuoteOutcome::Found(after_full) =
            crate::mint::find_quote(&database, quote_id).await.unwrap()
        else {
            panic!("expected quote");
        };
        assert_eq!(after_full.amount_issued(), 10);
        assert_eq!(
            crate::mint::MintQuoteState::from_quote(&after_full),
            crate::mint::MintQuoteState::Issued
        );
        assert!(<crate::mint::MintQuoteWatch as crate::watch::Watch>::is_last(&after_full));
        assert!(
            after_full.updated_at().unix_timestamp() > after_partial.updated_at().unix_timestamp()
        );

        let (extra, _, _) = make_output(keyset.keyset_id(), 1, "extra");
        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, vec![extra], None).await.unwrap(),
            crate::mint::MintOutcome::AlreadyIssued
        );
    }

    #[tokio::test]
    async fn expired_unpaid_quote_is_refused_but_paid_quote_mints_after_expiry() {
        let current = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(START_UNIX));
        let clock_ref = std::sync::Arc::clone(&current);
        let clock = std::sync::Arc::new(move || {
            time::OffsetDateTime::from_unix_timestamp(
                clock_ref.load(std::sync::atomic::Ordering::SeqCst),
            )
            .unwrap()
        });
        let (_test_database, database, mint_keys, keyset) = setup_with_clock(2, clock).await;

        let crate::mint::QuoteOutcome::Quoted { quote_id: unpaid_id, .. } =
            crate::mint::quote(&database, database::queries::keysets::MintUnit::Sat, 4, None, None)
                .await
                .unwrap()
        else {
            panic!("expected quoted");
        };
        let crate::mint::QuoteOutcome::Quoted { quote_id: paid_id, .. } =
            crate::mint::quote(&database, database::queries::keysets::MintUnit::Sat, 4, None, None)
                .await
                .unwrap()
        else {
            panic!("expected quoted");
        };
        let invoice =
            database::queries::mint_quotes::Bolt11Invoice::new("lnbc40n1p0late".to_owned())
                .unwrap();
        let payment_hash = database::queries::mint_quotes::PaymentHash::new([0x44; 32]);
        assert!(matches!(
            crate::mint::record_invoice(&database, paid_id.digest(), invoice, payment_hash)
                .await
                .unwrap(),
            crate::mint::RecordInvoiceOutcome::Recorded(_)
        ));
        let index_one = database::types::NonNegativeBigint::try_from(1).unwrap();
        let settled = crate::mint::paid(
            &database,
            vec![crate::mint::SettledInvoice {
                payment_hash,
                amount_paid_satoshis: 4,
                settle_index: index_one,
            }],
        )
        .await
        .unwrap();
        assert_eq!(settled.credited, 1);

        current.store(START_UNIX + 3600, std::sync::atomic::Ordering::SeqCst);

        let (output_unpaid, _, _) = make_output(keyset.keyset_id(), 4, "expired-unpaid");
        assert_eq!(
            crate::mint::mint(&database, &mint_keys, unpaid_id, vec![output_unpaid], None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::Expired
        );

        let (output_paid, _, _) = make_output(keyset.keyset_id(), 4, "expired-but-paid");
        let minted = crate::mint::mint(&database, &mint_keys, paid_id, vec![output_paid], None)
            .await
            .unwrap();
        let crate::mint::MintOutcome::Minted(signatures) = minted else {
            panic!("expected Minted for expired-but-paid quote, got {minted:?}");
        };
        assert_eq!(signatures.len(), 1);
    }

    #[tokio::test]
    async fn paid_is_idempotent_caps_overpayments_and_mint_refuses_every_invalid_request() {
        let (_test_database, database, mint_keys, keyset) = setup(2).await;
        let crate::mint::QuoteOutcome::Quoted { quote_id, .. } =
            crate::mint::quote(&database, database::queries::keysets::MintUnit::Sat, 8, None, None)
                .await
                .unwrap()
        else {
            panic!("expected quoted");
        };
        let invoice =
            database::queries::mint_quotes::Bolt11Invoice::new("lnbc80n1p0errors".to_owned())
                .unwrap();
        let payment_hash = database::queries::mint_quotes::PaymentHash::new([0x66; 32]);
        let unknown_hash = database::queries::mint_quotes::PaymentHash::new([0x77; 32]);
        assert!(matches!(
            crate::mint::record_invoice(&database, quote_id.digest(), invoice, payment_hash)
                .await
                .unwrap(),
            crate::mint::RecordInvoiceOutcome::Recorded(_)
        ));

        let index_five = database::types::NonNegativeBigint::try_from(5).unwrap();
        let index_six = database::types::NonNegativeBigint::try_from(6).unwrap();
        let first_paid = crate::mint::paid(
            &database,
            vec![
                crate::mint::SettledInvoice {
                    payment_hash: unknown_hash,
                    amount_paid_satoshis: 100,
                    settle_index: index_five,
                },
                crate::mint::SettledInvoice {
                    payment_hash,
                    amount_paid_satoshis: 999,
                    settle_index: index_six,
                },
            ],
        )
        .await
        .unwrap();
        assert_eq!(first_paid, crate::mint::PaidOutcome { credited: 1, cursor: Some(6) });

        let crate::mint::FindQuoteOutcome::Found(capped) =
            crate::mint::find_quote(&database, quote_id).await.unwrap()
        else {
            panic!("expected quote");
        };
        assert_eq!(capped.amount_paid(), 8);

        let replayed = crate::mint::paid(
            &database,
            vec![crate::mint::SettledInvoice {
                payment_hash,
                amount_paid_satoshis: 8,
                settle_index: index_six,
            }],
        )
        .await
        .unwrap();
        assert_eq!(replayed, crate::mint::PaidOutcome { credited: 0, cursor: Some(6) });

        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, Vec::new(), None).await.unwrap(),
            crate::mint::MintOutcome::EmptyOutputs
        );

        let too_many: Vec<_> = (0..101)
            .map(|index| make_output(keyset.keyset_id(), 1, &format!("many-{index}")).0)
            .collect();
        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, too_many, None).await.unwrap(),
            crate::mint::MintOutcome::MaxOutputsExceeded
        );

        let (invalid_denomination, _, _) = make_output(keyset.keyset_id(), 3, "non-power");
        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, vec![invalid_denomination], None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::AmountOutOfRange
        );

        let (duplicate, _, _) = make_output(keyset.keyset_id(), 4, "dup");
        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, vec![duplicate, duplicate], None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::DuplicateOutputs
        );

        let unknown_quote =
            crate::mint::QuoteId::parse("0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b").unwrap();
        assert_eq!(
            crate::mint::mint(&database, &mint_keys, unknown_quote, vec![duplicate], None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::NotFound
        );

        let unknown_keyset_id = cashu::KeysetId::from_hex("00ffffffffffffff").unwrap();
        let (unknown_keyset_output, _, _) = make_output(unknown_keyset_id, 4, "unknown-ks");
        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, vec![unknown_keyset_output], None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::UnknownKeyset
        );

        let minted_half = crate::mint::mint(&database, &mint_keys, quote_id, vec![duplicate], None)
            .await
            .unwrap();
        assert!(matches!(minted_half, crate::mint::MintOutcome::Minted(_)));

        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, vec![duplicate], None)
                .await
                .unwrap(),
            minted_half
        );

        let mut mismatched_duplicate = duplicate;
        mismatched_duplicate.amount = 2;
        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, vec![mismatched_duplicate], None)
                .await
                .unwrap(),
            crate::mint::MintOutcome::AlreadySigned
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_double_mint_on_one_quote_succeeds_once() {
        let (_test_database, database, mint_keys, keyset) = setup(8).await;
        let crate::mint::QuoteOutcome::Quoted { quote_id, .. } =
            crate::mint::quote(&database, database::queries::keysets::MintUnit::Sat, 8, None, None)
                .await
                .unwrap()
        else {
            panic!("expected quoted");
        };
        let invoice =
            database::queries::mint_quotes::Bolt11Invoice::new("lnbc80n1p0race".to_owned())
                .unwrap();
        let payment_hash = database::queries::mint_quotes::PaymentHash::new([0x55; 32]);
        assert!(matches!(
            crate::mint::record_invoice(&database, quote_id.digest(), invoice, payment_hash)
                .await
                .unwrap(),
            crate::mint::RecordInvoiceOutcome::Recorded(_)
        ));
        let index_one = database::types::NonNegativeBigint::try_from(1).unwrap();
        let settled = crate::mint::paid(
            &database,
            vec![crate::mint::SettledInvoice {
                payment_hash,
                amount_paid_satoshis: 8,
                settle_index: index_one,
            }],
        )
        .await
        .unwrap();
        assert_eq!(settled.credited, 1);

        let workers = 8;
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(workers));
        let mut tasks = tokio::task::JoinSet::new();
        for index in 0..workers {
            let database = database.clone();
            let mint_keys = std::sync::Arc::clone(&mint_keys);
            let barrier = std::sync::Arc::clone(&barrier);
            let (output, _, _) = make_output(keyset.keyset_id(), 8, &format!("race-{index}"));
            tasks.spawn(async move {
                barrier.wait().await;
                crate::mint::mint(&database, &mint_keys, quote_id, vec![output], None)
                    .await
                    .unwrap()
            });
        }

        let mut minted = 0_usize;
        let mut already_issued = 0_usize;
        while let Some(result) = tasks.join_next().await {
            match result.unwrap() {
                crate::mint::MintOutcome::Minted(_) => minted += 1,
                crate::mint::MintOutcome::AlreadyIssued => already_issued += 1,
                other => panic!("unexpected concurrent mint outcome: {other:?}"),
            }
        }
        assert_eq!(minted, 1);
        assert_eq!(already_issued, workers - 1);
    }

    #[tokio::test]
    async fn nut20_signature_enforcement_and_nut19_mint_replay() {
        let (_test_database, database, mint_keys, keyset) = setup(2).await;
        let wallet_secret = cashu::SecretKey::from_bytes(&[0x91; 32]).unwrap();
        let wallet_pubkey = wallet_secret.public_key();
        let crate::mint::QuoteOutcome::Quoted { quote_id, quote } = crate::mint::quote(
            &database,
            database::queries::keysets::MintUnit::Sat,
            8,
            None,
            Some(wallet_pubkey),
        )
        .await
        .unwrap() else {
            panic!("expected quoted");
        };
        assert_eq!(quote.pubkey(), Some(wallet_pubkey));

        let invoice =
            database::queries::mint_quotes::Bolt11Invoice::new("lnbc80n1p0nut20".to_owned())
                .unwrap();
        let payment_hash = database::queries::mint_quotes::PaymentHash::new([0x99; 32]);
        assert!(matches!(
            crate::mint::record_invoice(&database, quote_id.digest(), invoice, payment_hash)
                .await
                .unwrap(),
            crate::mint::RecordInvoiceOutcome::Recorded(_)
        ));
        let index_one = database::types::NonNegativeBigint::try_from(1).unwrap();
        let settled = crate::mint::paid(
            &database,
            vec![crate::mint::SettledInvoice {
                payment_hash,
                amount_paid_satoshis: 8,
                settle_index: index_one,
            }],
        )
        .await
        .unwrap();
        assert_eq!(settled.credited, 1);

        let (output, _, _) = make_output(keyset.keyset_id(), 8, "nut20-out");
        assert_eq!(
            crate::mint::mint(&database, &mint_keys, quote_id, vec![output], None).await.unwrap(),
            crate::mint::MintOutcome::InvalidSignature
        );

        let nut20_outputs = [cashu::MintQuoteOutput {
            amount: output.amount,
            blinded_message: output.blinded_message,
        }];
        let message =
            cashu::mint_quote_signature_message(&quote_id.to_hyphenated_string(), &nut20_outputs);
        let signature = cashu::sign_schnorr_message(&wallet_secret, &message);

        let first =
            crate::mint::mint(&database, &mint_keys, quote_id, vec![output], Some(signature))
                .await
                .unwrap();
        let crate::mint::MintOutcome::Minted(signatures) = first else {
            panic!("expected Minted: {first:?}");
        };
        assert_eq!(signatures.len(), 1);

        let replayed =
            crate::mint::mint(&database, &mint_keys, quote_id, vec![output], Some(signature))
                .await
                .unwrap();
        assert_eq!(replayed, crate::mint::MintOutcome::Minted(signatures));

        let (other_output, _, _) = make_output(keyset.keyset_id(), 8, "nut20-other");
        let other_message = cashu::mint_quote_signature_message(
            &quote_id.to_hyphenated_string(),
            &[cashu::MintQuoteOutput {
                amount: other_output.amount,
                blinded_message: other_output.blinded_message,
            }],
        );
        let other_signature = cashu::sign_schnorr_message(&wallet_secret, &other_message);
        assert_eq!(
            crate::mint::mint(
                &database,
                &mint_keys,
                quote_id,
                vec![other_output],
                Some(other_signature),
            )
            .await
            .unwrap(),
            crate::mint::MintOutcome::AlreadyIssued
        );
    }
}
