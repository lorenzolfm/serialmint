use ctutils::CtEq as _;
use sha2::Digest as _;

pub const SPENDING_CONDITION_KEYS_MAX: usize = 16;

pub const SPENDING_CONDITION_WITNESS_SIGNATURE_MULTIPLIER: usize = 2;

pub const SPENDING_CONDITION_SIGNATURES_MAX: usize = 16;

pub const SPENDING_CONDITION_VERIFICATIONS_MAX: usize = 512;

pub const SPENDING_CONDITION_TAGS_MAX: usize = 64;

pub const SPENDING_CONDITION_TAG_ITEM_BYTES_MAX: usize = 256;

pub const HTLC_HASH_BYTES: usize = 32;

pub const HTLC_PREIMAGE_BYTES: usize = 32;

const TAG_VALUES_MAX: usize = SPENDING_CONDITION_KEYS_MAX + 1;

const NONCE_BYTES_MAX: usize = 256;

const WITNESS_BYTES_MAX: usize = 16384;

const KIND_P2PK: &str = "P2PK";

const KIND_HTLC: &str = "HTLC";

const _: () = assert!(SPENDING_CONDITION_KEYS_MAX > 0);
const _: () = assert!(SPENDING_CONDITION_WITNESS_SIGNATURE_MULTIPLIER >= 1);
const _: () = assert!(
    SPENDING_CONDITION_KEYS_MAX
        .checked_mul(SPENDING_CONDITION_WITNESS_SIGNATURE_MULTIPLIER)
        .is_some()
);
const _: () = assert!(SPENDING_CONDITION_SIGNATURES_MAX >= SPENDING_CONDITION_KEYS_MAX);
const _: () = assert!(SPENDING_CONDITION_SIGNATURES_MAX <= 32);
const _: () = assert!(
    SPENDING_CONDITION_VERIFICATIONS_MAX
        >= SPENDING_CONDITION_KEYS_MAX * SPENDING_CONDITION_SIGNATURES_MAX * 2
);
const _: () = assert!(SPENDING_CONDITION_TAGS_MAX > 0);
const _: () = assert!(SPENDING_CONDITION_TAG_ITEM_BYTES_MAX >= 66);
const _: () = assert!(TAG_VALUES_MAX == SPENDING_CONDITION_KEYS_MAX + 1);
const _: () = assert!(HTLC_HASH_BYTES == 32);
const _: () = assert!(HTLC_PREIMAGE_BYTES == 32);
const _: () = assert!(WITNESS_BYTES_MAX > SPENDING_CONDITION_SIGNATURES_MAX * 132);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureFlag {
    Inputs,
    All,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SpendingConditionProofInput<'input> {
    pub secret: &'input str,
    pub signature: crate::Point,
    pub witness: Option<&'input str>,
}

impl std::fmt::Debug for SpendingConditionProofInput<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SpendingConditionProofInput")
            .field("secret", &"..")
            .field("signature", &self.signature)
            .field("witness", &self.witness.map(|_| ".."))
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpendingConditionOutputInput {
    pub amount: u64,
    pub blinded_message: crate::Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpendingConditionOperation<'operation> {
    Swap { outputs: &'operation [SpendingConditionOutputInput] },
    Melt { outputs: &'operation [SpendingConditionOutputInput], quote_id: &'operation str },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpendingConditionError {
    UnsupportedKind,
    MalformedSecret,
    MalformedWitness,
    TooManySignatures,
    VerificationLimitExceeded,
    SignatureFlagMismatch,
    InvalidPreimage,
    InsufficientSignatures,
}

impl SpendingConditionError {
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::UnsupportedKind => "unsupported NUT-10 spending condition kind",
            Self::MalformedSecret => "malformed spending condition",
            Self::MalformedWitness => "malformed spending condition witness",
            Self::TooManySignatures => {
                "witness exceeds maximum signature count for spending condition"
            },
            Self::VerificationLimitExceeded => {
                "spending condition signature verification limit exceeded"
            },
            Self::SignatureFlagMismatch => {
                "SIG_ALL requires all inputs to share the same spending condition"
            },
            Self::InvalidPreimage => "HTLC witness preimage does not match hash",
            Self::InsufficientSignatures => "witness does not satisfy spending condition",
        }
    }
}

impl std::fmt::Display for SpendingConditionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for SpendingConditionError {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConditionKind {
    P2pk,
    Htlc,
}

struct DistinctKeySet {
    keys: Vec<crate::SchnorrVerifyingKey>,
}

impl DistinctKeySet {
    fn new() -> Self {
        Self { keys: Vec::new() }
    }

    fn push_point(&mut self, point: crate::Point) -> Result<(), SpendingConditionError> {
        assert!(self.keys.len() <= SPENDING_CONDITION_KEYS_MAX);
        if self.keys.len() >= SPENDING_CONDITION_KEYS_MAX {
            return Err(SpendingConditionError::MalformedSecret);
        }
        let verifying_key = crate::SchnorrVerifyingKey::from_point(&point);
        if self.keys.contains(&verifying_key) {
            return Err(SpendingConditionError::MalformedSecret);
        }
        self.keys.push(verifying_key);
        assert!(self.keys.len() <= SPENDING_CONDITION_KEYS_MAX);
        Ok(())
    }

    fn push_hex_keys(&mut self, raw_keys: &[String]) -> Result<(), SpendingConditionError> {
        assert_ne!(raw_keys.len(), 0);
        for raw_key in raw_keys {
            let point = crate::Point::from_hex(raw_key)
                .map_err(|_| SpendingConditionError::MalformedSecret)?;
            self.push_point(point)?;
        }
        assert_ne!(self.keys.len(), 0);
        assert!(self.keys.len() <= SPENDING_CONDITION_KEYS_MAX);
        Ok(())
    }

