use crate::Run as _;
use diesel::expression::SelectableHelper as _;
use diesel::expression_methods::ExpressionMethods as _;
use diesel::query_dsl::QueryDsl as _;
use sha2::Digest as _;
use std::io::Write as _;

pub const DIGEST_BYTES: usize = 32;

pub const DESCRIPTION_LENGTH_MAX: usize = 512;

pub const BOLT11_LENGTH_MAX: usize = 4096;

pub const BATCH_MAX: std::num::NonZeroU16 = std::num::NonZeroU16::new(100).unwrap();

const _: () = assert!(size_of::<sha2::digest::Output<sha2::Sha256>>() == DIGEST_BYTES);

#[derive(
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::Sha256)]
pub struct QuoteDigest([u8; DIGEST_BYTES]);

impl std::fmt::Debug for QuoteDigest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("QuoteDigest(..)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidQuoteDigest;

impl std::fmt::Display for InvalidQuoteDigest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("is not 64 lowercase hexadecimal characters")
    }
}

impl std::error::Error for InvalidQuoteDigest {}

impl QuoteDigest {
    #[must_use]
    pub fn from_uuidv7(quote_id: crate::types::Uuidv7) -> Self {
        Self(sha2::Sha256::digest(quote_id.as_bytes()).into())
    }

    #[must_use]
    pub fn to_hex(self) -> String {
        encode_lower_hex(&self.0)
    }

    pub fn from_hex(text: &str) -> Result<Self, InvalidQuoteDigest> {
        decode_lower_hex_32(text).map(Self).ok_or(InvalidQuoteDigest)
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::Sha256, diesel::pg::Pg> for QuoteDigest {
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::Binary, diesel::pg::Pg>::to_sql(
            self.0.as_slice(),
            &mut out.reborrow(),
        )
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::Sha256, diesel::pg::Pg>
    for QuoteDigest
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let raw: Vec<u8> =
            diesel::deserialize::FromSql::<diesel::sql_types::Binary, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        let array: [u8; DIGEST_BYTES] = raw.try_into().map_err(|raw: Vec<u8>| {
            format!("a quote_sha256 of {} bytes, where sha256 is {DIGEST_BYTES}", raw.len())
        })?;
        Ok(Self(array))
    }
}

#[derive(
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    diesel::expression::AsExpression,
    diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::Sha256)]
pub struct PaymentHash([u8; DIGEST_BYTES]);

impl std::fmt::Debug for PaymentHash {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "PaymentHash({})", encode_lower_hex(&self.0))
    }
}

impl PaymentHash {
    #[must_use]
    pub const fn new(bytes: [u8; DIGEST_BYTES]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; DIGEST_BYTES] {
        &self.0
    }

    #[must_use]
    pub fn to_hex(self) -> String {
        encode_lower_hex(&self.0)
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::Sha256, diesel::pg::Pg> for PaymentHash {
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::Binary, diesel::pg::Pg>::to_sql(
            self.0.as_slice(),
            &mut out.reborrow(),
        )
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::Sha256, diesel::pg::Pg>
    for PaymentHash
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let raw: Vec<u8> =
            diesel::deserialize::FromSql::<diesel::sql_types::Binary, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        let array: [u8; DIGEST_BYTES] = raw.try_into().map_err(|raw: Vec<u8>| {
            format!("a payment_hash of {} bytes, where sha256 is {DIGEST_BYTES}", raw.len())
        })?;
        Ok(Self(array))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bolt11InvoiceError {
    TooLong,
    InvalidFormat,
}

impl std::fmt::Display for Bolt11InvoiceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLong => write!(formatter, "exceeds {BOLT11_LENGTH_MAX} bytes"),
            Self::InvalidFormat => {
                formatter.write_str("is not a lowercase BOLT-11 payment request")
            },
        }
    }
}

impl std::error::Error for Bolt11InvoiceError {}

#[derive(
    Debug, Clone, PartialEq, Eq, diesel::expression::AsExpression, diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::Bolt11)]
pub struct Bolt11Invoice(String);

