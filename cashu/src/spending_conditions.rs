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

struct Multisig {
    keys: Vec<crate::Point>,
    required_signatures: usize,
}

impl Multisig {
    fn new(
        keys: Vec<crate::Point>,
        required: Option<usize>,
    ) -> Result<Option<Self>, SpendingConditionError> {
        assert!(keys.len() <= SPENDING_CONDITION_KEYS_MAX);
        if keys.is_empty() {
            if required.is_some() {
                return Err(SpendingConditionError::MalformedSecret);
            }
            return Ok(None);
        }
        let required_signatures = match required {
            Some(required) => {
                assert!(required > 0);
                if required > keys.len() {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                required
            },
            None => 1,
        };
        assert!(required_signatures > 0);
        assert!(required_signatures <= keys.len());
        Ok(Some(Self { keys, required_signatures }))
    }
}

enum ConditionLock {
    P2pk { main: Multisig },
    Htlc { hash_lock: [u8; HTLC_HASH_BYTES], receiver: Option<Multisig> },
}

struct ParsedCondition {
    kind: ConditionKind,
    raw_data: String,
    raw_tags: Vec<Vec<String>>,
    signature_flag: SignatureFlag,
    lock: ConditionLock,
    locktime: Option<i64>,
    refund: Option<Multisig>,
}

enum ParsedSecret {
    Plain,
    Condition(ParsedCondition),
}

#[derive(serde::Deserialize)]
struct WitnessBody {
    #[serde(default)]
    preimage: Option<String>,
    #[serde(default)]
    signatures: Option<Vec<String>>,
}

struct ParsedWitness {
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

