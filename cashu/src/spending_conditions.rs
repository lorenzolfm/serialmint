use ctutils::CtEq as _;
use sha2::Digest as _;

pub const SPENDING_CONDITION_KEYS_MAX: usize = 64;

pub const SPENDING_CONDITION_SIGNATURES_MAX: usize = 64;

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
const _: () = assert!(SPENDING_CONDITION_SIGNATURES_MAX > 0);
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
    SignatureFlagMismatch,
    InvalidPreimage,
    InsufficientSignatures,
}

impl std::fmt::Display for SpendingConditionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedKind => {
                formatter.write_str("unsupported NUT-10 spending condition kind")
            },
            Self::MalformedSecret => formatter.write_str("malformed spending condition"),
            Self::MalformedWitness => formatter.write_str("malformed spending condition witness"),
            Self::SignatureFlagMismatch => formatter
                .write_str("SIG_ALL requires all inputs to share the same spending condition"),
            Self::InvalidPreimage => {
                formatter.write_str("HTLC witness preimage does not match hash")
            },
            Self::InsufficientSignatures => {
                formatter.write_str("witness does not satisfy spending condition")
            },
        }
    }
}

impl std::error::Error for SpendingConditionError {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConditionKind {
    P2pk,
    Htlc,
}

struct DistinctKeySet {
    keys: Vec<crate::Point>,
    x_coordinates: std::collections::HashSet<[u8; 32]>,
}

impl DistinctKeySet {
    fn new() -> Self {
        Self { keys: Vec::new(), x_coordinates: std::collections::HashSet::new() }
    }