    fn into_multisig(
        self,
        required: Option<std::num::NonZeroUsize>,
    ) -> Result<Multisig, SpendingConditionError> {
        assert_ne!(self.keys.len(), 0);
        assert!(self.keys.len() <= SPENDING_CONDITION_KEYS_MAX);
        let required_signatures = match required {
            Some(required) => {
                if required.get() > self.keys.len() {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                required
            },
            None => std::num::NonZeroUsize::MIN,
        };
        assert!(required_signatures.get() <= self.keys.len());
        Ok(Multisig { keys: self.keys, required_signatures })
    }

    fn parse_optional_multisig(
        raw_keys: Option<&[String]>,
        required: Option<std::num::NonZeroUsize>,
    ) -> Result<Option<Multisig>, SpendingConditionError> {
        match raw_keys {
            None => {
                if required.is_some() {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                Ok(None)
            },
            Some(raw_keys) => {
                let mut set = Self::new();
                set.push_hex_keys(raw_keys)?;
                set.into_multisig(required).map(Some)
            },
        }
    }
}

struct Multisig {
    keys: Vec<crate::SchnorrVerifyingKey>,
    required_signatures: std::num::NonZeroUsize,
}

enum ConditionLock {
    P2pk { main: Multisig },
    Htlc { hash_lock: [u8; HTLC_HASH_BYTES], receiver: Option<Multisig> },
}

impl ConditionLock {
    const fn kind(&self) -> ConditionKind {
        match self {
            Self::P2pk { .. } => ConditionKind::P2pk,
            Self::Htlc { .. } => ConditionKind::Htlc,
        }
    }
}

enum Timelock {
    Permanent,
    Expires { locktime: i64, refund: Option<Multisig> },
}

enum LocktimeTag {
    Absent,
    Invalid,
    Timestamp(i64),
}

struct ParsedCondition {
    raw_data: String,
    raw_tags: Vec<Vec<String>>,
    signature_flag: SignatureFlag,
    lock: ConditionLock,
    timelock: Timelock,
}

enum ParsedSecret {
    Plain,
    Condition(ParsedCondition),
}

#[derive(serde::Deserialize)]
struct SecretBody {
    nonce: String,
    data: String,
    #[serde(default, deserialize_with = "deserialize_raw_tags")]
    tags: Vec<Vec<String>>,
}

enum SecretEnvelope {
    Plain,
    UnsupportedKind,
    Condition(ConditionKind, SecretBody),
}

struct SecretEnvelopeSeed<'flag> {
    known_kind: &'flag mut bool,
}

impl<'de> serde::de::DeserializeSeed<'de> for SecretEnvelopeSeed<'_> {
    type Value = SecretEnvelope;

    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de> serde::de::Visitor<'de> for SecretEnvelopeSeed<'_> {
    type Value = SecretEnvelope;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a NUT-10 secret array")
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let Some(kind) = seq.next_element::<RawKind>()? else {
            return Ok(SecretEnvelope::Plain);
        };
        let envelope = match kind {
            RawKind::Known(condition_kind) => {
                *self.known_kind = true;
                let Some(body) = seq.next_element::<SecretBody>()? else {
                    return Ok(SecretEnvelope::Plain);
                };
                SecretEnvelope::Condition(condition_kind, body)
            },
            RawKind::Unknown => {
                let Some(probe) = seq.next_element::<UnknownBodyProbe>()? else {
                    return Ok(SecretEnvelope::Plain);
                };
                if probe.0 { SecretEnvelope::UnsupportedKind } else { SecretEnvelope::Plain }
            },
        };
        if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            return Ok(SecretEnvelope::Plain);
        }
        Ok(envelope)
    }
}

enum RawKind {
    Known(ConditionKind),
    Unknown,
}

struct RawKindVisitor;

impl<'de> serde::Deserialize<'de> for RawKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(RawKindVisitor)
    }
}

impl serde::de::Visitor<'_> for RawKindVisitor {
    type Value = RawKind;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a spending condition kind string")
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
        Ok(match value {
            KIND_P2PK => RawKind::Known(ConditionKind::P2pk),
            KIND_HTLC => RawKind::Known(ConditionKind::Htlc),
            _ => RawKind::Unknown,
        })
    }
}

struct UnknownBodyProbe(bool);

struct UnknownBodyProbeVisitor;

impl<'de> serde::Deserialize<'de> for UnknownBodyProbe {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(UnknownBodyProbeVisitor).map(Self)
    }
}

impl<'de> serde::de::Visitor<'de> for UnknownBodyProbeVisitor {
    type Value = bool;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a NUT-10 secret object")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut nonce_is_string = false;
        let mut data_is_string = false;
        while let Some(key) = map.next_key::<UnknownBodyKey>()? {
            match key {
                UnknownBodyKey::Nonce => {
                    nonce_is_string =
                        matches!(map.next_value::<JsonValueKind>()?, JsonValueKind::String);
                },
                UnknownBodyKey::Data => {
                    data_is_string =
                        matches!(map.next_value::<JsonValueKind>()?, JsonValueKind::String);
                },
                UnknownBodyKey::Other => {
                    map.next_value::<serde::de::IgnoredAny>()?;
                },
            }
        }
        Ok(nonce_is_string && data_is_string)
    }
}

enum UnknownBodyKey {
    Nonce,
    Data,
    Other,
}

struct UnknownBodyKeyVisitor;

impl<'de> serde::Deserialize<'de> for UnknownBodyKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(UnknownBodyKeyVisitor)
    }
}

impl serde::de::Visitor<'_> for UnknownBodyKeyVisitor {
    type Value = UnknownBodyKey;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a JSON object key")
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
        Ok(match value {
            "nonce" => UnknownBodyKey::Nonce,
            "data" => UnknownBodyKey::Data,
            _ => UnknownBodyKey::Other,
        })
    }
}

enum JsonValueKind {
    String,
    NonString,
}

struct JsonValueKindVisitor;

impl<'de> serde::Deserialize<'de> for JsonValueKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(JsonValueKindVisitor)
    }
}

impl<'de> serde::de::Visitor<'de> for JsonValueKindVisitor {
    type Value = JsonValueKind;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("any JSON value")
    }

    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Self::Value, E> {
        Ok(JsonValueKind::NonString)
    }

    fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Self::Value, E> {
        Ok(JsonValueKind::NonString)
    }

    fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Self::Value, E> {
        Ok(JsonValueKind::NonString)
    }

    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Self::Value, E> {
        Ok(JsonValueKind::NonString)
    }

    fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Self::Value, E> {
        Ok(JsonValueKind::String)
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        Ok(JsonValueKind::NonString)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
        Ok(JsonValueKind::NonString)
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        while map.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?.is_some() {}
        Ok(JsonValueKind::NonString)
    }
}

struct RawTags(Vec<Vec<String>>);

fn deserialize_raw_tags<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Vec<String>>, D::Error> {
    deserializer.deserialize_option(OptionalRawTagsVisitor).map(|tags| tags.0)
}