impl Bolt11Invoice {
    pub fn new(raw: String) -> Result<Self, Bolt11InvoiceError> {
        if raw.len() > BOLT11_LENGTH_MAX {
            return Err(Bolt11InvoiceError::TooLong);
        }
        if !is_valid_bolt11(&raw) {
            return Err(Bolt11InvoiceError::InvalidFormat);
        }
        Ok(Self(raw))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn into_string(self) -> String {
        self.0
    }
}

const fn is_bech32_data_byte(byte: u8) -> bool {
    matches!(byte, b'0' | b'2'..=b'9' | b'a' | b'c'..=b'h' | b'j'..=b'n' | b'p'..=b'z')
}

fn is_valid_bolt11(text: &str) -> bool {
    let after_prefix = text
        .strip_prefix("lnbcrt")
        .or_else(|| text.strip_prefix("lntbs"))
        .or_else(|| text.strip_prefix("lnbc"))
        .or_else(|| text.strip_prefix("lntb"))
        .or_else(|| text.strip_prefix("lnsb"));
    let Some(after_prefix) = after_prefix else {
        return false;
    };
    let Some((amount_part, data_part)) = after_prefix.rsplit_once('1') else {
        return false;
    };
    if data_part.is_empty() || !data_part.bytes().all(is_bech32_data_byte) {
        return false;
    }
    if amount_part.is_empty() {
        return true;
    }
    let digits = match amount_part.as_bytes().last() {
        Some(b'm' | b'u' | b'n' | b'p') => &amount_part[..amount_part.len() - 1],
        _ => amount_part,
    };
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

impl diesel::serialize::ToSql<crate::schema::sql_types::Bolt11, diesel::pg::Pg> for Bolt11Invoice {
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        out.write_all(self.0.as_bytes())?;
        Ok(diesel::serialize::IsNull::No)
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::Bolt11, diesel::pg::Pg>
    for Bolt11Invoice
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let raw: String =
            diesel::deserialize::FromSql::<diesel::sql_types::Text, diesel::pg::Pg>::from_sql(
                bytes,
            )?;
        Self::new(raw).map_err(|error| format!("a bolt11 that is invalid: {error}").into())
    }
}

#[derive(Debug, PartialEq)]
pub enum QuoteDescriptionError {
    Text(crate::types::NonEmptyTextError),
    TooLong,
}

impl std::fmt::Display for QuoteDescriptionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(error) => error.fmt(formatter),
            Self::TooLong => write!(formatter, "exceeds {DESCRIPTION_LENGTH_MAX} bytes"),
        }
    }
}

impl std::error::Error for QuoteDescriptionError {}

#[derive(Debug, Clone, PartialEq)]
pub struct QuoteDescription(crate::types::NonEmptyText);