    fn push_point(&mut self, point: crate::Point) -> Result<(), SpendingConditionError> {
        assert_eq!(self.keys.len(), self.x_coordinates.len());
        if self.keys.len() >= SPENDING_CONDITION_KEYS_MAX {
            return Err(SpendingConditionError::MalformedSecret);
        }
        if !self.x_coordinates.insert(x_coordinate(&point)) {
            return Err(SpendingConditionError::MalformedSecret);
        }
        self.keys.push(point);
        assert_eq!(self.keys.len(), self.x_coordinates.len());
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
        assert_eq!(self.keys.len(), self.x_coordinates.len());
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
    keys: Vec<crate::Point>,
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
    #[serde(default)]
    tags: Option<serde_json::Value>,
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

pub fn verify_spending_conditions(
    inputs: &[SpendingConditionProofInput<'_>],
    operation: SpendingConditionOperation<'_>,
    now_unix_seconds: i64,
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
        verify_condition(first, inputs[0].witness, message.as_bytes(), now_unix_seconds)?;
        return Ok(());
    }

    for (input, secret) in inputs.iter().zip(&parsed) {
        if let ParsedSecret::Condition(condition) = secret {
            verify_condition(condition, input.witness, input.secret.as_bytes(), now_unix_seconds)?;
        }
    }
    Ok(())
}

fn is_nut10_secret_body(value: &serde_json::Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    object.get("nonce").is_some_and(serde_json::Value::is_string)
        && object.get("data").is_some_and(serde_json::Value::is_string)
}

fn parse_secret(secret: &str) -> Result<ParsedSecret, SpendingConditionError> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(secret) else {
        return Ok(ParsedSecret::Plain);
    };
    let Some(array) = value.as_array() else {
        return Ok(ParsedSecret::Plain);
    };
    if array.len() != 2 {
        return Ok(ParsedSecret::Plain);
    }
    let Some(kind) = array[0].as_str() else {
        return Ok(ParsedSecret::Plain);
    };
    let condition_kind = match kind {
        KIND_P2PK => ConditionKind::P2pk,
        KIND_HTLC => ConditionKind::Htlc,
        _ => {
            if is_nut10_secret_body(&array[1]) {
                return Err(SpendingConditionError::UnsupportedKind);
            }
            return Ok(ParsedSecret::Plain);
        },
    };
    let (parsed_kind, body): (String, SecretBody) =
        serde_json::from_str(secret).map_err(|_| SpendingConditionError::MalformedSecret)?;
    assert_eq!(parsed_kind, kind);
    if body.nonce.is_empty() || body.nonce.len() > NONCE_BYTES_MAX {
        return Err(SpendingConditionError::MalformedSecret);
    }
    let raw_tags = parse_raw_tags(body.tags.as_ref())?;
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

fn parse_raw_tags(
    value: Option<&serde_json::Value>,
) -> Result<Vec<Vec<String>>, SpendingConditionError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let Some(tags) = value.as_array() else {
        return Err(SpendingConditionError::MalformedSecret);
    };
    if tags.len() > SPENDING_CONDITION_TAGS_MAX {
        return Err(SpendingConditionError::MalformedSecret);
    }
    let mut parsed = Vec::with_capacity(tags.len());
    for entry in tags {
        let Some(items) = entry.as_array() else {
            return Err(SpendingConditionError::MalformedSecret);
        };
        if items.is_empty() || items.len() > TAG_VALUES_MAX {
            return Err(SpendingConditionError::MalformedSecret);
        }
        let mut tag = Vec::with_capacity(items.len());
        for item in items {
            let Some(text) = item.as_str() else {
                return Err(SpendingConditionError::MalformedSecret);
            };
            if text.is_empty() || text.len() > SPENDING_CONDITION_TAG_ITEM_BYTES_MAX {
                return Err(SpendingConditionError::MalformedSecret);
            }
            tag.push(text.to_owned());
        }
        assert_ne!(tag.len(), 0);
        assert!(tag.len() <= TAG_VALUES_MAX);
        parsed.push(tag);
    }
    assert!(parsed.len() <= SPENDING_CONDITION_TAGS_MAX);
    Ok(parsed)
}

fn x_coordinate(point: &crate::Point) -> [u8; 32] {
    let compressed = point.to_compressed_bytes();
    let mut x = [0_u8; 32];
    x.copy_from_slice(&compressed[1..]);
    x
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

    match &condition.lock {
        ConditionLock::P2pk { main } => {
            let signatures = parse_p2pk_witness(witness)?;
            let digest: [u8; 32] = sha2::Sha256::digest(message).into();
            if has_enough_valid_signers(&main.keys, &digest, &signatures, main.required_signatures)
            {
                return Ok(());
            }
            if let Some(refund) = refund_if_expired
                && has_enough_valid_signers(
                    &refund.keys,
                    &digest,
                    &signatures,
                    refund.required_signatures,
                )
            {
                return Ok(());
            }
            Err(SpendingConditionError::InsufficientSignatures)
        },
        ConditionLock::Htlc { hash_lock, receiver } => {
            let parsed_witness = parse_htlc_witness(witness)?;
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
                        ) {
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
                )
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
) -> Result<Vec<crate::SchnorrSignature>, SpendingConditionError> {
    let Some(raw) = witness else {
        return Ok(Vec::new());
    };
    let parsed: P2pkWitnessBody = parse_witness_json(raw)?;
    parse_witness_signatures(parsed.signatures)
}

fn parse_htlc_witness(witness: Option<&str>) -> Result<ParsedHtlcWitness, SpendingConditionError> {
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
    let signatures = parse_witness_signatures(parsed.signatures)?;
    Ok(ParsedHtlcWitness { preimage, signatures })
}

fn parse_witness_signatures(
    raw_signatures: Option<Vec<String>>,
) -> Result<Vec<crate::SchnorrSignature>, SpendingConditionError> {
    let Some(raw_signatures) = raw_signatures else {
        return Ok(Vec::new());
    };
    if raw_signatures.len() > SPENDING_CONDITION_SIGNATURES_MAX {
        return Err(SpendingConditionError::MalformedWitness);
    }
    let mut seen = std::collections::HashSet::with_capacity(raw_signatures.len());
    let mut signatures = Vec::with_capacity(raw_signatures.len());
    for hex in raw_signatures {
        let signature = crate::SchnorrSignature::from_hex(&hex)
            .map_err(|_| SpendingConditionError::MalformedWitness)?;
        if seen.insert(*signature.as_bytes()) {
            signatures.push(signature);
        }
    }
    assert!(signatures.len() <= SPENDING_CONDITION_SIGNATURES_MAX);
    Ok(signatures)
}

fn has_enough_valid_signers(
    keys: &[crate::Point],
    digest: &[u8; 32],
    signatures: &[crate::SchnorrSignature],
    required: std::num::NonZeroUsize,
) -> bool {
    let required = required.get();
    assert!(required <= keys.len());
    assert!(keys.len() <= SPENDING_CONDITION_KEYS_MAX);
    assert!(signatures.len() <= SPENDING_CONDITION_SIGNATURES_MAX);
    if signatures.len() < required {
        return false;
    }
    let mut matched = 0_usize;
    let mut remaining = keys;
    while let Some((key, rest)) = remaining.split_first() {
        if matched + remaining.len() < required {
            return false;
        }
        remaining = rest;
        if signatures
            .iter()
            .any(|signature| crate::verify_schnorr_digest(key, digest, signature).is_ok())
        {
            matched += 1;
            assert!(matched <= required);
            if matched == required {
                return true;
            }
        }
    }
    false
}