struct OptionalRawTagsVisitor;

impl<'de> serde::de::Visitor<'de> for OptionalRawTagsVisitor {
    type Value = RawTags;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("null or an array of spending condition tags")
    }

    fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        Ok(RawTags(Vec::new()))
    }

    fn visit_some<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_seq(RawTagsVisitor).map(RawTags)
    }
}

struct RawTagsVisitor;

impl<'de> serde::de::Visitor<'de> for RawTagsVisitor {
    type Value = Vec<Vec<String>>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("an array of spending condition tags")
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut parsed = Vec::new();
        while let Some(tag) = seq.next_element::<RawTag>()? {
            if parsed.len() >= SPENDING_CONDITION_TAGS_MAX {
                return Err(serde::de::Error::custom("too many spending condition tags"));
            }
            parsed.push(tag.0);
        }
        assert!(parsed.len() <= SPENDING_CONDITION_TAGS_MAX);
        Ok(parsed)
    }
}

struct RawTag(Vec<String>);

struct RawTagVisitor;

impl<'de> serde::Deserialize<'de> for RawTag {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_seq(RawTagVisitor).map(Self)
    }
}

impl<'de> serde::de::Visitor<'de> for RawTagVisitor {
    type Value = Vec<String>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a non-empty array of spending condition tag items")
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element::<RawTagItem>()? {
            if items.len() >= TAG_VALUES_MAX {
                return Err(serde::de::Error::custom("too many spending condition tag items"));
            }
            items.push(item.0);
        }
        if items.is_empty() {
            return Err(serde::de::Error::custom("empty spending condition tag"));
        }
        assert_ne!(items.len(), 0);
        assert!(items.len() <= TAG_VALUES_MAX);
        Ok(items)
    }
}

struct RawTagItem(String);

struct RawTagItemVisitor;

impl<'de> serde::Deserialize<'de> for RawTagItem {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(RawTagItemVisitor).map(Self)
    }
}

impl serde::de::Visitor<'_> for RawTagItemVisitor {
    type Value = String;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a non-empty spending condition tag item string")
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
        if value.is_empty() || value.len() > SPENDING_CONDITION_TAG_ITEM_BYTES_MAX {
            return Err(serde::de::Error::custom("invalid spending condition tag item length"));
        }
        Ok(value.to_owned())
    }
}

#[derive(serde::Deserialize)]
struct P2pkWitnessBody {
    #[serde(default)]
    signatures: Option<Vec<String>>,
}

#[derive(serde::Deserialize)]
struct HtlcWitnessBody {
    #[serde(default)]
    preimage: Option<String>,
    #[serde(default)]
    signatures: Option<Vec<String>>,
}

struct ParsedHtlcWitness {
    preimage: Option<[u8; HTLC_PREIMAGE_BYTES]>,
    signatures: Vec<crate::SchnorrSignature>,
}

struct VerificationBudget {
    remaining: usize,
    #[cfg(test)]
    limit: usize,
}

impl VerificationBudget {
    const fn new(limit: usize) -> Self {
        Self {
            remaining: limit,
            #[cfg(test)]
            limit,
        }
    }

    fn consume(&mut self) -> Result<(), SpendingConditionError> {
        let Some(next) = self.remaining.checked_sub(1) else {
            return Err(SpendingConditionError::VerificationLimitExceeded);
        };
        assert!(next < self.remaining);
        self.remaining = next;
        #[cfg(test)]
        assert!(self.remaining < self.limit);
        Ok(())
    }

    #[cfg(test)]
    fn used(&self) -> usize {
        assert!(self.remaining <= self.limit);
        self.limit - self.remaining
    }
}