impl QuoteDescription {
    pub fn new(raw: String) -> Result<Self, QuoteDescriptionError> {
        if raw.len() > DESCRIPTION_LENGTH_MAX {
            return Err(QuoteDescriptionError::TooLong);
        }
        let text =
            crate::types::NonEmptyText::try_from(raw).map_err(QuoteDescriptionError::Text)?;
        Ok(Self(text))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MintQuoteInvoice {
    request: Bolt11Invoice,
    payment_hash: PaymentHash,
}

impl MintQuoteInvoice {
    #[must_use]
    pub const fn request(&self) -> &Bolt11Invoice {
        &self.request
    }

    #[must_use]
    pub const fn payment_hash(&self) -> PaymentHash {
        self.payment_hash
    }
}

#[derive(Debug, Clone, PartialEq)]
struct QuoteCore {
    id: crate::types::MintQuoteId,
    quote_digest: QuoteDigest,
    unit: crate::queries::keysets::MintUnit,
    amount: std::num::NonZeroU64,
    description: Option<QuoteDescription>,
    created_at: time::OffsetDateTime,
    expires_at: time::OffsetDateTime,
    updated_at: time::OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AwaitingInvoiceQuote {
    core: QuoteCore,
}

impl AwaitingInvoiceQuote {
    #[must_use]
    pub const fn id(&self) -> crate::types::MintQuoteId {
        self.core.id
    }

    #[must_use]
    pub const fn quote_digest(&self) -> QuoteDigest {
        self.core.quote_digest
    }

    #[must_use]
    pub const fn unit(&self) -> crate::queries::keysets::MintUnit {
        self.core.unit
    }

    #[must_use]
    pub const fn amount(&self) -> std::num::NonZeroU64 {
        self.core.amount
    }

    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.core.description.as_ref().map(QuoteDescription::as_str)
    }

    #[must_use]
    pub const fn description_text(&self) -> Option<&QuoteDescription> {
        self.core.description.as_ref()
    }

    #[must_use]
    pub const fn created_at(&self) -> time::OffsetDateTime {
        self.core.created_at
    }

    #[must_use]
    pub const fn expires_at(&self) -> time::OffsetDateTime {
        self.core.expires_at
    }

    #[must_use]
    pub const fn updated_at(&self) -> time::OffsetDateTime {
        self.core.updated_at
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct UnpaidQuote {
    core: QuoteCore,
    invoice: MintQuoteInvoice,
}

impl UnpaidQuote {
    #[must_use]
    pub const fn id(&self) -> crate::types::MintQuoteId {
        self.core.id
    }

    #[must_use]
    pub const fn quote_digest(&self) -> QuoteDigest {
        self.core.quote_digest
    }

    #[must_use]
    pub const fn unit(&self) -> crate::queries::keysets::MintUnit {
        self.core.unit
    }

    #[must_use]
    pub const fn amount(&self) -> std::num::NonZeroU64 {
        self.core.amount
    }

    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.core.description.as_ref().map(QuoteDescription::as_str)
    }

    #[must_use]
    pub const fn created_at(&self) -> time::OffsetDateTime {
        self.core.created_at
    }

    #[must_use]
    pub const fn expires_at(&self) -> time::OffsetDateTime {
        self.core.expires_at
    }

    #[must_use]
    pub const fn updated_at(&self) -> time::OffsetDateTime {
        self.core.updated_at
    }

    #[must_use]
    pub const fn invoice(&self) -> &MintQuoteInvoice {
        &self.invoice
    }

    #[must_use]
    pub const fn request(&self) -> &Bolt11Invoice {
        self.invoice.request()
    }

    #[must_use]
    pub const fn payment_hash(&self) -> PaymentHash {
        self.invoice.payment_hash()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PaidQuote {
    core: QuoteCore,
    invoice: MintQuoteInvoice,
    amount_paid: std::num::NonZeroU64,
    amount_issued: u64,
    paid_at: time::OffsetDateTime,
}

impl PaidQuote {
    #[must_use]
    pub const fn id(&self) -> crate::types::MintQuoteId {
        self.core.id
    }

    #[must_use]
    pub const fn quote_digest(&self) -> QuoteDigest {
        self.core.quote_digest
    }

    #[must_use]
    pub const fn unit(&self) -> crate::queries::keysets::MintUnit {
        self.core.unit
    }

    #[must_use]
    pub const fn amount(&self) -> std::num::NonZeroU64 {
        self.core.amount
    }

    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.core.description.as_ref().map(QuoteDescription::as_str)
    }

    #[must_use]
    pub const fn created_at(&self) -> time::OffsetDateTime {
        self.core.created_at
    }

    #[must_use]
    pub const fn expires_at(&self) -> time::OffsetDateTime {
        self.core.expires_at
    }

    #[must_use]
    pub const fn updated_at(&self) -> time::OffsetDateTime {
        self.core.updated_at
    }

    #[must_use]
    pub const fn invoice(&self) -> &MintQuoteInvoice {
        &self.invoice
    }

    #[must_use]
    pub const fn request(&self) -> &Bolt11Invoice {
        self.invoice.request()
    }

    #[must_use]
    pub const fn payment_hash(&self) -> PaymentHash {
        self.invoice.payment_hash()
    }

    #[must_use]
    pub const fn amount_paid(&self) -> std::num::NonZeroU64 {
        self.amount_paid
    }

    #[must_use]
    pub const fn amount_issued(&self) -> u64 {
        self.amount_issued
    }

    #[must_use]
    pub const fn mintable_amount(&self) -> std::num::NonZeroU64 {
        let Some(remaining) =
            std::num::NonZeroU64::new(self.amount_paid.get() - self.amount_issued)
        else {
            unreachable!()
        };
        remaining
    }

    #[must_use]
    pub const fn paid_at(&self) -> time::OffsetDateTime {
        self.paid_at
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IssuedQuote {
    core: QuoteCore,
    invoice: MintQuoteInvoice,
    amount_paid: std::num::NonZeroU64,
    paid_at: time::OffsetDateTime,
    issued_at: time::OffsetDateTime,
}

impl IssuedQuote {
    #[must_use]
    pub const fn id(&self) -> crate::types::MintQuoteId {
        self.core.id
    }

    #[must_use]
    pub const fn quote_digest(&self) -> QuoteDigest {
        self.core.quote_digest
    }

    #[must_use]
    pub const fn unit(&self) -> crate::queries::keysets::MintUnit {
        self.core.unit
    }

    #[must_use]
    pub const fn amount(&self) -> std::num::NonZeroU64 {
        self.core.amount
    }

    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.core.description.as_ref().map(QuoteDescription::as_str)
    }

    #[must_use]
    pub const fn created_at(&self) -> time::OffsetDateTime {
        self.core.created_at
    }

    #[must_use]
    pub const fn expires_at(&self) -> time::OffsetDateTime {
        self.core.expires_at
    }

    #[must_use]
    pub const fn updated_at(&self) -> time::OffsetDateTime {
        self.core.updated_at
    }

    #[must_use]
    pub const fn invoice(&self) -> &MintQuoteInvoice {
        &self.invoice
    }

    #[must_use]
    pub const fn request(&self) -> &Bolt11Invoice {
        self.invoice.request()
    }

    #[must_use]
    pub const fn payment_hash(&self) -> PaymentHash {
        self.invoice.payment_hash()
    }

    #[must_use]
    pub const fn amount_paid(&self) -> std::num::NonZeroU64 {
        self.amount_paid
    }

    #[must_use]
    pub const fn amount_issued(&self) -> std::num::NonZeroU64 {
        self.amount_paid
    }

    #[must_use]
    pub const fn paid_at(&self) -> time::OffsetDateTime {
        self.paid_at
    }

    #[must_use]
    pub const fn issued_at(&self) -> time::OffsetDateTime {
        self.issued_at
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum MintQuote {
    AwaitingInvoice(AwaitingInvoiceQuote),
    Unpaid(UnpaidQuote),
    Paid(PaidQuote),
    Issued(IssuedQuote),
}

impl From<AwaitingInvoiceQuote> for MintQuote {
    fn from(quote: AwaitingInvoiceQuote) -> Self {
        Self::AwaitingInvoice(quote)
    }
}

impl From<UnpaidQuote> for MintQuote {
    fn from(quote: UnpaidQuote) -> Self {
        Self::Unpaid(quote)
    }
}

impl From<PaidQuote> for MintQuote {
    fn from(quote: PaidQuote) -> Self {
        Self::Paid(quote)
    }
}

impl From<IssuedQuote> for MintQuote {
    fn from(quote: IssuedQuote) -> Self {
        Self::Issued(quote)
    }
}

impl MintQuote {
    const fn core(&self) -> &QuoteCore {
        match self {
            Self::AwaitingInvoice(quote) => &quote.core,
            Self::Unpaid(quote) => &quote.core,
            Self::Paid(quote) => &quote.core,
            Self::Issued(quote) => &quote.core,
        }
    }

    #[must_use]
    pub const fn id(&self) -> crate::types::MintQuoteId {
        self.core().id
    }

    #[must_use]
    pub const fn quote_digest(&self) -> QuoteDigest {
        self.core().quote_digest
    }

    #[must_use]
    pub const fn unit(&self) -> crate::queries::keysets::MintUnit {
        self.core().unit
    }

    #[must_use]
    pub const fn amount(&self) -> std::num::NonZeroU64 {
        self.core().amount
    }

    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.core().description.as_ref().map(QuoteDescription::as_str)
    }

    #[must_use]
    pub const fn created_at(&self) -> time::OffsetDateTime {
        self.core().created_at
    }

    #[must_use]
    pub const fn expires_at(&self) -> time::OffsetDateTime {
        self.core().expires_at
    }

    #[must_use]
    pub const fn updated_at(&self) -> time::OffsetDateTime {
        self.core().updated_at
    }

    #[must_use]
    pub const fn invoice(&self) -> Option<&MintQuoteInvoice> {
        match self {
            Self::AwaitingInvoice(_) => None,
            Self::Unpaid(quote) => Some(&quote.invoice),
            Self::Paid(quote) => Some(&quote.invoice),
            Self::Issued(quote) => Some(&quote.invoice),
        }
    }

    #[must_use]
    pub const fn request(&self) -> Option<&Bolt11Invoice> {
        match self.invoice() {
            Some(invoice) => Some(invoice.request()),
            None => None,
        }
    }

    #[must_use]
    pub const fn payment_hash(&self) -> Option<PaymentHash> {
        match self.invoice() {
            Some(invoice) => Some(invoice.payment_hash()),
            None => None,
        }
    }

    #[must_use]
    pub const fn amount_paid(&self) -> u64 {
        match self {
            Self::AwaitingInvoice(_) | Self::Unpaid(_) => 0,
            Self::Paid(quote) => quote.amount_paid.get(),
            Self::Issued(quote) => quote.amount_paid.get(),
        }
    }

    #[must_use]
    pub const fn amount_issued(&self) -> u64 {
        match self {
            Self::AwaitingInvoice(_) | Self::Unpaid(_) => 0,
            Self::Paid(quote) => quote.amount_issued,
            Self::Issued(quote) => quote.amount_paid.get(),
        }
    }

    #[must_use]
    pub const fn mintable_amount(&self) -> u64 {
        match self {
            Self::Paid(quote) => quote.mintable_amount().get(),
            Self::AwaitingInvoice(_) | Self::Unpaid(_) | Self::Issued(_) => 0,
        }
    }

    #[must_use]
    pub const fn paid_at(&self) -> Option<time::OffsetDateTime> {
        match self {
            Self::AwaitingInvoice(_) | Self::Unpaid(_) => None,
            Self::Paid(quote) => Some(quote.paid_at),
            Self::Issued(quote) => Some(quote.paid_at),
        }
    }

    #[must_use]
    pub const fn issued_at(&self) -> Option<time::OffsetDateTime> {
        match self {
            Self::Issued(quote) => Some(quote.issued_at),
            Self::AwaitingInvoice(_) | Self::Unpaid(_) | Self::Paid(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecordedIssuance {
    Partial(PaidQuote),
    Full(IssuedQuote),
}

impl RecordedIssuance {
    #[must_use]
    pub const fn amount_issued(&self) -> u64 {
        match self {
            Self::Partial(quote) => quote.amount_issued,
            Self::Full(quote) => quote.amount_paid.get(),
        }
    }

    #[must_use]
    pub fn into_quote(self) -> MintQuote {
        match self {
            Self::Partial(quote) => MintQuote::Paid(quote),
            Self::Full(quote) => MintQuote::Issued(quote),
        }
    }
}

#[derive(Clone, diesel::deserialize::Queryable, diesel::expression::Selectable)]
#[diesel(table_name = crate::schema::mint_quotes, check_for_backend(diesel::pg::Pg))]
struct Row {
    id: crate::types::MintQuoteId,
    quote_sha256: QuoteDigest,
    unit: crate::queries::keysets::MintUnit,
    amount: crate::types::PositiveBigint,
    description: Option<crate::types::NonEmptyText>,
    created_at: time::OffsetDateTime,
    expires_at: time::OffsetDateTime,
    updated_at: time::OffsetDateTime,
    request: Option<Bolt11Invoice>,
    payment_hash: Option<PaymentHash>,
    amount_paid: crate::types::NonNegativeBigint,
    amount_issued: crate::types::NonNegativeBigint,
    paid_at: Option<time::OffsetDateTime>,
    issued_at: Option<time::OffsetDateTime>,
}

impl Row {
    fn into_mint_quote(self) -> Result<MintQuote, crate::Error> {
        let Self {
            id,
            quote_sha256,
            unit,
            amount,
            description,
            created_at,
            expires_at,
            updated_at,
            request,
            payment_hash,
            amount_paid,
            amount_issued,
            paid_at,
            issued_at,
        } = self;
        let amount_raw =
            u64::try_from(*amount).unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
        let amount = std::num::NonZeroU64::new(amount_raw)
            .unwrap_or_else(|| unreachable!("positive_bigint is positive"));
        let amount_paid = u64::try_from(*amount_paid)
            .unwrap_or_else(|_| unreachable!("non_negative_bigint fits in u64"));
        let amount_issued = u64::try_from(*amount_issued)
            .unwrap_or_else(|_| unreachable!("non_negative_bigint fits in u64"));
        let invoice = match (request, payment_hash) {
            (None, None) => None,
            (Some(request), Some(payment_hash)) => Some(MintQuoteInvoice { request, payment_hash }),
            _ => {
                return Err(deserialization_error(
                    "mint_quote has mismatched request and payment_hash",
                ));
            },
        };
        let description = description
            .map(|text| {
                QuoteDescription::new(text.into_string()).map_err(|error| {
                    deserialization_error(&format!("mint_quote description is invalid: {error}"))
                })
            })
            .transpose()?;
        if created_at < time::OffsetDateTime::UNIX_EPOCH
            || expires_at <= created_at
            || updated_at < created_at
            || amount_paid > amount.get()
            || amount_issued > amount_paid
        {
            return Err(deserialization_error("mint_quote violates core invariants"));
        }
        let core = QuoteCore {
            id,
            quote_digest: quote_sha256,
            unit,
            amount,
            description,
            created_at,
            expires_at,
            updated_at,
        };
        match (invoice, paid_at, issued_at) {
            (None, None, None) if amount_paid == 0 && amount_issued == 0 => {
                Ok(MintQuote::AwaitingInvoice(AwaitingInvoiceQuote { core }))
            },
            (Some(invoice), None, None) if amount_paid == 0 && amount_issued == 0 => {
                Ok(MintQuote::Unpaid(UnpaidQuote { core, invoice }))
            },
            (Some(invoice), Some(paid_at), None)
                if amount_paid > 0
                    && amount_issued < amount_paid
                    && paid_at >= created_at
                    && updated_at >= paid_at =>
            {
                let amount_paid = std::num::NonZeroU64::new(amount_paid)
                    .unwrap_or_else(|| unreachable!("guarded amount_paid > 0"));
                Ok(MintQuote::Paid(PaidQuote {
                    core,
                    invoice,
                    amount_paid,
                    amount_issued,
                    paid_at,
                }))
            },
            (Some(invoice), Some(paid_at), Some(issued_at))
                if amount_paid > 0
                    && amount_issued == amount_paid
                    && paid_at >= created_at
                    && issued_at >= paid_at
                    && updated_at >= issued_at =>
            {
                let amount_paid = std::num::NonZeroU64::new(amount_paid)
                    .unwrap_or_else(|| unreachable!("guarded amount_paid > 0"));
                Ok(MintQuote::Issued(IssuedQuote {
                    core,
                    invoice,
                    amount_paid,
                    paid_at,
                    issued_at,
                }))
            },
            _ => Err(deserialization_error("mint_quote violates state invariants")),
        }
    }
}

fn deserialization_error(message: &str) -> crate::Error {
    crate::Error::Query(diesel::result::Error::DeserializationError(message.to_owned().into()))
}

fn next_updated_at(
    previous: time::OffsetDateTime,
    minimum: time::OffsetDateTime,
) -> time::OffsetDateTime {
    let floor = previous + time::Duration::SECOND;
    let next = if minimum >= floor { minimum } else { floor };
    assert!(next.unix_timestamp() > previous.unix_timestamp());
    assert!(next >= minimum);
    next
}

pub async fn create(
    connection: &mut crate::WriteConnection<'_>,
    quote_digest: QuoteDigest,
    unit: crate::queries::keysets::MintUnit,
    amount: crate::types::PositiveBigint,
    description: Option<&QuoteDescription>,
    expires_in: std::time::Duration,
) -> Result<AwaitingInvoiceQuote, crate::Error> {
    assert!(
        expires_in >= std::time::Duration::from_micros(1),
        "mint quote expiry duration must be at least one microsecond"
    );
    let now = connection.now();
    let expires_at = now.get() + expires_in;
    let zero = crate::types::NonNegativeBigint::try_from(0)
        .unwrap_or_else(|_| unreachable!("0 is non-negative"));
    let row: Row = diesel::insert_into(crate::schema::mint_quotes::table)
        .values((
            crate::schema::mint_quotes::quote_sha256.eq(quote_digest),
            crate::schema::mint_quotes::unit.eq(unit),
            crate::schema::mint_quotes::amount.eq(amount),
            crate::schema::mint_quotes::description.eq(description.map(|text| &text.0)),
            crate::schema::mint_quotes::created_at.eq(now),
            crate::schema::mint_quotes::expires_at.eq(expires_at),
            crate::schema::mint_quotes::updated_at.eq(now),
            crate::schema::mint_quotes::request.eq(None::<Bolt11Invoice>),
            crate::schema::mint_quotes::payment_hash.eq(None::<PaymentHash>),
            crate::schema::mint_quotes::amount_paid.eq(zero),
            crate::schema::mint_quotes::amount_issued.eq(zero),
            crate::schema::mint_quotes::paid_at.eq(None::<time::OffsetDateTime>),
            crate::schema::mint_quotes::issued_at.eq(None::<time::OffsetDateTime>),
        ))
        .returning(Row::as_select())
        .get_one(connection)
        .await?;
    let expected_amount =
        u64::try_from(*amount).unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
    match row.into_mint_quote()? {
        MintQuote::AwaitingInvoice(quote) => {
            assert_eq!(quote.quote_digest(), quote_digest);
            assert_eq!(quote.unit(), unit);
            assert_eq!(quote.amount().get(), expected_amount);
            assert_eq!(quote.created_at(), now.get());
            assert!(quote.expires_at() > quote.created_at());
            Ok(quote)
        },
        _ => Err(deserialization_error("created mint_quote is not awaiting invoice")),
    }
}

pub async fn find_by_digest(
    connection: &mut crate::ReadConnection<'_>,
    quote_digest: QuoteDigest,
) -> Result<Option<MintQuote>, crate::Error> {
    let row = crate::schema::mint_quotes::table
        .filter(crate::schema::mint_quotes::quote_sha256.eq(quote_digest))
        .select(Row::as_select())
        .load_at_most_one(connection)
        .await?;
    let quote = row.map(Row::into_mint_quote).transpose()?;
    if let Some(found) = &quote {
        assert_eq!(found.quote_digest(), quote_digest);
    }
    Ok(quote)
}

pub async fn find_by_digests(
    connection: &mut crate::ReadConnection<'_>,
    quote_digests: &[QuoteDigest],
) -> Result<Vec<MintQuote>, crate::Error> {
    assert!(
        quote_digests.len() <= usize::from(BATCH_MAX.get()),
        "quote_digests length {} exceeded BATCH_MAX",
        quote_digests.len()
    );
    if quote_digests.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<Row> = crate::schema::mint_quotes::table
        .filter(crate::schema::mint_quotes::quote_sha256.eq_any(quote_digests))
        .select(Row::as_select())
        .load_at_most(connection, BATCH_MAX.get())
        .await?;
    let quotes: Vec<MintQuote> =
        rows.into_iter().map(Row::into_mint_quote).collect::<Result<_, _>>()?;
    assert!(quotes.len() <= quote_digests.len());
    Ok(quotes)
}

pub async fn find_by_payment_hashes(
    connection: &mut crate::ReadConnection<'_>,
    payment_hashes: &[PaymentHash],
) -> Result<Vec<MintQuote>, crate::Error> {
    assert!(
        payment_hashes.len() <= usize::from(BATCH_MAX.get()),
        "payment_hashes length {} exceeded BATCH_MAX",
        payment_hashes.len()
    );
    if payment_hashes.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<Row> = crate::schema::mint_quotes::table
        .filter(crate::schema::mint_quotes::payment_hash.eq_any(payment_hashes))
        .select(Row::as_select())
        .load_at_most(connection, BATCH_MAX.get())
        .await?;
    let quotes: Vec<MintQuote> =
        rows.into_iter().map(Row::into_mint_quote).collect::<Result<_, _>>()?;
    assert!(quotes.len() <= payment_hashes.len());
    Ok(quotes)
}

pub async fn record_invoice(
    connection: &mut crate::WriteConnection<'_>,
    quote: &AwaitingInvoiceQuote,
    request: &Bolt11Invoice,
    payment_hash: PaymentHash,
) -> Result<UnpaidQuote, crate::Error> {
    let now = connection.now();
    let updated_at = next_updated_at(quote.updated_at(), now.get());
    let target = crate::schema::mint_quotes::table
        .find(quote.id())
        .filter(crate::schema::mint_quotes::request.is_null())
        .filter(crate::schema::mint_quotes::payment_hash.is_null());
    let row: Row = diesel::update(target)
        .set((
            crate::schema::mint_quotes::request.eq(Some(request)),
            crate::schema::mint_quotes::payment_hash.eq(Some(payment_hash)),
            crate::schema::mint_quotes::updated_at.eq(updated_at),
        ))
        .returning(Row::as_select())
        .get_one(connection)
        .await?;
    match row.into_mint_quote()? {
        MintQuote::Unpaid(updated) => {
            assert_eq!(updated.id(), quote.id());
            assert_eq!(updated.request(), request);
            assert_eq!(updated.payment_hash(), payment_hash);
            assert!(updated.updated_at().unix_timestamp() > quote.updated_at().unix_timestamp());
            Ok(updated)
        },
        _ => Err(deserialization_error("mint_quote after record_invoice is not unpaid")),
    }
}

pub async fn mark_paid(
    connection: &mut crate::WriteConnection<'_>,
    quote: &UnpaidQuote,
    amount_paid: crate::types::PositiveBigint,
) -> Result<PaidQuote, crate::Error> {
    let amount_paid_u64 =
        u64::try_from(*amount_paid).unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
    assert!(amount_paid_u64 <= quote.amount().get(), "amount_paid exceeds quoted amount");
    let now = connection.now();
    let paid_at = if now.get() >= quote.created_at() { now.get() } else { quote.created_at() };
    let updated_at = next_updated_at(quote.updated_at(), paid_at);
    let amount_paid_stored = crate::types::NonNegativeBigint::try_from(*amount_paid)
        .unwrap_or_else(|_| unreachable!("positive_bigint is non-negative"));
    let target = crate::schema::mint_quotes::table
        .find(quote.id())
        .filter(crate::schema::mint_quotes::paid_at.is_null())
        .filter(crate::schema::mint_quotes::request.is_not_null());
    let row: Row = diesel::update(target)
        .set((
            crate::schema::mint_quotes::amount_paid.eq(amount_paid_stored),
            crate::schema::mint_quotes::paid_at.eq(Some(paid_at)),
            crate::schema::mint_quotes::updated_at.eq(updated_at),
        ))
        .returning(Row::as_select())
        .get_one(connection)
        .await?;
    match row.into_mint_quote()? {
        MintQuote::Paid(updated) => {
            assert_eq!(updated.id(), quote.id());
            assert_eq!(updated.amount_paid().get(), amount_paid_u64);
            assert!(updated.updated_at().unix_timestamp() > quote.updated_at().unix_timestamp());
            Ok(updated)
        },
        _ => Err(deserialization_error("mint_quote after mark_paid is not paid")),
    }
}

pub async fn record_issuance(
    connection: &mut crate::WriteConnection<'_>,
    quote: &PaidQuote,
    new_amount_issued: crate::types::PositiveBigint,
) -> Result<RecordedIssuance, crate::Error> {
    let paid_at = quote.paid_at();
    let new_issued_u64 = u64::try_from(*new_amount_issued)
        .unwrap_or_else(|_| unreachable!("positive_bigint fits in u64"));
    assert!(new_issued_u64 > quote.amount_issued(), "new_amount_issued must strictly increase");
    assert!(new_issued_u64 <= quote.amount_paid().get(), "new_amount_issued exceeds amount_paid");
    let now = connection.now();
    let clamped_now = if now.get() >= paid_at { now.get() } else { paid_at };
    let updated_at = next_updated_at(quote.updated_at(), clamped_now);
    let previous_issued = crate::types::NonNegativeBigint::try_from(
        i64::try_from(quote.amount_issued())
            .unwrap_or_else(|_| unreachable!("stored amount_issued fits in i64")),
    )
    .unwrap_or_else(|_| unreachable!("stored amount_issued is non-negative"));
    let next_issued = crate::types::NonNegativeBigint::try_from(*new_amount_issued)
        .unwrap_or_else(|_| unreachable!("positive_bigint is non-negative"));
    let issued_at =
        if new_issued_u64 == quote.amount_paid().get() { Some(clamped_now) } else { None };
    let target = crate::schema::mint_quotes::table
        .find(quote.id())
        .filter(crate::schema::mint_quotes::paid_at.is_not_null())
        .filter(crate::schema::mint_quotes::issued_at.is_null())
        .filter(crate::schema::mint_quotes::amount_issued.eq(previous_issued));
    let row: Row = diesel::update(target)
        .set((
            crate::schema::mint_quotes::amount_issued.eq(next_issued),
            crate::schema::mint_quotes::issued_at.eq(issued_at),
            crate::schema::mint_quotes::updated_at.eq(updated_at),
        ))
        .returning(Row::as_select())
        .get_one(connection)
        .await?;
    match row.into_mint_quote()? {
        MintQuote::Paid(updated) => {
            assert_eq!(updated.id(), quote.id());
            assert_eq!(updated.amount_issued(), new_issued_u64);
            assert!(new_issued_u64 < quote.amount_paid().get());
            assert!(updated.updated_at().unix_timestamp() > quote.updated_at().unix_timestamp());
            Ok(RecordedIssuance::Partial(updated))
        },
        MintQuote::Issued(updated) => {
            assert_eq!(updated.id(), quote.id());
            assert_eq!(updated.amount_issued().get(), new_issued_u64);
            assert_eq!(new_issued_u64, quote.amount_paid().get());
            assert!(updated.updated_at().unix_timestamp() > quote.updated_at().unix_timestamp());
            Ok(RecordedIssuance::Full(updated))
        },
        _ => Err(deserialization_error("mint_quote after record_issuance is not paid or issued")),
    }
}

fn encode_lower_hex(bytes: &[u8; DIGEST_BYTES]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(DIGEST_BYTES * 2);
    for &byte in bytes {
        output.push(char::from(DIGITS[usize::from(byte >> 4)]));
        output.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    output
}

fn decode_lower_hex_32(text: &str) -> Option<[u8; DIGEST_BYTES]> {
    let raw = text.as_bytes();
    if raw.len() != DIGEST_BYTES * 2 {
        return None;
    }
    let mut bytes = [0_u8; DIGEST_BYTES];
    let (pairs, remainder) = raw.as_chunks::<2>();
    assert_eq!(remainder, b"");
    for (slot, pair) in bytes.iter_mut().zip(pairs) {
        let high = decode_lower_hex_nibble(pair[0])?;
        let low = decode_lower_hex_nibble(pair[1])?;
        *slot = (high << 4) | low;
    }
    Some(bytes)
}

const fn decode_lower_hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}
