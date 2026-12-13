use sha2::Digest as _;

pub const P2PK_KEYS_MAX: usize = 64;

pub const P2PK_SIGNATURES_MAX: usize = 64;

const P2PK_TAGS_MAX: usize = 64;

const P2PK_TAG_VALUES_MAX: usize = P2PK_KEYS_MAX + 1;

const KIND_P2PK: &str = "P2PK";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureFlag {
    Inputs,
    All,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct P2pkProofInput<'input> {
    pub secret: &'input str,
    pub signature: crate::Point,
    pub witness: Option<&'input str>,
}

impl std::fmt::Debug for P2pkProofInput<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("P2pkProofInput")
            .field("secret", &"..")
            .field("signature", &self.signature)
            .field("witness", &self.witness.map(|_| ".."))
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct P2pkOutputInput {
    pub amount: u64,
    pub blinded_message: crate::Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum P2pkOperation<'operation> {
    Swap { outputs: &'operation [P2pkOutputInput] },
    Melt { outputs: &'operation [P2pkOutputInput], quote_id: &'operation str },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum P2pkError {
    MalformedSecret,
    MalformedWitness,
    SignatureFlagMismatch,
    InsufficientSignatures,
}

impl std::fmt::Display for P2pkError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MalformedSecret => formatter.write_str("malformed P2PK spending condition"),
            Self::MalformedWitness => formatter.write_str("malformed P2PK witness"),
            Self::SignatureFlagMismatch => {
                formatter.write_str("SIG_ALL requires all inputs to share the same P2PK condition")
            },
            Self::InsufficientSignatures => {
                formatter.write_str("P2PK witness does not satisfy spending condition")
            },
        }
    }
}

impl std::error::Error for P2pkError {}

struct ParsedP2pk {
    raw_data: String,
    raw_tags: Vec<Vec<String>>,
    signature_flag: SignatureFlag,
    main_keys: Vec<crate::Point>,
    required_signatures: usize,
    locktime: Option<i64>,
    refund_keys: Vec<crate::Point>,
    required_refund_signatures: usize,
}

enum ParsedSecret {
    Plain,
    P2pk(ParsedP2pk),
}

#[derive(serde::Deserialize)]
struct WitnessBody {
    #[serde(default)]
    signatures: Vec<String>,
}