    if any_sig_all {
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
            if other.kind != first.kind
                || other.raw_data != first.raw_data
                || other.raw_tags != first.raw_tags
            {
                return Err(SpendingConditionError::SignatureFlagMismatch);
            }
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
    let Some(object) = array[1].as_object() else {
        return Err(SpendingConditionError::MalformedSecret);
    };
    let Some(nonce) = object.get("nonce").and_then(serde_json::Value::as_str) else {
        return Err(SpendingConditionError::MalformedSecret);
    };
    if nonce.is_empty() || nonce.len() > NONCE_BYTES_MAX {
        return Err(SpendingConditionError::MalformedSecret);
    }
    let Some(raw_data) = object.get("data").and_then(serde_json::Value::as_str) else {
        return Err(SpendingConditionError::MalformedSecret);
    };
    let raw_tags = parse_raw_tags(object.get("tags"))?;

    let mut main_keys = Vec::new();
    let mut main_x_coordinates = std::collections::HashSet::new();
    let hash_lock = match condition_kind {
        ConditionKind::P2pk => {
            let primary_key = crate::Point::from_hex(raw_data)
                .map_err(|_| SpendingConditionError::MalformedSecret)?;
            assert!(main_x_coordinates.insert(x_coordinate(&primary_key)));
            main_keys.push(primary_key);
            None
        },
        ConditionKind::Htlc => {
            let hash = crate::hex::decode_array::<HTLC_HASH_BYTES>(raw_data)
                .map_err(|_| SpendingConditionError::MalformedSecret)?;
            Some(hash)
        },
    };

    let mut refund_keys = Vec::new();
    let mut refund_x_coordinates = std::collections::HashSet::new();

    let mut signature_flag = SignatureFlag::Inputs;
    let mut seen_signature_flag = false;
    let mut required_signatures: Option<usize> = None;
    let mut locktime: Option<Option<i64>> = None;
    let mut required_refund_signatures: Option<usize> = None;
    let mut seen_pubkeys_tag = false;
    let mut seen_refund_tag = false;

    for tag in &raw_tags {
        let key = tag[0].as_str();
        let values = &tag[1..];
        match key {
            "sigflag" => {
                if seen_signature_flag || values.len() != 1 {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                seen_signature_flag = true;
                signature_flag = match values[0].as_str() {
                    "SIG_INPUTS" => SignatureFlag::Inputs,
                    "SIG_ALL" => SignatureFlag::All,
                    _ => return Err(SpendingConditionError::MalformedSecret),
                };
            },
            "pubkeys" => {
                if seen_pubkeys_tag || values.is_empty() {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                seen_pubkeys_tag = true;
                for raw_key in values {
                    if main_keys.len() >= SPENDING_CONDITION_KEYS_MAX {
                        return Err(SpendingConditionError::MalformedSecret);
                    }
                    let point = crate::Point::from_hex(raw_key)
                        .map_err(|_| SpendingConditionError::MalformedSecret)?;
                    if !main_x_coordinates.insert(x_coordinate(&point)) {
                        return Err(SpendingConditionError::MalformedSecret);
                    }
                    main_keys.push(point);
                }
            },
            "n_sigs" => {
                if required_signatures.is_some() || values.len() != 1 {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                let parsed = parse_positive_usize(&values[0])?;
                required_signatures = Some(parsed);
            },
            "locktime" => {
                if locktime.is_some() || values.is_empty() {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                let parsed =
                    if values.len() == 1 { parse_unix_timestamp(&values[0]) } else { None };
                locktime = Some(parsed);
            },
            "refund" => {
                if seen_refund_tag || values.is_empty() {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                seen_refund_tag = true;
                for raw_key in values {
                    if refund_keys.len() >= SPENDING_CONDITION_KEYS_MAX {
                        return Err(SpendingConditionError::MalformedSecret);
                    }
                    let point = crate::Point::from_hex(raw_key)
                        .map_err(|_| SpendingConditionError::MalformedSecret)?;
                    if !refund_x_coordinates.insert(x_coordinate(&point)) {
                        return Err(SpendingConditionError::MalformedSecret);
                    }
                    refund_keys.push(point);
                }
            },
            "n_sigs_refund" => {
                if required_refund_signatures.is_some() || values.len() != 1 {
                    return Err(SpendingConditionError::MalformedSecret);
                }
                let parsed = parse_positive_usize(&values[0])?;
                required_refund_signatures = Some(parsed);
            },
            _ => {},
        }
    }

    let main_multisig = Multisig::new(main_keys, required_signatures)?;
    let refund = Multisig::new(refund_keys, required_refund_signatures)?;
    let lock = match (condition_kind, hash_lock, main_multisig) {
        (ConditionKind::P2pk, None, Some(main)) => ConditionLock::P2pk { main },
        (ConditionKind::Htlc, Some(hash_lock), receiver) => {
            ConditionLock::Htlc { hash_lock, receiver }
        },
        _ => unreachable!("P2PK always has a primary key; HTLC always has a hash lock"),
    };

    Ok(ParsedSecret::Condition(ParsedCondition {
        kind: condition_kind,
        raw_data: raw_data.to_owned(),
        raw_tags,
        signature_flag,
        lock,
        locktime: locktime.flatten(),
        refund,
    }))
}

fn parse_positive_usize(raw: &str) -> Result<usize, SpendingConditionError> {
    if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(SpendingConditionError::MalformedSecret);
    }
    let parsed = raw.parse::<usize>().map_err(|_| SpendingConditionError::MalformedSecret)?;
    if parsed == 0 {
        return Err(SpendingConditionError::MalformedSecret);
    }
    Ok(parsed)
}

fn parse_unix_timestamp(raw: &str) -> Option<i64> {
    if !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let Ok(timestamp) = raw.parse::<i64>() else {
        return None;
    };
    Some(timestamp)
}

fn parse_raw_tags(
    value: Option<&serde_json::Value>,
) -> Result<Vec<Vec<String>>, SpendingConditionError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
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
        parsed.push(tag);
    }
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
    message
}

fn verify_condition(
    condition: &ParsedCondition,
    witness: Option<&str>,
    message: &[u8],
    now_unix_seconds: i64,
) -> Result<(), SpendingConditionError> {
    let expired = condition.locktime.is_some_and(|locktime| now_unix_seconds > locktime);
    if expired && condition.refund.is_none() {
        return Ok(());
    }

    match &condition.lock {
        ConditionLock::P2pk { main } => {
            let parsed_witness = parse_witness(witness, false)?;
            let digest: [u8; 32] = sha2::Sha256::digest(message).into();
            if has_enough_valid_signers(
                &main.keys,
                &digest,
                &parsed_witness.signatures,
                main.required_signatures,
            ) {
                return Ok(());
            }
            if expired
                && let Some(refund) = &condition.refund
                && has_enough_valid_signers(
                    &refund.keys,
                    &digest,
                    &parsed_witness.signatures,
                    refund.required_signatures,
                )
            {
                return Ok(());
            }
            Err(SpendingConditionError::InsufficientSignatures)
        },
        ConditionLock::Htlc { hash_lock, receiver } => {
            let parsed_witness = parse_witness(witness, true)?;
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

            if expired
                && let Some(refund) = &condition.refund
                && has_enough_valid_signers(
                    &refund.keys,
                    &digest,
                    &parsed_witness.signatures,
                    refund.required_signatures,
                )
            {
                return Ok(());
            }

            if preimage_matches || (expired && parsed_witness.preimage.is_none()) {
                Err(SpendingConditionError::InsufficientSignatures)
            } else {
                Err(SpendingConditionError::InvalidPreimage)
            }
        },
    }
}

fn parse_witness(
    witness: Option<&str>,
    decode_preimage: bool,
) -> Result<ParsedWitness, SpendingConditionError> {
    let Some(raw) = witness else {
        return Ok(ParsedWitness { preimage: None, signatures: Vec::new() });
    };
    if raw.len() > WITNESS_BYTES_MAX {
        return Err(SpendingConditionError::MalformedWitness);
    }
    let parsed: WitnessBody =
        serde_json::from_str(raw).map_err(|_| SpendingConditionError::MalformedWitness)?;
    let preimage = if decode_preimage {
        match parsed.preimage {
            Some(hex) => Some(
                crate::hex::decode_array::<HTLC_PREIMAGE_BYTES>(&hex)
                    .map_err(|_| SpendingConditionError::MalformedWitness)?,
            ),
            None => None,
        }
    } else {
        None
    };
    let mut signatures = Vec::new();
    if let Some(raw_signatures) = parsed.signatures {
        if raw_signatures.len() > SPENDING_CONDITION_SIGNATURES_MAX {
            return Err(SpendingConditionError::MalformedWitness);
        }
        let mut seen = std::collections::HashSet::with_capacity(raw_signatures.len());
        signatures.reserve(raw_signatures.len());
        for hex in raw_signatures {
            let signature = crate::SchnorrSignature::from_hex(&hex)
                .map_err(|_| SpendingConditionError::MalformedWitness)?;
            if seen.insert(*signature.as_bytes()) {
                signatures.push(signature);
            }
        }
    }
    Ok(ParsedWitness { preimage, signatures })
}

fn has_enough_valid_signers(
    keys: &[crate::Point],
    digest: &[u8; 32],
    signatures: &[crate::SchnorrSignature],
    required: usize,
) -> bool {
    assert!(required > 0);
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
            if matched >= required {
                return true;
            }
        }
    }
    false
}