pub fn verify_spending_conditions(
    inputs: &[SpendingConditionProofInput<'_>],
    operation: SpendingConditionOperation<'_>,
    now_unix_seconds: i64,
) -> Result<(), SpendingConditionError> {
    let mut budget = VerificationBudget::new(SPENDING_CONDITION_VERIFICATIONS_MAX);
    verify_spending_conditions_with_budget(inputs, operation, now_unix_seconds, &mut budget)
}

fn verify_spending_conditions_with_budget(
    inputs: &[SpendingConditionProofInput<'_>],
    operation: SpendingConditionOperation<'_>,
    now_unix_seconds: i64,
    budget: &mut VerificationBudget,
) -> Result<(), SpendingConditionError> {
    if inputs.is_empty() {
        return Ok(());
    }
    let mut parsed = Vec::with_capacity(inputs.len());
    let mut any_sig_all = false;
    for input in inputs {
        let secret = parse_secret(input.secret)?;
        if let ParsedSecret::Condition(condition) = &secret
            && condition.signature_flag == SignatureFlag::All
        {
            any_sig_all = true;
        }
        parsed.push(secret);
    }
    assert_eq!(parsed.len(), inputs.len());

    if any_sig_all {
        assert_ne!(inputs.len(), 0);
        let ParsedSecret::Condition(first) = &parsed[0] else {
            return Err(SpendingConditionError::SignatureFlagMismatch);
        };
        if first.signature_flag != SignatureFlag::All {
            return Err(SpendingConditionError::SignatureFlagMismatch);
        }
        for other in &parsed[1..] {
            let ParsedSecret::Condition(other) = other else {
                return Err(SpendingConditionError::SignatureFlagMismatch);
            };
            if other.lock.kind() != first.lock.kind()
                || other.raw_data != first.raw_data
                || other.raw_tags != first.raw_tags
            {
                return Err(SpendingConditionError::SignatureFlagMismatch);
            }
            assert_eq!(other.signature_flag, SignatureFlag::All);
        }
        let message = aggregate_sig_all_message(inputs, operation);
        verify_condition(first, inputs[0].witness, message.as_bytes(), now_unix_seconds, budget)?;
        return Ok(());
    }

    for (input, secret) in inputs.iter().zip(&parsed) {
        if let ParsedSecret::Condition(condition) = secret {
            verify_condition(
                condition,
                input.witness,
                input.secret.as_bytes(),
                now_unix_seconds,
                budget,
            )?;
        }
    }
    Ok(())
}

fn parse_secret(secret: &str) -> Result<ParsedSecret, SpendingConditionError> {
    let trimmed = secret.trim_start_matches([' ', '\t', '\r', '\n']);
    if !trimmed.starts_with('[') {
        return Ok(ParsedSecret::Plain);
    }
    let mut known_kind = false;
    let mut deserializer = serde_json::Deserializer::from_str(trimmed);
    let envelope = match serde::de::DeserializeSeed::deserialize(
        SecretEnvelopeSeed { known_kind: &mut known_kind },
        &mut deserializer,
    ) {
        Ok(envelope) if deserializer.end().is_ok() => envelope,
        Ok(_) => return Ok(ParsedSecret::Plain),
        Err(_) => {
            if known_kind
                && serde_json::from_str::<(serde::de::IgnoredAny, serde::de::IgnoredAny)>(trimmed)
                    .is_ok()
            {
                return Err(SpendingConditionError::MalformedSecret);
            }
            return Ok(ParsedSecret::Plain);
        },
    };
    let (condition_kind, body) = match envelope {
        SecretEnvelope::Plain => return Ok(ParsedSecret::Plain),
        SecretEnvelope::UnsupportedKind => return Err(SpendingConditionError::UnsupportedKind),
        SecretEnvelope::Condition(condition_kind, body) => (condition_kind, body),
    };
    if body.nonce.is_empty() || body.nonce.len() > NONCE_BYTES_MAX {
        return Err(SpendingConditionError::MalformedSecret);
    }
    let raw_tags = body.tags;
    assert!(raw_tags.len() <= SPENDING_CONDITION_TAGS_MAX);

    let mut signature_flag: Option<SignatureFlag> = None;
    let mut pubkeys_tag: Option<&[String]> = None;
    let mut required_signatures: Option<std::num::NonZeroUsize> = None;
    let mut locktime_tag = LocktimeTag::Absent;
    let mut refund_tag: Option<&[String]> = None;
    let mut required_refund_signatures: Option<std::num::NonZeroUsize> = None;

    for tag in &raw_tags {
        assert_ne!(tag.len(), 0);
        let key = tag[0].as_str();
        let values = &tag[1..];
        match key {
            "sigflag" => {
                if signature_flag.is_some() || values.len() != 1 {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                signature_flag = Some(match values[0].as_str() {
                    "SIG_INPUTS" => SignatureFlag::Inputs,
                    "SIG_ALL" => SignatureFlag::All,
                    _ => return Err(SpendingConditionError::MalformedSecret),
                });
            },
            "pubkeys" => {
                if pubkeys_tag.is_some() || values.is_empty() {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                pubkeys_tag = Some(values);
            },
            "n_sigs" => {
                if required_signatures.is_some() || values.len() != 1 {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                required_signatures = Some(parse_positive_count(&values[0])?);
            },
            "locktime" => {
                if !matches!(locktime_tag, LocktimeTag::Absent) || values.is_empty() {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                locktime_tag = match values {
                    [raw] => match parse_unix_timestamp(raw) {
                        Some(timestamp) => LocktimeTag::Timestamp(timestamp),
                        None => LocktimeTag::Invalid,
                    },
                    _ => LocktimeTag::Invalid,
                };
            },
            "refund" => {
                if refund_tag.is_some() || values.is_empty() {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                refund_tag = Some(values);
            },
            "n_sigs_refund" => {
                if required_refund_signatures.is_some() || values.len() != 1 {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                required_refund_signatures = Some(parse_positive_count(&values[0])?);
            },
            _ => {},
        }
    }

    let lock = match condition_kind {
        ConditionKind::P2pk => {
            let primary_key = crate::Point::from_hex(&body.data)
                .map_err(|_| SpendingConditionError::MalformedSecret)?;
            let mut keys = DistinctKeySet::new();
            keys.push_point(primary_key)?;
            if let Some(extra_keys) = pubkeys_tag {
                keys.push_hex_keys(extra_keys)?;
            }
            let main = keys.into_multisig(required_signatures)?;
            ConditionLock::P2pk { main }
        },
        ConditionKind::Htlc => {
            let hash_lock = crate::hex::decode_array::<HTLC_HASH_BYTES>(&body.data)
                .map_err(|_| SpendingConditionError::MalformedSecret)?;
            let receiver =
                DistinctKeySet::parse_optional_multisig(pubkeys_tag, required_signatures)?;
            ConditionLock::Htlc { hash_lock, receiver }
        },
    };
    let refund = DistinctKeySet::parse_optional_multisig(refund_tag, required_refund_signatures)?;
    let timelock = match locktime_tag {
        LocktimeTag::Absent | LocktimeTag::Invalid => Timelock::Permanent,
        LocktimeTag::Timestamp(locktime) => Timelock::Expires { locktime, refund },
    };

    let signature_flag = match signature_flag {
        Some(flag) => flag,
        None => SignatureFlag::Inputs,
    };

    Ok(ParsedSecret::Condition(ParsedCondition {
        raw_data: body.data,
        raw_tags,
        signature_flag,
        lock,
        timelock,
    }))
}

fn parse_positive_count(raw: &str) -> Result<std::num::NonZeroUsize, SpendingConditionError> {
    assert_ne!(raw.len(), 0);
    if !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(SpendingConditionError::MalformedSecret);
    }
    let parsed = raw.parse::<usize>().map_err(|_| SpendingConditionError::MalformedSecret)?;
    std::num::NonZeroUsize::new(parsed).ok_or(SpendingConditionError::MalformedSecret)
}

fn parse_unix_timestamp(raw: &str) -> Option<i64> {
    assert_ne!(raw.len(), 0);
    if !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let Ok(timestamp) = raw.parse::<i64>() else {
        return None;
    };
    assert!(timestamp >= 0);
    Some(timestamp)
}

fn witness_signatures_max(
    condition: &ParsedCondition,
    refund_if_expired: Option<&Multisig>,
) -> usize {
    let main_required = match &condition.lock {
        ConditionLock::P2pk { main } => main.required_signatures.get(),
        ConditionLock::Htlc { receiver, .. } => match receiver {
            Some(multisig) => multisig.required_signatures.get(),
            None => 0,
        },
    };
    let refund_required = match refund_if_expired {
        Some(refund) => refund.required_signatures.get(),
        None => 0,
    };
    let needed = main_required.max(refund_required);
    assert!(needed <= SPENDING_CONDITION_KEYS_MAX);
    let allowed = needed
        .checked_mul(SPENDING_CONDITION_WITNESS_SIGNATURE_MULTIPLIER)
        .unwrap_or_else(|| unreachable!("needed <= SPENDING_CONDITION_KEYS_MAX fits in usize"))
        .min(SPENDING_CONDITION_SIGNATURES_MAX);
    assert!(allowed >= needed);
    assert!(allowed <= SPENDING_CONDITION_SIGNATURES_MAX);
    allowed
}

fn aggregate_sig_all_message(
    inputs: &[SpendingConditionProofInput<'_>],
    operation: SpendingConditionOperation<'_>,
) -> String {
    assert_ne!(inputs.len(), 0);
    let mut message = String::new();
    for input in inputs {
        message.push_str(input.secret);
        message.push_str(&input.signature.to_hex());
    }
    let (outputs, quote_id) = match operation {
        SpendingConditionOperation::Swap { outputs } => (outputs, None),
        SpendingConditionOperation::Melt { outputs, quote_id } => (outputs, Some(quote_id)),
    };
    for output in outputs {
        message.push_str(&output.amount.to_string());
        message.push_str(&output.blinded_message.to_hex());
    }
    if let Some(quote_id) = quote_id {
        message.push_str(quote_id);
    }
    assert_ne!(message.len(), 0);
    message
}

fn verify_condition(
    condition: &ParsedCondition,
    witness: Option<&str>,
    message: &[u8],
    now_unix_seconds: i64,
    budget: &mut VerificationBudget,
) -> Result<(), SpendingConditionError> {
    assert_ne!(message.len(), 0);
    let refund_if_expired = match &condition.timelock {
        Timelock::Permanent => None,
        Timelock::Expires { locktime, refund } => {
            if now_unix_seconds > *locktime {
                match refund {
                    None => return Ok(()),
                    Some(multisig) => Some(multisig),
                }
            } else {
                None
            }
        },
    };
    let signatures_max = witness_signatures_max(condition, refund_if_expired);

    match &condition.lock {
        ConditionLock::P2pk { main } => {
            let signatures = parse_p2pk_witness(witness, signatures_max)?;
            let digest: [u8; 32] = sha2::Sha256::digest(message).into();
            if has_enough_valid_signers(
                &main.keys,
                &digest,
                &signatures,
                main.required_signatures,
                budget,
            )? {
                return Ok(());
            }
            if let Some(refund) = refund_if_expired
                && has_enough_valid_signers(
                    &refund.keys,
                    &digest,
                    &signatures,
                    refund.required_signatures,
                    budget,
                )?
            {
                return Ok(());
            }
            Err(SpendingConditionError::InsufficientSignatures)
        },
        ConditionLock::Htlc { hash_lock, receiver } => {
            let parsed_witness = parse_htlc_witness(witness, signatures_max)?;
            let preimage_matches = parsed_witness.preimage.is_some_and(|preimage| {
                let preimage_digest: [u8; 32] = sha2::Sha256::digest(preimage).into();
                bool::from(preimage_digest.ct_eq(hash_lock))
            });
            let digest: [u8; 32] = sha2::Sha256::digest(message).into();

            if preimage_matches {
                match receiver {
                    None => return Ok(()),
                    Some(multisig) => {
                        if has_enough_valid_signers(
                            &multisig.keys,
                            &digest,
                            &parsed_witness.signatures,
                            multisig.required_signatures,
                            budget,
                        )? {
                            return Ok(());
                        }
                    },
                }
            }

            if let Some(refund) = refund_if_expired
                && has_enough_valid_signers(
                    &refund.keys,
                    &digest,
                    &parsed_witness.signatures,
                    refund.required_signatures,
                    budget,
                )?
            {
                return Ok(());
            }

            if preimage_matches
                || (refund_if_expired.is_some() && parsed_witness.preimage.is_none())
            {
                Err(SpendingConditionError::InsufficientSignatures)
            } else {
                Err(SpendingConditionError::InvalidPreimage)
            }
        },
    }
}

fn parse_witness_json<T: serde::de::DeserializeOwned>(
    raw: &str,
) -> Result<T, SpendingConditionError> {
    if raw.len() > WITNESS_BYTES_MAX {
        return Err(SpendingConditionError::MalformedWitness);
    }
    assert!(raw.len() <= WITNESS_BYTES_MAX);
    serde_json::from_str(raw).map_err(|_| SpendingConditionError::MalformedWitness)
}

fn parse_p2pk_witness(
    witness: Option<&str>,
    signatures_max: usize,
) -> Result<Vec<crate::SchnorrSignature>, SpendingConditionError> {
    assert!(signatures_max <= SPENDING_CONDITION_SIGNATURES_MAX);
    let Some(raw) = witness else {
        return Ok(Vec::new());
    };
    let parsed: P2pkWitnessBody = parse_witness_json(raw)?;
    parse_witness_signatures(parsed.signatures, signatures_max)
}

fn parse_htlc_witness(
    witness: Option<&str>,
    signatures_max: usize,
) -> Result<ParsedHtlcWitness, SpendingConditionError> {
    assert!(signatures_max <= SPENDING_CONDITION_SIGNATURES_MAX);
    let Some(raw) = witness else {
        return Ok(ParsedHtlcWitness { preimage: None, signatures: Vec::new() });
    };
    let parsed: HtlcWitnessBody = parse_witness_json(raw)?;
    let preimage = match parsed.preimage {
        Some(hex) => Some(
            crate::hex::decode_array::<HTLC_PREIMAGE_BYTES>(&hex)
                .map_err(|_| SpendingConditionError::MalformedWitness)?,
        ),
        None => None,
    };
    let signatures = parse_witness_signatures(parsed.signatures, signatures_max)?;
    Ok(ParsedHtlcWitness { preimage, signatures })
}

fn parse_witness_signatures(
    raw_signatures: Option<Vec<String>>,
    signatures_max: usize,
) -> Result<Vec<crate::SchnorrSignature>, SpendingConditionError> {
    assert!(signatures_max <= SPENDING_CONDITION_SIGNATURES_MAX);
    let Some(raw_signatures) = raw_signatures else {
        return Ok(Vec::new());
    };
    if raw_signatures.len() > signatures_max {
        return Err(SpendingConditionError::TooManySignatures);
    }
    let mut signatures = Vec::with_capacity(raw_signatures.len());
    for hex in raw_signatures {
        let signature = crate::SchnorrSignature::from_hex(&hex)
            .map_err(|_| SpendingConditionError::MalformedWitness)?;
        if !signatures.contains(&signature) {
            signatures.push(signature);
        }
    }
    assert!(signatures.len() <= signatures_max);
    assert!(signatures.len() <= SPENDING_CONDITION_SIGNATURES_MAX);
    Ok(signatures)
}

fn has_enough_valid_signers(
    keys: &[crate::SchnorrVerifyingKey],
    digest: &[u8; 32],
    signatures: &[crate::SchnorrSignature],
    required: std::num::NonZeroUsize,
    budget: &mut VerificationBudget,
) -> Result<bool, SpendingConditionError> {
    let required = required.get();
    assert!(required <= keys.len());
    assert!(keys.len() <= SPENDING_CONDITION_KEYS_MAX);
    assert!(signatures.len() <= SPENDING_CONDITION_SIGNATURES_MAX);
    if signatures.len() < required {
        return Ok(false);
    }
    let mut matched = 0_usize;
    let mut used_signatures = 0_u32;
    let mut remaining = keys;
    while let Some((key, rest)) = remaining.split_first() {
        if matched + remaining.len() < required {
            return Ok(false);
        }
        remaining = rest;
        for (index, signature) in signatures.iter().enumerate() {
            assert!(index < 32);
            let bit = 1_u32 << index;
            if (used_signatures & bit) != 0 {
                continue;
            }
            budget.consume()?;
            if key.verify_digest(digest, signature).is_ok() {
                used_signatures |= bit;
                matched += 1;
                let used_count = usize::try_from(used_signatures.count_ones())
                    .unwrap_or_else(|_| unreachable!("u32::BITS fits in usize"));
                assert_eq!(used_count, matched);
                assert!(matched <= required);
                if matched == required {
                    return Ok(true);
                }
                break;
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    fn keypair(byte: u8) -> (crate::SecretKey, crate::Point) {
        let secret = crate::SecretKey::from_bytes(&[byte; 32]).unwrap();
        let public = secret.public_key();
        (secret, public)
    }

    fn distinct_junk_signature(seed: u8) -> crate::SchnorrSignature {
        let (secret, _) = keypair(seed);
        crate::sign_schnorr_message(&secret, &[seed, 0xaa, 0xbb])
    }

    fn witness_json(signatures: &[crate::SchnorrSignature]) -> String {
        let list: Vec<String> = signatures.iter().map(crate::SchnorrSignature::to_hex).collect();
        serde_json::json!({ "signatures": list }).to_string()
    }

    #[test]
    fn key_by_signature_work_is_bounded_per_input_and_per_request() {
        let proof_c = crate::hash_to_curve(b"bound-test-proof").unwrap();
        let now: i64 = 1_900_000_000;

        let keys: Vec<(crate::SecretKey, crate::Point)> =
            (1_u8..=u8::try_from(super::SPENDING_CONDITION_KEYS_MAX).unwrap())
                .map(keypair)
                .collect();
        let extra_hex: Vec<String> = keys[1..].iter().map(|(_, point)| point.to_hex()).collect();

        let one_of_max_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "one-of-max",
                "data": keys[0].1.to_hex(),
                "tags": [["pubkeys", extra_hex[0], extra_hex[1], extra_hex[2], extra_hex[3],
                    extra_hex[4], extra_hex[5], extra_hex[6], extra_hex[7], extra_hex[8],
                    extra_hex[9], extra_hex[10], extra_hex[11], extra_hex[12], extra_hex[13],
                    extra_hex[14]]],
            }
        ])
        .to_string();
        let two_junk = witness_json(&[distinct_junk_signature(101), distinct_junk_signature(102)]);
        let mut budget =
            super::VerificationBudget::new(super::SPENDING_CONDITION_VERIFICATIONS_MAX);
        assert_eq!(
            super::verify_spending_conditions_with_budget(
                &[super::SpendingConditionProofInput {
                    secret: &one_of_max_secret,
                    signature: proof_c,
                    witness: Some(&two_junk),
                }],
                super::SpendingConditionOperation::Swap { outputs: &[] },
                now,
                &mut budget,
            ),
            Err(super::SpendingConditionError::InsufficientSignatures)
        );
        assert_eq!(
            budget.used(),
            super::SPENDING_CONDITION_KEYS_MAX
                * super::SPENDING_CONDITION_WITNESS_SIGNATURE_MULTIPLIER
        );

        let three_junk = witness_json(&[
            distinct_junk_signature(101),
            distinct_junk_signature(102),
            distinct_junk_signature(103),
        ]);
        let mut over_cap_budget =
            super::VerificationBudget::new(super::SPENDING_CONDITION_VERIFICATIONS_MAX);
        assert_eq!(
            super::verify_spending_conditions_with_budget(
                &[super::SpendingConditionProofInput {
                    secret: &one_of_max_secret,
                    signature: proof_c,
                    witness: Some(&three_junk),
                }],
                super::SpendingConditionOperation::Swap { outputs: &[] },
                now,
                &mut over_cap_budget,
            ),
            Err(super::SpendingConditionError::TooManySignatures)
        );
        assert_eq!(over_cap_budget.used(), 0);

        let mut pubkeys_tag = vec!["pubkeys".to_owned()];
        pubkeys_tag.extend(extra_hex.iter().cloned());
        let eight_of_max_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "eight-of-max",
                "data": keys[0].1.to_hex(),
                "tags": [pubkeys_tag.clone(), ["n_sigs", "8"]],
            }
        ])
        .to_string();
        let max_junk_sigs: Vec<crate::SchnorrSignature> = (0
            ..super::SPENDING_CONDITION_SIGNATURES_MAX)
            .map(|offset| distinct_junk_signature(u8::try_from(120 + offset).unwrap()))
            .collect();
        let max_junk_witness = witness_json(&max_junk_sigs);
        let mut eight_budget =
            super::VerificationBudget::new(super::SPENDING_CONDITION_VERIFICATIONS_MAX);
        assert_eq!(
            super::verify_spending_conditions_with_budget(
                &[super::SpendingConditionProofInput {
                    secret: &eight_of_max_secret,
                    signature: proof_c,
                    witness: Some(&max_junk_witness),
                }],
                super::SpendingConditionOperation::Swap { outputs: &[] },
                now,
                &mut eight_budget,
            ),
            Err(super::SpendingConditionError::InsufficientSignatures)
        );
        assert_eq!(
            eight_budget.used(),
            (super::SPENDING_CONDITION_KEYS_MAX - 8 + 1) * super::SPENDING_CONDITION_SIGNATURES_MAX
        );
        assert!(
            eight_budget.used()
                <= super::SPENDING_CONDITION_KEYS_MAX * super::SPENDING_CONDITION_SIGNATURES_MAX
        );

        let three_of_four_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "three-of-four",
                "data": keys[0].1.to_hex(),
                "tags": [
                    ["pubkeys", keys[1].1.to_hex(), keys[2].1.to_hex(), keys[3].1.to_hex()],
                    ["n_sigs", "3"],
                ],
            }
        ])
        .to_string();
        let mut early_exit_budget =
            super::VerificationBudget::new(super::SPENDING_CONDITION_VERIFICATIONS_MAX);
        assert_eq!(
            super::verify_spending_conditions_with_budget(
                &[super::SpendingConditionProofInput {
                    secret: &three_of_four_secret,
                    signature: proof_c,
                    witness: Some(&three_junk),
                }],
                super::SpendingConditionOperation::Swap { outputs: &[] },
                now,
                &mut early_exit_budget,
            ),
            Err(super::SpendingConditionError::InsufficientSignatures)
        );
        assert_eq!(early_exit_budget.used(), 6);

        let two_of_two_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "two-of-two",
                "data": keys[0].1.to_hex(),
                "tags": [["pubkeys", keys[1].1.to_hex()], ["n_sigs", "2"]],
            }
        ])
        .to_string();
        let two_of_two_witness = witness_json(&[
            crate::sign_schnorr_message(&keys[0].0, two_of_two_secret.as_bytes()),
            crate::sign_schnorr_message(&keys[1].0, two_of_two_secret.as_bytes()),
        ]);
        let mut skip_matched_budget =
            super::VerificationBudget::new(super::SPENDING_CONDITION_VERIFICATIONS_MAX);
        super::verify_spending_conditions_with_budget(
            &[super::SpendingConditionProofInput {
                secret: &two_of_two_secret,
                signature: proof_c,
                witness: Some(&two_of_two_witness),
            }],
            super::SpendingConditionOperation::Swap { outputs: &[] },
            now,
            &mut skip_matched_budget,
        )
        .unwrap();
        assert_eq!(skip_matched_budget.used(), 2);

        let two_of_two_offset_witness = witness_json(&[
            distinct_junk_signature(149),
            crate::sign_schnorr_message(&keys[0].0, two_of_two_secret.as_bytes()),
            crate::sign_schnorr_message(&keys[1].0, two_of_two_secret.as_bytes()),
        ]);
        let mut skip_nonzero_index_budget =
            super::VerificationBudget::new(super::SPENDING_CONDITION_VERIFICATIONS_MAX);
        super::verify_spending_conditions_with_budget(
            &[super::SpendingConditionProofInput {
                secret: &two_of_two_secret,
                signature: proof_c,
                witness: Some(&two_of_two_offset_witness),
            }],
            super::SpendingConditionOperation::Swap { outputs: &[] },
            now,
            &mut skip_nonzero_index_budget,
        )
        .unwrap();
        assert_eq!(skip_nonzero_index_budget.used(), 4);

        let two_of_three_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "two-of-three",
                "data": keys[0].1.to_hex(),
                "tags": [
                    ["pubkeys", keys[1].1.to_hex(), keys[2].1.to_hex()],
                    ["n_sigs", "2"],
                ],
            }
        ])
        .to_string();
        let two_of_three_witness = witness_json(&[
            crate::sign_schnorr_message(&keys[0].0, two_of_three_secret.as_bytes()),
            distinct_junk_signature(150),
            crate::sign_schnorr_message(&keys[1].0, two_of_three_secret.as_bytes()),
        ]);
        let mut break_budget =
            super::VerificationBudget::new(super::SPENDING_CONDITION_VERIFICATIONS_MAX);
        super::verify_spending_conditions_with_budget(
            &[super::SpendingConditionProofInput {
                secret: &two_of_three_secret,
                signature: proof_c,
                witness: Some(&two_of_three_witness),
            }],
            super::SpendingConditionOperation::Swap { outputs: &[] },
            now,
            &mut break_budget,
        )
        .unwrap();
        assert_eq!(break_budget.used(), 3);

        let mut exact_limit_budget = super::VerificationBudget::new(3);
        super::verify_spending_conditions_with_budget(
            &[super::SpendingConditionProofInput {
                secret: &two_of_three_secret,
                signature: proof_c,
                witness: Some(&two_of_three_witness),
            }],
            super::SpendingConditionOperation::Swap { outputs: &[] },
            now,
            &mut exact_limit_budget,
        )
        .unwrap();
        assert_eq!(exact_limit_budget.used(), 3);

        let mut under_limit_budget = super::VerificationBudget::new(2);
        assert_eq!(
            super::verify_spending_conditions_with_budget(
                &[super::SpendingConditionProofInput {
                    secret: &two_of_three_secret,
                    signature: proof_c,
                    witness: Some(&two_of_three_witness),
                }],
                super::SpendingConditionOperation::Swap { outputs: &[] },
                now,
                &mut under_limit_budget,
            ),
            Err(super::SpendingConditionError::VerificationLimitExceeded)
        );
        assert_eq!(under_limit_budget.used(), 2);

        let refund_keys: Vec<String> = (40_u8
            ..40_u8 + u8::try_from(super::SPENDING_CONDITION_KEYS_MAX).unwrap())
            .map(|byte| keypair(byte).1.to_hex())
            .collect();
        let mut refund_tag = vec!["refund".to_owned()];
        refund_tag.extend(refund_keys);
        let expired_both_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "expired-both",
                "data": keys[0].1.to_hex(),
                "tags": [
                    pubkeys_tag.clone(),
                    ["n_sigs", "8"],
                    ["locktime", (now - 1).to_string()],
                    refund_tag,
                    ["n_sigs_refund", "8"],
                ],
            }
        ])
        .to_string();
        let mut expired_budget =
            super::VerificationBudget::new(super::SPENDING_CONDITION_VERIFICATIONS_MAX);
        assert_eq!(
            super::verify_spending_conditions_with_budget(
                &[super::SpendingConditionProofInput {
                    secret: &expired_both_secret,
                    signature: proof_c,
                    witness: Some(&max_junk_witness),
                }],
                super::SpendingConditionOperation::Swap { outputs: &[] },
                now,
                &mut expired_budget,
            ),
            Err(super::SpendingConditionError::InsufficientSignatures)
        );
        assert_eq!(expired_budget.used(), 288);
        assert!(expired_budget.used() <= super::SPENDING_CONDITION_VERIFICATIONS_MAX);

        let mut valid_heavy_inputs: Vec<(String, String)> = Vec::new();
        for index in 0..5_u8 {
            let secret = serde_json::json!([
                "P2PK",
                {
                    "nonce": format!("heavy-valid-{index}"),
                    "data": keys[0].1.to_hex(),
                    "tags": [pubkeys_tag.clone(), ["n_sigs", "8"]],
                }
            ])
            .to_string();
            let mut sigs: Vec<crate::SchnorrSignature> =
                (0..8_u8).map(|offset| distinct_junk_signature(180 + offset)).collect();
            for (secret_key, _) in &keys[8..16] {
                sigs.push(crate::sign_schnorr_message(secret_key, secret.as_bytes()));
            }
            valid_heavy_inputs.push((secret, witness_json(&sigs)));
        }
        let proof_inputs: Vec<super::SpendingConditionProofInput<'_>> = valid_heavy_inputs
            .iter()
            .map(|(secret, witness)| super::SpendingConditionProofInput {
                secret,
                signature: proof_c,
                witness: Some(witness),
            })
            .collect();
        let mut request_budget =
            super::VerificationBudget::new(super::SPENDING_CONDITION_VERIFICATIONS_MAX);
        assert_eq!(
            super::verify_spending_conditions_with_budget(
                &proof_inputs,
                super::SpendingConditionOperation::Swap { outputs: &[] },
                now,
                &mut request_budget,
            ),
            Err(super::SpendingConditionError::VerificationLimitExceeded)
        );
        assert_eq!(request_budget.used(), super::SPENDING_CONDITION_VERIFICATIONS_MAX);

        let locktime_future_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "future-refund-cap",
                "data": keys[0].1.to_hex(),
                "tags": [
                    ["locktime", (now + 60).to_string()],
                    ["refund", keys[1].1.to_hex(), keys[2].1.to_hex(), keys[3].1.to_hex()],
                    ["n_sigs_refund", "3"],
                ],
            }
        ])
        .to_string();
        let mut future_refund_budget =
            super::VerificationBudget::new(super::SPENDING_CONDITION_VERIFICATIONS_MAX);
        assert_eq!(
            super::verify_spending_conditions_with_budget(
                &[super::SpendingConditionProofInput {
                    secret: &locktime_future_secret,
                    signature: proof_c,
                    witness: Some(&three_junk),
                }],
                super::SpendingConditionOperation::Swap { outputs: &[] },
                now,
                &mut future_refund_budget,
            ),
            Err(super::SpendingConditionError::TooManySignatures)
        );
        assert_eq!(future_refund_budget.used(), 0);

        let mut active_refund_budget =
            super::VerificationBudget::new(super::SPENDING_CONDITION_VERIFICATIONS_MAX);
        assert_eq!(
            super::verify_spending_conditions_with_budget(
                &[super::SpendingConditionProofInput {
                    secret: &locktime_future_secret,
                    signature: proof_c,
                    witness: Some(&three_junk),
                }],
                super::SpendingConditionOperation::Swap { outputs: &[] },
                now + 61,
                &mut active_refund_budget,
            ),
            Err(super::SpendingConditionError::InsufficientSignatures)
        );
        assert!(active_refund_budget.used() > 0);

        let zero_sig_witness = serde_json::json!({ "signatures": ["00".repeat(64)] }).to_string();
        let mut malformed_sig_budget =
            super::VerificationBudget::new(super::SPENDING_CONDITION_VERIFICATIONS_MAX);
        assert_eq!(
            super::verify_spending_conditions_with_budget(
                &[super::SpendingConditionProofInput {
                    secret: &one_of_max_secret,
                    signature: proof_c,
                    witness: Some(&zero_sig_witness),
                }],
                super::SpendingConditionOperation::Swap { outputs: &[] },
                now,
                &mut malformed_sig_budget,
            ),
            Err(super::SpendingConditionError::MalformedWitness)
        );
        assert_eq!(malformed_sig_budget.used(), 0);

        let hash_only_htlc = serde_json::json!([
            "HTLC",
            {
                "nonce": "hash-only-cap",
                "data": "ec4916dd28fc4c10d78e287ca5d9cc51ee1ae73cbfde08c6b37324cbfaac8bc5",
            }
        ])
        .to_string();
        let htlc_extra_sig = serde_json::json!({
            "preimage": "0000000000000000000000000000000000000000000000000000000000000001",
            "signatures": [distinct_junk_signature(200).to_hex()],
        })
        .to_string();
        let mut htlc_cap_budget =
            super::VerificationBudget::new(super::SPENDING_CONDITION_VERIFICATIONS_MAX);
        assert_eq!(
            super::verify_spending_conditions_with_budget(
                &[super::SpendingConditionProofInput {
                    secret: &hash_only_htlc,
                    signature: proof_c,
                    witness: Some(&htlc_extra_sig),
                }],
                super::SpendingConditionOperation::Swap { outputs: &[] },
                now,
                &mut htlc_cap_budget,
            ),
            Err(super::SpendingConditionError::TooManySignatures)
        );
        assert_eq!(htlc_cap_budget.used(), 0);
    }

    #[test]
    fn secret_visitors_describe_expected_types() {
        struct Expecting<'visitor, V>(&'visitor V);

        impl<'de, V: serde::de::Visitor<'de>> std::fmt::Display for Expecting<'_, V> {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.expecting(formatter)
            }
        }

        let mut known_kind = false;
        let seed = super::SecretEnvelopeSeed { known_kind: &mut known_kind };
        assert_ne!(Expecting(&seed).to_string(), "");
        assert_ne!(Expecting(&super::RawKindVisitor).to_string(), "");
        assert_ne!(Expecting(&super::UnknownBodyProbeVisitor).to_string(), "");
        assert_ne!(Expecting(&super::UnknownBodyKeyVisitor).to_string(), "");
        assert_ne!(Expecting(&super::JsonValueKindVisitor).to_string(), "");
        assert_ne!(Expecting(&super::OptionalRawTagsVisitor).to_string(), "");
        assert_ne!(Expecting(&super::RawTagsVisitor).to_string(), "");
        assert_ne!(Expecting(&super::RawTagVisitor).to_string(), "");
        assert_ne!(Expecting(&super::RawTagItemVisitor).to_string(), "");
    }
}