pub fn verify_p2pk_inputs(
    inputs: &[P2pkProofInput<'_>],
    operation: P2pkOperation<'_>,
    now_unix_seconds: i64,
) -> Result<(), P2pkError> {
    if inputs.is_empty() {
        return Ok(());
    }
    let mut parsed = Vec::with_capacity(inputs.len());
    let mut any_sig_all = false;
    for input in inputs {
        let secret = parse_secret(input.secret)?;
        if let ParsedSecret::P2pk(condition) = &secret
            && condition.signature_flag == SignatureFlag::All
        {
            any_sig_all = true;
        }
        parsed.push(secret);
    }

    if any_sig_all {
        let ParsedSecret::P2pk(first) = &parsed[0] else {
            return Err(P2pkError::SignatureFlagMismatch);
        };
        if first.signature_flag != SignatureFlag::All {
            return Err(P2pkError::SignatureFlagMismatch);
        }
        for other in &parsed[1..] {
            let ParsedSecret::P2pk(other) = other else {
                return Err(P2pkError::SignatureFlagMismatch);
            };
            if other.raw_data != first.raw_data || other.raw_tags != first.raw_tags {
                return Err(P2pkError::SignatureFlagMismatch);
            }
        }
        let message = aggregate_sig_all_message(inputs, operation);
        verify_condition(first, inputs[0].witness, message.as_bytes(), now_unix_seconds)?;
        return Ok(());
    }

    for (input, secret) in inputs.iter().zip(&parsed) {
        if let ParsedSecret::P2pk(condition) = secret {
            verify_condition(condition, input.witness, input.secret.as_bytes(), now_unix_seconds)?;
        }
    }
    Ok(())
}

fn parse_secret(secret: &str) -> Result<ParsedSecret, P2pkError> {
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
    if kind != KIND_P2PK {
        return Ok(ParsedSecret::Plain);
    }
    let Some(object) = array[1].as_object() else {
        return Err(P2pkError::MalformedSecret);
    };
    let Some(nonce) = object.get("nonce").and_then(serde_json::Value::as_str) else {
        return Err(P2pkError::MalformedSecret);
    };
    if nonce.is_empty() {
        return Err(P2pkError::MalformedSecret);
    }
    let Some(raw_data) = object.get("data").and_then(serde_json::Value::as_str) else {
        return Err(P2pkError::MalformedSecret);
    };
    let primary_key = crate::Point::from_hex(raw_data).map_err(|_| P2pkError::MalformedSecret)?;
    let raw_tags = parse_raw_tags(object.get("tags"))?;

    let mut main_keys = vec![primary_key];
    let mut main_x_coordinates = std::collections::HashSet::new();
    assert!(main_x_coordinates.insert(x_coordinate(&primary_key)));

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
                    return Err(P2pkError::MalformedSecret);
                }
                seen_signature_flag = true;
                signature_flag = match values[0].as_str() {
                    "SIG_INPUTS" => SignatureFlag::Inputs,
                    "SIG_ALL" => SignatureFlag::All,
                    _ => return Err(P2pkError::MalformedSecret),
                };
            },
            "pubkeys" => {
                if seen_pubkeys_tag {
                    return Err(P2pkError::MalformedSecret);
                }
                seen_pubkeys_tag = true;
                for raw_key in values {
                    if main_keys.len() >= P2PK_KEYS_MAX {
                        return Err(P2pkError::MalformedSecret);
                    }
                    let point =
                        crate::Point::from_hex(raw_key).map_err(|_| P2pkError::MalformedSecret)?;
                    if !main_x_coordinates.insert(x_coordinate(&point)) {
                        return Err(P2pkError::MalformedSecret);
                    }
                    main_keys.push(point);
                }
            },
            "n_sigs" => {
                if required_signatures.is_some() || values.len() != 1 {
                    return Err(P2pkError::MalformedSecret);
                }
                let parsed = parse_positive_usize(&values[0])?;
                required_signatures = Some(parsed);
            },
            "locktime" => {
                if locktime.is_some() {
                    return Err(P2pkError::MalformedSecret);
                }
                let parsed =
                    if values.len() == 1 { parse_unix_timestamp(&values[0]) } else { None };
                locktime = Some(parsed);
            },
            "refund" => {
                if seen_refund_tag {
                    return Err(P2pkError::MalformedSecret);
                }
                seen_refund_tag = true;
                for raw_key in values {
                    if refund_keys.len() >= P2PK_KEYS_MAX {
                        return Err(P2pkError::MalformedSecret);
                    }
                    let point =
                        crate::Point::from_hex(raw_key).map_err(|_| P2pkError::MalformedSecret)?;
                    if !refund_x_coordinates.insert(x_coordinate(&point)) {
                        return Err(P2pkError::MalformedSecret);
                    }
                    refund_keys.push(point);
                }
            },
            "n_sigs_refund" => {
                if required_refund_signatures.is_some() || values.len() != 1 {
                    return Err(P2pkError::MalformedSecret);
                }
                let parsed = parse_positive_usize(&values[0])?;
                required_refund_signatures = Some(parsed);
            },
            _ => {},
        }
    }

    let required_signatures = match required_signatures {
        Some(required) => {
            if required > main_keys.len() {
                return Err(P2pkError::MalformedSecret);
            }
            required
        },
        None => 1,
    };
    let required_refund_signatures = match required_refund_signatures {
        Some(required) => {
            if required > refund_keys.len() {
                return Err(P2pkError::MalformedSecret);
            }
            required
        },
        None => 1,
    };

    Ok(ParsedSecret::P2pk(ParsedP2pk {
        raw_data: raw_data.to_owned(),
        raw_tags,
        signature_flag,
        main_keys,
        required_signatures,
        locktime: locktime.flatten(),
        refund_keys,
        required_refund_signatures,
    }))
}

fn parse_positive_usize(raw: &str) -> Result<usize, P2pkError> {
    if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(P2pkError::MalformedSecret);
    }
    let parsed = raw.parse::<usize>().map_err(|_| P2pkError::MalformedSecret)?;
    if parsed == 0 {
        return Err(P2pkError::MalformedSecret);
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

fn parse_raw_tags(value: Option<&serde_json::Value>) -> Result<Vec<Vec<String>>, P2pkError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(tags) = value.as_array() else {
        return Err(P2pkError::MalformedSecret);
    };
    if tags.len() > P2PK_TAGS_MAX {
        return Err(P2pkError::MalformedSecret);
    }
    let mut parsed = Vec::with_capacity(tags.len());
    for entry in tags {
        let Some(items) = entry.as_array() else {
            return Err(P2pkError::MalformedSecret);
        };
        if items.is_empty() || items.len() > P2PK_TAG_VALUES_MAX {
            return Err(P2pkError::MalformedSecret);
        }
        let mut tag = Vec::with_capacity(items.len());
        for item in items {
            let Some(text) = item.as_str() else {
                return Err(P2pkError::MalformedSecret);
            };
            if text.is_empty() {
                return Err(P2pkError::MalformedSecret);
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
    inputs: &[P2pkProofInput<'_>],
    operation: P2pkOperation<'_>,
) -> String {
    let mut message = String::new();
    for input in inputs {
        message.push_str(input.secret);
        message.push_str(&input.signature.to_hex());
    }
    let (outputs, quote_id) = match operation {
        P2pkOperation::Swap { outputs } => (outputs, None),
        P2pkOperation::Melt { outputs, quote_id } => (outputs, Some(quote_id)),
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
    condition: &ParsedP2pk,
    witness: Option<&str>,
    message: &[u8],
    now_unix_seconds: i64,
) -> Result<(), P2pkError> {
    let expired = condition.locktime.is_some_and(|locktime| now_unix_seconds > locktime);
    if expired && condition.refund_keys.is_empty() {
        return Ok(());
    }

    let signatures = parse_witness_signatures(witness)?;
    let digest: [u8; 32] = sha2::Sha256::digest(message).into();
    if has_enough_valid_signers(
        &condition.main_keys,
        &digest,
        &signatures,
        condition.required_signatures,
    ) {
        return Ok(());
    }
    if expired
        && has_enough_valid_signers(
            &condition.refund_keys,
            &digest,
            &signatures,
            condition.required_refund_signatures,
        )
    {
        return Ok(());
    }
    Err(P2pkError::InsufficientSignatures)
}

fn parse_witness_signatures(
    witness: Option<&str>,
) -> Result<Vec<crate::SchnorrSignature>, P2pkError> {
    let Some(raw) = witness else {
        return Ok(Vec::new());
    };
    let parsed: WitnessBody = serde_json::from_str(raw).map_err(|_| P2pkError::MalformedWitness)?;
    if parsed.signatures.len() > P2PK_SIGNATURES_MAX {
        return Err(P2pkError::MalformedWitness);
    }
    let mut seen = std::collections::HashSet::with_capacity(parsed.signatures.len());
    let mut signatures = Vec::with_capacity(parsed.signatures.len());
    for hex in parsed.signatures {
        let signature =
            crate::SchnorrSignature::from_hex(&hex).map_err(|_| P2pkError::MalformedWitness)?;
        if seen.insert(*signature.as_bytes()) {
            signatures.push(signature);
        }
    }
    Ok(signatures)
}

fn has_enough_valid_signers(
    keys: &[crate::Point],
    digest: &[u8; 32],
    signatures: &[crate::SchnorrSignature],
    required: usize,
) -> bool {
    assert!(required > 0);
    assert!(required <= keys.len());
    assert!(keys.len() <= P2PK_KEYS_MAX);
    assert!(signatures.len() <= P2PK_SIGNATURES_MAX);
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
