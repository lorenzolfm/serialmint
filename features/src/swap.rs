const _: () = assert!(crate::keysets::ARRAY_LENGTH_MAX == 100);
const _: () = assert!(crate::keysets::ARRAY_LENGTH_MAX_USIZE == 100);
const _: () = assert!(database::queries::proofs::BATCH_MAX.get() == 100);
const _: () = assert!(database::queries::blind_signatures::BATCH_MAX.get() == 100);
const _: () = assert!(crate::keysets::ARRAY_LENGTH_MAX_USIZE <= cashu::INPUT_FEES_MAX);
const _: () = assert!(
    (1_u64 << (crate::keysets::DENOMINATION_COUNT - 1)) <= database::queries::DENOMINATION_MAX
);

#[derive(Debug, Clone, PartialEq)]
pub struct ProofInput {
    pub amount: u64,
    pub keyset_id: cashu::KeysetId,
    pub secret: database::queries::proofs::ProofSecret,
    pub signature: cashu::Point,
    pub witness: Option<database::queries::proofs::ProofWitness>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlindedMessageInput {
    pub amount: u64,
    pub keyset_id: cashu::KeysetId,
    pub blinded_message: cashu::Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IssuedSignature {
    pub amount: u64,
    pub keyset_id: cashu::KeysetId,
    pub blinded_signature: cashu::Point,
    pub dleq: cashu::DleqProof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum SwapOutcome {
    Swapped(Vec<IssuedSignature>),
    EmptyInputs,
    EmptyOutputs,
    MaxInputsExceeded,
    MaxOutputsExceeded,
    DuplicateInputs,
    DuplicateOutputs,
    UnknownKeyset,
    InactiveKeyset,
    MultipleUnits,
    UnitMismatch,
    AmountOutOfRange,
    Unbalanced,
    ProofVerificationFailed,
    AlreadySpent,
    Pending,
    AlreadySigned,
}

#[derive(Debug)]
pub enum SwapError {
    Database(database::Error),
    Derivation(crate::keysets::KeysetDerivationError),
    HashToCurve(cashu::HashToCurveError),
    Dleq(cashu::DleqError),
}

impl std::fmt::Display for SwapError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "swapping proofs: {error}"),
            Self::Derivation(error) => std::fmt::Display::fmt(error, formatter),
            Self::HashToCurve(error) => std::fmt::Display::fmt(error, formatter),
            Self::Dleq(error) => std::fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for SwapError {}

enum SwapInternalError {
    Derivation(crate::keysets::KeysetDerivationError),
    Dleq(cashu::DleqError),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PreVerification {
    Unchecked,
    Verified,
    Failed,
}

struct PreparedInput {
    input: ProofInput,
    hashed_secret: cashu::Point,
    pre_verification: PreVerification,
}

struct PreparedOutput {
    output: BlindedMessageInput,
    precomputed: Option<(cashu::Point, cashu::DleqProof)>,
}

struct PreparedSwap {
    inputs: Vec<PreparedInput>,
    outputs: Vec<PreparedOutput>,
    hashed_secrets: Vec<cashu::Point>,
    input_sum: u64,
    output_sum: u64,
}

pub async fn swap(
    database: &database::Pool,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    inputs: Vec<ProofInput>,
    outputs: Vec<BlindedMessageInput>,
) -> Result<SwapOutcome, SwapError> {
    if inputs.is_empty() {
        return Ok(SwapOutcome::EmptyInputs);
    }
    if inputs.len() > crate::keysets::ARRAY_LENGTH_MAX_USIZE {
        return Ok(SwapOutcome::MaxInputsExceeded);
    }
    if outputs.is_empty() {
        return Ok(SwapOutcome::EmptyOutputs);
    }
    if outputs.len() > crate::keysets::ARRAY_LENGTH_MAX_USIZE {
        return Ok(SwapOutcome::MaxOutputsExceeded);
    }

    let mut staged_inputs = Vec::with_capacity(inputs.len());
    let mut hashed_secrets = Vec::with_capacity(inputs.len());
    let mut seen_inputs = std::collections::HashSet::with_capacity(inputs.len());
    let mut input_sum: u64 = 0;
    for input in inputs {
        let Some(next_sum) = input_sum.checked_add(input.amount) else {
            return Ok(SwapOutcome::Unbalanced);
        };
        input_sum = next_sum;
        let hashed_secret = cashu::hash_to_curve(input.secret.as_str().as_bytes())
            .map_err(SwapError::HashToCurve)?;
        if !seen_inputs.insert(hashed_secret.to_compressed_bytes()) {
            return Ok(SwapOutcome::DuplicateInputs);
        }
        hashed_secrets.push(hashed_secret);
        staged_inputs.push((input, hashed_secret));
    }

    let mut staged_outputs = Vec::with_capacity(outputs.len());
    let mut seen_outputs = std::collections::HashSet::with_capacity(outputs.len());
    let mut output_sum: u64 = 0;
    for output in outputs {
        let Some(next_sum) = output_sum.checked_add(output.amount) else {
            return Ok(SwapOutcome::Unbalanced);
        };
        output_sum = next_sum;
        if !seen_outputs.insert(output.blinded_message.to_compressed_bytes()) {
            return Ok(SwapOutcome::DuplicateOutputs);
        }
        staged_outputs.push(output);
    }

    let mut prepared_inputs = Vec::with_capacity(staged_inputs.len());
    let mut any_input_failed = false;
    for (input, hashed_secret) in staged_inputs {
        let pre_verification = if let Some(derived) = mint_keys.cached_keyset(input.keyset_id) {
            if let Some(secret_key) = derived.secret_key(input.amount) {
                if cashu::verify_point(
                    secret_key,
                    cashu::PointSignature {
                        hashed_secret: &hashed_secret,
                        signature: &input.signature,
                    },
                )
                .is_ok()
                {
                    PreVerification::Verified
                } else {
                    any_input_failed = true;
                    PreVerification::Failed
                }
            } else {
                any_input_failed = true;
                PreVerification::Failed
            }
        } else {
            PreVerification::Unchecked
        };
        prepared_inputs.push(PreparedInput { input, hashed_secret, pre_verification });
    }

    let may_precompute_outputs = output_sum <= input_sum && !any_input_failed;
    let mut prepared_outputs = Vec::with_capacity(staged_outputs.len());
    for output in staged_outputs {
        let precomputed = if may_precompute_outputs {
            if let Some(derived) = mint_keys.cached_keyset(output.keyset_id) {
                if let Some(secret_key) = derived.secret_key(output.amount) {
                    let signed = cashu::sign_with_dleq(secret_key, &output.blinded_message)
                        .map_err(SwapError::Dleq)?;
                    Some((signed.blinded_signature, signed.dleq))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        prepared_outputs.push(PreparedOutput { output, precomputed });
    }

    assert_eq!(prepared_inputs.len(), hashed_secrets.len());
    assert_eq!(prepared_inputs.len(), seen_inputs.len());
    assert_eq!(prepared_outputs.len(), seen_outputs.len());
    assert!(prepared_inputs.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);
    assert!(prepared_outputs.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);

    let prepared = std::sync::Arc::new(PreparedSwap {
        inputs: prepared_inputs,
        outputs: prepared_outputs,
        hashed_secrets,
        input_sum,
        output_sum,
    });
    let prepared_for_write = std::sync::Arc::clone(&prepared);
    let owned_mint_keys = std::sync::Arc::clone(mint_keys);
    let written = database
        .write(async move |connection| {
            swap_execute(connection, &owned_mint_keys, &prepared_for_write).await
        })
        .await;

    match written {
        Ok(std::ops::ControlFlow::Continue(outcome)) => {
            if let SwapOutcome::Swapped(ref signatures) = outcome {
                assert_eq!(signatures.len(), prepared.outputs.len());
            }
            Ok(outcome)
        },
        Ok(std::ops::ControlFlow::Break(SwapInternalError::Derivation(error))) => {
            Err(SwapError::Derivation(error))
        },
        Ok(std::ops::ControlFlow::Break(SwapInternalError::Dleq(error))) => {
            Err(SwapError::Dleq(error))
        },
        Err(error) => match error.unique_violation_constraint() {
            Some(database::queries::proofs::PRIMARY_KEY_CONSTRAINT) => {
                swap_classify_proof_conflict(database, prepared).await
            },
            Some(database::queries::blind_signatures::PRIMARY_KEY_CONSTRAINT) => {
                Ok(SwapOutcome::AlreadySigned)
            },
            _ => Err(SwapError::Database(error)),
        },
    }
}

async fn swap_classify_proof_conflict(
    database: &database::Pool,
    prepared: std::sync::Arc<PreparedSwap>,
) -> Result<SwapOutcome, SwapError> {
    assert_ne!(prepared.hashed_secrets.len(), 0);
    assert!(prepared.hashed_secrets.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);
    let prepared_for_read = std::sync::Arc::clone(&prepared);
    let existing = database
        .read(async move |connection| {
            database::queries::proofs::find_by_hashed_secrets(
                connection,
                &prepared_for_read.hashed_secrets,
            )
            .await
        })
        .await
        .map_err(SwapError::Database)?;
    assert!(existing.len() <= prepared.hashed_secrets.len());
    if existing
        .iter()
        .any(|proof| matches!(proof.state(), database::queries::proofs::ProofState::Spent { .. }))
    {
        return Ok(SwapOutcome::AlreadySpent);
    }
    assert!(
        existing
            .iter()
            .any(|proof| matches!(proof.state(), database::queries::proofs::ProofState::Pending)),
        "proofs_pkey unique violation without a spent proof must have a pending proof"
    );
    Ok(SwapOutcome::Pending)
}

async fn swap_execute(
    connection: &mut database::WriteConnection<'_>,
    mint_keys: &crate::keysets::MintKeys,
    prepared: &PreparedSwap,
) -> Result<std::ops::ControlFlow<SwapInternalError, SwapOutcome>, database::Error> {
    assert!(!prepared.inputs.is_empty());
    assert!(prepared.inputs.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);
    assert_eq!(prepared.inputs.len(), prepared.hashed_secrets.len());
    assert!(!prepared.outputs.is_empty());
    assert!(prepared.outputs.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);

    let keysets_list = database::queries::keysets::list(connection).await?;
    let keysets: std::collections::HashMap<cashu::KeysetId, database::queries::keysets::Keyset> =
        keysets_list.into_iter().map(|keyset| (keyset.keyset_id().get(), keyset)).collect();

    let mut input_unit: Option<database::queries::keysets::MintUnit> = None;
    let mut input_fees = Vec::with_capacity(prepared.inputs.len());
    let mut input_keysets = Vec::with_capacity(prepared.inputs.len());
    for prepared_input in &prepared.inputs {
        let Some(keyset) = keysets.get(&prepared_input.input.keyset_id).copied() else {
            return Ok(std::ops::ControlFlow::Continue(SwapOutcome::UnknownKeyset));
        };
        if let Some(unit) = input_unit {
            if unit != keyset.unit() {
                return Ok(std::ops::ControlFlow::Continue(SwapOutcome::MultipleUnits));
            }
        } else {
            input_unit = Some(keyset.unit());
        }
        input_fees.push(keyset.input_fee_parts_per_thousand().get());
        input_keysets.push(keyset);
    }

    let mut output_unit: Option<database::queries::keysets::MintUnit> = None;
    let mut output_keysets = Vec::with_capacity(prepared.outputs.len());
    for prepared_output in &prepared.outputs {
        let Some(keyset) = keysets.get(&prepared_output.output.keyset_id).copied() else {
            return Ok(std::ops::ControlFlow::Continue(SwapOutcome::UnknownKeyset));
        };
        if !keyset.is_active() {
            return Ok(std::ops::ControlFlow::Continue(SwapOutcome::InactiveKeyset));
        }
        if let Some(unit) = output_unit {
            if unit != keyset.unit() {
                return Ok(std::ops::ControlFlow::Continue(SwapOutcome::MultipleUnits));
            }
        } else {
            output_unit = Some(keyset.unit());
        }
        output_keysets.push(keyset);
    }

    let input_unit = input_unit.unwrap_or_else(|| unreachable!("prepared.inputs is non-empty"));
    let output_unit = output_unit.unwrap_or_else(|| unreachable!("prepared.outputs is non-empty"));
    if input_unit != output_unit {
        return Ok(std::ops::ControlFlow::Continue(SwapOutcome::UnitMismatch));
    }

    let fee = cashu::input_fee(&input_fees)
        .unwrap_or_else(|_| unreachable!("inputs bounded by ARRAY_LENGTH_MAX <= INPUT_FEES_MAX"));
    if prepared.input_sum.checked_sub(fee) != Some(prepared.output_sum) {
        return Ok(std::ops::ControlFlow::Continue(SwapOutcome::Unbalanced));
    }

    assert_eq!(input_keysets.len(), prepared.inputs.len());
    assert_eq!(output_keysets.len(), prepared.outputs.len());

    let mut derived_cache: std::collections::HashMap<
        database::queries::keysets::KeysetIdV2,
        std::sync::Arc<crate::keysets::DerivedKeyset>,
    > = std::collections::HashMap::new();
    for keyset in input_keysets.iter().chain(output_keysets.iter()) {
        if let std::collections::hash_map::Entry::Vacant(vacant) =
            derived_cache.entry(keyset.keyset_id())
        {
            let derived = match mint_keys.keyset_for(keyset) {
                Ok(derived) => derived,
                Err(error) => {
                    return Ok(std::ops::ControlFlow::Break(SwapInternalError::Derivation(error)));
                },
            };
            vacant.insert(derived);
        }
    }

    let mut new_proofs = Vec::with_capacity(prepared.inputs.len());
    for (prepared_input, keyset) in prepared.inputs.iter().zip(&input_keysets) {
        match prepared_input.pre_verification {
            PreVerification::Verified => {},
            PreVerification::Failed => {
                return Ok(std::ops::ControlFlow::Continue(SwapOutcome::ProofVerificationFailed));
            },
            PreVerification::Unchecked => {
                let derived = &derived_cache[&keyset.keyset_id()];
                let Some(secret_key) = derived.secret_key(prepared_input.input.amount) else {
                    return Ok(std::ops::ControlFlow::Continue(
                        SwapOutcome::ProofVerificationFailed,
                    ));
                };
                if cashu::verify_point(
                    secret_key,
                    cashu::PointSignature {
                        hashed_secret: &prepared_input.hashed_secret,
                        signature: &prepared_input.input.signature,
                    },
                )
                .is_err()
                {
                    return Ok(std::ops::ControlFlow::Continue(
                        SwapOutcome::ProofVerificationFailed,
                    ));
                }
            },
        }
        let amount = database::queries::Denomination::new(prepared_input.input.amount)
            .unwrap_or_else(|_| unreachable!("supported input denomination is valid"));
        new_proofs.push(database::queries::proofs::NewSpentProof {
            hashed_secret: prepared_input.hashed_secret,
            keyset_row_id: keyset.id(),
            amount,
            secret: prepared_input.input.secret.clone(),
            signature: prepared_input.input.signature,
            witness: prepared_input.input.witness.clone(),
        });
    }

    for (prepared_output, keyset) in prepared.outputs.iter().zip(&output_keysets) {
        let derived = &derived_cache[&keyset.keyset_id()];
        if derived.secret_key(prepared_output.output.amount).is_none() {
            return Ok(std::ops::ControlFlow::Continue(SwapOutcome::AmountOutOfRange));
        }
    }

    let existing_proofs =
        database::queries::proofs::find_by_hashed_secrets(connection, &prepared.hashed_secrets)
            .await?;
    if existing_proofs
        .iter()
        .any(|proof| matches!(proof.state(), database::queries::proofs::ProofState::Spent { .. }))
    {
        return Ok(std::ops::ControlFlow::Continue(SwapOutcome::AlreadySpent));
    }
    if !existing_proofs.is_empty() {
        return Ok(std::ops::ControlFlow::Continue(SwapOutcome::Pending));
    }

    let blinded_messages: Vec<cashu::Point> =
        prepared.outputs.iter().map(|entry| entry.output.blinded_message).collect();
    let existing_signatures = database::queries::blind_signatures::find_by_blinded_messages(
        connection,
        &blinded_messages,
    )
    .await?;
    if !existing_signatures.is_empty() {
        return Ok(std::ops::ControlFlow::Continue(SwapOutcome::AlreadySigned));
    }

    let mut new_signatures = Vec::with_capacity(prepared.outputs.len());
    let mut issued = Vec::with_capacity(prepared.outputs.len());
    for (prepared_output, keyset) in prepared.outputs.iter().zip(&output_keysets) {
        let (blinded_signature, dleq) = if let Some(pair) = prepared_output.precomputed {
            pair
        } else {
            let derived = &derived_cache[&keyset.keyset_id()];
            let secret_key = derived
                .secret_key(prepared_output.output.amount)
                .unwrap_or_else(|| unreachable!("output denomination already validated"));
            let signed =
                match cashu::sign_with_dleq(secret_key, &prepared_output.output.blinded_message) {
                    Ok(signed) => signed,
                    Err(error) => {
                        return Ok(std::ops::ControlFlow::Break(SwapInternalError::Dleq(error)));
                    },
                };
            (signed.blinded_signature, signed.dleq)
        };
        let amount = database::queries::Denomination::new(prepared_output.output.amount)
            .unwrap_or_else(|_| unreachable!("supported output denomination is valid"));
        new_signatures.push(database::queries::blind_signatures::NewBlindSignature {
            blinded_message: prepared_output.output.blinded_message,
            keyset_row_id: keyset.id(),
            amount,
            blinded_signature,
            dleq,
        });
        issued.push(IssuedSignature {
            amount: prepared_output.output.amount,
            keyset_id: keyset.keyset_id().get(),
            blinded_signature,
            dleq,
        });
    }

    new_proofs.sort_unstable_by_key(|proof| proof.hashed_secret.to_compressed_bytes());
    new_signatures
        .sort_unstable_by_key(|signature| signature.blinded_message.to_compressed_bytes());

    assert_eq!(new_proofs.len(), prepared.inputs.len());
    assert_eq!(new_signatures.len(), prepared.outputs.len());
    assert!(new_proofs.windows(2).all(|pair| {
        pair[0].hashed_secret.to_compressed_bytes() < pair[1].hashed_secret.to_compressed_bytes()
    }));
    assert!(new_signatures.windows(2).all(|pair| {
        pair[0].blinded_message.to_compressed_bytes()
            < pair[1].blinded_message.to_compressed_bytes()
    }));
    let proofs_sum: u64 = new_proofs
        .iter()
        .try_fold(0_u64, |total, proof| total.checked_add(proof.amount.get()))
        .unwrap_or_else(|| unreachable!("input_sum already checked for overflow"));
    let signatures_sum: u64 = new_signatures
        .iter()
        .try_fold(0_u64, |total, signature| total.checked_add(signature.amount.get()))
        .unwrap_or_else(|| unreachable!("output_sum already checked for overflow"));
    assert_eq!(proofs_sum, prepared.input_sum);
    assert_eq!(signatures_sum, prepared.output_sum);
    assert_eq!(proofs_sum.checked_sub(fee), Some(signatures_sum));

    database::queries::proofs::insert_spent(connection, &new_proofs).await?;
    database::queries::blind_signatures::insert_batch(connection, &new_signatures).await?;

    assert_eq!(issued.len(), prepared.outputs.len());
    Ok(std::ops::ControlFlow::Continue(SwapOutcome::Swapped(issued)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenState {
    Unspent,
    Pending,
    Spent,
}

impl TokenState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unspent => "UNSPENT",
            Self::Pending => "PENDING",
            Self::Spent => "SPENT",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedProofState {
    pub hashed_secret: cashu::Point,
    pub state: TokenState,
    pub witness: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum CheckStateOutcome {
    Checked(Vec<CheckedProofState>),
    MaxInputsExceeded,
}

pub async fn check_state(
    database: &database::Pool,
    hashed_secrets: Vec<cashu::Point>,
) -> Result<CheckStateOutcome, database::Error> {
    if hashed_secrets.len() > crate::keysets::ARRAY_LENGTH_MAX_USIZE {
        return Ok(CheckStateOutcome::MaxInputsExceeded);
    }
    if hashed_secrets.is_empty() {
        return Ok(CheckStateOutcome::Checked(Vec::new()));
    }

    let requested_count = hashed_secrets.len();
    let mut unique = Vec::with_capacity(requested_count);
    let mut seen = std::collections::HashSet::with_capacity(requested_count);
    for point in &hashed_secrets {
        if seen.insert(point.to_compressed_bytes()) {
            unique.push(*point);
        }
    }
    assert!(unique.len() <= requested_count);
    assert!(unique.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);
    let unique_count = unique.len();

    let found = database
        .read(async move |connection| {
            database::queries::proofs::find_by_hashed_secrets(connection, &unique).await
        })
        .await?;
    assert!(found.len() <= unique_count);

    let by_point: std::collections::HashMap<
        [u8; cashu::POINT_COMPRESSED_BYTES],
        database::queries::proofs::StoredProof,
    > = found
        .into_iter()
        .map(|proof| (proof.hashed_secret().to_compressed_bytes(), proof))
        .collect();

    let states: Vec<CheckedProofState> = hashed_secrets
        .into_iter()
        .map(|hashed_secret| match by_point.get(&hashed_secret.to_compressed_bytes()) {
            Some(proof) => match proof.state() {
                database::queries::proofs::ProofState::Pending => {
                    CheckedProofState { hashed_secret, state: TokenState::Pending, witness: None }
                },
                database::queries::proofs::ProofState::Spent { .. } => CheckedProofState {
                    hashed_secret,
                    state: TokenState::Spent,
                    witness: proof.witness().map(str::to_owned),
                },
            },
            None => CheckedProofState { hashed_secret, state: TokenState::Unspent, witness: None },
        })
        .collect();
    assert_eq!(states.len(), requested_count);

    Ok(CheckStateOutcome::Checked(states))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoredEntry {
    pub blinded_message: cashu::Point,
    pub signature: IssuedSignature,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum RestoreOutcome {
    Restored(Vec<RestoredEntry>),
    MaxOutputsExceeded,
}

pub async fn restore(
    database: &database::Pool,
    blinded_messages: Vec<cashu::Point>,
) -> Result<RestoreOutcome, database::Error> {
    if blinded_messages.len() > crate::keysets::ARRAY_LENGTH_MAX_USIZE {
        return Ok(RestoreOutcome::MaxOutputsExceeded);
    }
    if blinded_messages.is_empty() {
        return Ok(RestoreOutcome::Restored(Vec::new()));
    }

    let requested_count = blinded_messages.len();
    let mut unique = Vec::with_capacity(requested_count);
    let mut seen = std::collections::HashSet::with_capacity(requested_count);
    for blinded_message in &blinded_messages {
        if seen.insert(blinded_message.to_compressed_bytes()) {
            unique.push(*blinded_message);
        }
    }
    assert!(unique.len() <= requested_count);
    assert!(unique.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);
    let unique_count = unique.len();

    let found = database
        .read(async move |connection| {
            database::queries::blind_signatures::find_by_blinded_messages(connection, &unique).await
        })
        .await?;
    assert!(found.len() <= unique_count);

    let by_point: std::collections::HashMap<
        [u8; cashu::POINT_COMPRESSED_BYTES],
        database::queries::blind_signatures::StoredBlindSignature,
    > = found
        .into_iter()
        .map(|signature| (signature.blinded_message().to_compressed_bytes(), signature))
        .collect();

    let mut restored = Vec::with_capacity(requested_count);
    for blinded_message in blinded_messages {
        if let Some(stored) = by_point.get(&blinded_message.to_compressed_bytes()) {
            assert_eq!(stored.blinded_message(), blinded_message);
            restored.push(RestoredEntry {
                blinded_message: stored.blinded_message(),
                signature: IssuedSignature {
                    amount: stored.amount(),
                    keyset_id: stored.keyset_id(),
                    blinded_signature: stored.blinded_signature(),
                    dleq: stored.dleq(),
                },
            });
        }
    }
    assert!(restored.len() <= requested_count);

    Ok(RestoreOutcome::Restored(restored))
}

#[cfg(test)]
mod tests {
    fn mint_keys() -> std::sync::Arc<crate::keysets::MintKeys> {
        std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap())
    }

    fn scalar_from(byte: u8) -> cashu::Scalar {
        cashu::Scalar::from_bytes(&[byte; cashu::SCALAR_BYTES]).unwrap()
    }

    fn mint_proof_directly(
        keys: &crate::keysets::MintKeys,
        keyset: &database::queries::keysets::ActiveKeyset,
        amount: u64,
        secret: &str,
        blinding_byte: u8,
    ) -> crate::swap::ProofInput {
        let derived = keys.active_keyset_for(keyset).unwrap();
        let secret_key = derived.secret_key(amount).unwrap();
        let blinding = scalar_from(blinding_byte);
        let blinded_message = cashu::blind(secret.as_bytes(), &blinding).unwrap();
        let blinded_signature = cashu::sign(secret_key, &blinded_message);
        let signature =
            cashu::unblind(&blinded_signature, &blinding, &secret_key.public_key()).unwrap();
        crate::swap::ProofInput {
            amount,
            keyset_id: keyset.keyset_id().get(),
            secret: database::queries::proofs::ProofSecret::try_from(secret.to_owned()).unwrap(),
            signature,
            witness: None,
        }
    }

    fn make_output(
        keyset_id: cashu::KeysetId,
        amount: u64,
        secret: &str,
        blinding_byte: u8,
    ) -> (crate::swap::BlindedMessageInput, cashu::Scalar) {
        let blinding = scalar_from(blinding_byte);
        let blinded_message = cashu::blind(secret.as_bytes(), &blinding).unwrap();
        (crate::swap::BlindedMessageInput { amount, keyset_id, blinded_message }, blinding)
    }

    fn password_proof(password: &str) -> crate::admin_step_up::Proof {
        crate::admin_step_up::Proof::Password(crate::admin_step_up::Credentials {
            password: password::Password::try_from(password.to_owned()).unwrap(),
            offered: crate::admin_totp::Offered::Nothing,
            client_address: crate::admin_sessions::tests::client_address(),
        })
    }

    #[tokio::test]
    async fn swap_verifies_inputs_applies_fees_signs_with_dleq_and_restores() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let mut input_proof = mint_proof_directly(&keys, &initial, 8, "initial-secret-8", 11);
        input_proof.witness = Some(
            database::queries::proofs::ProofWitness::try_from(
                "{\"signatures\":[\"deadbeef\"]}".to_owned(),
            )
            .unwrap(),
        );
        let input_hashed_secret = cashu::hash_to_curve(b"initial-secret-8").unwrap();
        let (first_output, first_blinding) =
            make_output(initial.keyset_id().get(), 4, "swapped-first", 12);
        let (second_output, second_blinding) =
            make_output(initial.keyset_id().get(), 4, "swapped-second", 13);

        let crate::swap::CheckStateOutcome::Checked(before) =
            crate::swap::check_state(&setup.database, vec![input_hashed_secret]).await.unwrap()
        else {
            panic!("expected Checked");
        };
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].state, crate::swap::TokenState::Unspent);
        assert_eq!(before[0].witness, None);

        let crate::swap::SwapOutcome::Swapped(signatures) = crate::swap::swap(
            &setup.database,
            &keys,
            vec![input_proof.clone()],
            vec![first_output, second_output],
        )
        .await
        .unwrap() else {
            panic!("expected Swapped");
        };
        assert_eq!(signatures.len(), 2);

        let derived = keys.active_keyset_for(&initial).unwrap();
        let mut swapped_proofs = Vec::new();
        for ((output, blinding), signature) in
            [(first_output, first_blinding), (second_output, second_blinding)]
                .into_iter()
                .zip(&signatures)
        {
            assert_eq!(signature.amount, 4);
            assert_eq!(signature.keyset_id, initial.keyset_id().get());
            let mint_public_key = derived.secret_key(4).unwrap().public_key();
            cashu::verify_dleq_blind_signature(
                cashu::BlindSignature {
                    mint_public_key: &mint_public_key,
                    blinded_message: &output.blinded_message,
                    blinded_signature: &signature.blinded_signature,
                },
                &signature.dleq,
            )
            .unwrap();
            let unblinded =
                cashu::unblind(&signature.blinded_signature, &blinding, &mint_public_key).unwrap();
            swapped_proofs.push((output, unblinded));
        }

        let crate::swap::CheckStateOutcome::Checked(after) =
            crate::swap::check_state(&setup.database, vec![input_hashed_secret]).await.unwrap()
        else {
            panic!("expected Checked");
        };
        assert_eq!(after[0].state, crate::swap::TokenState::Spent);
        assert_eq!(after[0].witness.as_deref(), Some("{\"signatures\":[\"deadbeef\"]}"));

        let (unknown_output, _) = make_output(initial.keyset_id().get(), 4, "never-signed", 14);
        let crate::swap::RestoreOutcome::Restored(restored) = crate::swap::restore(
            &setup.database,
            vec![
                first_output.blinded_message,
                unknown_output.blinded_message,
                second_output.blinded_message,
            ],
        )
        .await
        .unwrap() else {
            panic!("expected Restored");
        };
        assert_eq!(restored.len(), 2);
        assert_eq!(restored[0].blinded_message, first_output.blinded_message);
        assert_eq!(restored[0].signature, signatures[0]);
        assert_eq!(restored[1].blinded_message, second_output.blinded_message);
        assert_eq!(restored[1].signature, signatures[1]);

        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator = crate::admin_permissions::tests::other(&setup, "operator@example.com").await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        let grant = crate::admin_permissions::Grant {
            admin: operator.public_id,
            permission: crate::admin_permissions::Permission::ROTATE_KEYSET,
            expiry: database::queries::admin_user_permissions::Expiry::Never,
        };
        assert_eq!(
            crate::admin_permissions::grant(
                &setup.database,
                &step_up_keys,
                &first_admin.token,
                password_proof(crate::admin_sessions::tests::NEW),
                grant,
            )
            .await
            .unwrap(),
            crate::admin_permissions::GrantOutcome::Granted
        );
        let crate::keysets::RotateOutcome::Rotated(fee_keyset) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::new(1000).unwrap(),
                expected_active_keyset_id: initial.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        let proof_on_inactive = crate::swap::ProofInput {
            amount: 4,
            keyset_id: initial.keyset_id().get(),
            secret: database::queries::proofs::ProofSecret::try_from("swapped-first".to_owned())
                .unwrap(),
            signature: swapped_proofs[0].1,
            witness: None,
        };
        let (to_inactive_output, _) =
            make_output(initial.keyset_id().get(), 4, "blocked-inactive", 15);
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                vec![proof_on_inactive.clone()],
                vec![to_inactive_output],
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::InactiveKeyset
        );

        let (to_active_output, fee_blinding) =
            make_output(fee_keyset.keyset_id().get(), 4, "migrated-to-fee", 16);
        let crate::swap::SwapOutcome::Swapped(migrated_signatures) = crate::swap::swap(
            &setup.database,
            &keys,
            vec![proof_on_inactive],
            vec![to_active_output],
        )
        .await
        .unwrap() else {
            panic!("expected Swapped from inactive keyset to active keyset");
        };
        let fee_derived = keys.active_keyset_for(&fee_keyset).unwrap();
        let fee_proof = crate::swap::ProofInput {
            amount: 4,
            keyset_id: fee_keyset.keyset_id().get(),
            secret: database::queries::proofs::ProofSecret::try_from("migrated-to-fee".to_owned())
                .unwrap(),
            signature: cashu::unblind(
                &migrated_signatures[0].blinded_signature,
                &fee_blinding,
                &fee_derived.secret_key(4).unwrap().public_key(),
            )
            .unwrap(),
            witness: None,
        };

        let (unpaid_fee_output, _) =
            make_output(fee_keyset.keyset_id().get(), 4, "forgets-fee", 17);
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                vec![fee_proof.clone()],
                vec![unpaid_fee_output],
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::Unbalanced
        );

        let (after_fee_two, _) = make_output(fee_keyset.keyset_id().get(), 2, "after-fee-2", 18);
        let (after_fee_one, _) = make_output(fee_keyset.keyset_id().get(), 1, "after-fee-1", 19);
        let paid_fee = crate::swap::swap(
            &setup.database,
            &keys,
            vec![fee_proof],
            vec![after_fee_two, after_fee_one],
        )
        .await
        .unwrap();
        assert!(matches!(
            paid_fee,
            crate::swap::SwapOutcome::Swapped(signatures) if signatures.len() == 2
        ));
    }

    #[tokio::test]
    async fn swap_refuses_invalid_bounds_duplicates_pending_and_forged_proofs() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let proof = mint_proof_directly(&keys, &initial, 8, "valid-8", 21);
        let (eight_output, _) = make_output(initial.keyset_id().get(), 8, "out-8", 22);
        let (four_left_output, _) = make_output(initial.keyset_id().get(), 4, "out-4-left", 23);
        let (four_right_output, _) = make_output(initial.keyset_id().get(), 4, "out-4-right", 24);

        assert_eq!(
            crate::swap::swap(&setup.database, &keys, vec![], vec![eight_output]).await.unwrap(),
            crate::swap::SwapOutcome::EmptyInputs
        );
        assert_eq!(
            crate::swap::swap(&setup.database, &keys, vec![proof.clone()], vec![]).await.unwrap(),
            crate::swap::SwapOutcome::EmptyOutputs
        );
        assert_eq!(
            crate::swap::swap(&setup.database, &keys, vec![proof.clone(); 101], vec![eight_output])
                .await
                .unwrap(),
            crate::swap::SwapOutcome::MaxInputsExceeded
        );
        assert_eq!(
            crate::swap::swap(&setup.database, &keys, vec![proof.clone()], vec![eight_output; 101])
                .await
                .unwrap(),
            crate::swap::SwapOutcome::MaxOutputsExceeded
        );
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                vec![proof.clone(), proof.clone()],
                vec![eight_output],
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::DuplicateInputs
        );
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                vec![proof.clone()],
                vec![four_left_output, four_left_output],
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::DuplicateOutputs
        );

        let mut overflow_output_left = four_left_output;
        overflow_output_left.amount = u64::MAX;
        let mut overflow_output_right = four_right_output;
        overflow_output_right.amount = 1;
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                vec![proof.clone()],
                vec![overflow_output_left, overflow_output_right],
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::Unbalanced
        );

        let mut forged = proof.clone();
        forged.signature = eight_output.blinded_message;
        assert_eq!(
            crate::swap::swap(&setup.database, &keys, vec![forged], vec![eight_output])
                .await
                .unwrap(),
            crate::swap::SwapOutcome::ProofVerificationFailed
        );

        let unknown_id = cashu::KeysetId::from_bytes(&[0x00; cashu::KEYSET_ID_V1_BYTES]).unwrap();
        let (unknown_output, _) = make_output(unknown_id, 8, "unknown-out", 25);
        assert_eq!(
            crate::swap::swap(&setup.database, &keys, vec![proof.clone()], vec![unknown_output])
                .await
                .unwrap(),
            crate::swap::SwapOutcome::UnknownKeyset
        );

        let invalid_denomination = crate::swap::BlindedMessageInput {
            amount: 3,
            keyset_id: initial.keyset_id().get(),
            blinded_message: eight_output.blinded_message,
        };
        let proof_four = mint_proof_directly(&keys, &initial, 4, "valid-4", 26);
        let (one_output, _) = make_output(initial.keyset_id().get(), 1, "out-1", 27);
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                vec![proof_four],
                vec![invalid_denomination, one_output],
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::AmountOutOfRange
        );

        let pending_proof = mint_proof_directly(&keys, &initial, 8, "pending-secret", 28);
        let pending_hashed_secret = cashu::hash_to_curve(b"pending-secret").unwrap();
        setup
            .client
            .execute(
                "INSERT INTO proofs (
                   hashed_secret, keyset_id, amount, secret, signature, witness, seen_at, spent_at
                 ) VALUES ($1::bytea, $2, 8, 'pending-secret', $3::bytea, 'secret-preimage',
                   now(), NULL)",
                &[
                    &pending_hashed_secret.to_compressed_bytes().as_slice(),
                    &*initial.id(),
                    &pending_proof.signature.to_compressed_bytes().as_slice(),
                ],
            )
            .await
            .unwrap();
        assert_eq!(
            crate::swap::swap(&setup.database, &keys, vec![pending_proof], vec![eight_output])
                .await
                .unwrap(),
            crate::swap::SwapOutcome::Pending
        );
        let crate::swap::CheckStateOutcome::Checked(checked_pending) =
            crate::swap::check_state(&setup.database, vec![pending_hashed_secret]).await.unwrap()
        else {
            panic!("expected Checked");
        };
        assert_eq!(checked_pending[0].state, crate::swap::TokenState::Pending);
        assert_eq!(checked_pending[0].witness, None);

        assert!(matches!(
            crate::swap::swap(&setup.database, &keys, vec![proof.clone()], vec![eight_output])
                .await
                .unwrap(),
            crate::swap::SwapOutcome::Swapped(_)
        ));
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                vec![proof],
                vec![four_left_output, four_right_output],
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::AlreadySpent
        );

        let fresh_proof = mint_proof_directly(&keys, &initial, 8, "fresh-for-dup-out", 29);
        assert_eq!(
            crate::swap::swap(&setup.database, &keys, vec![fresh_proof], vec![eight_output])
                .await
                .unwrap(),
            crate::swap::SwapOutcome::AlreadySigned
        );

        let too_many_hashed_secrets = vec![pending_hashed_secret; 101];
        assert_eq!(
            crate::swap::check_state(&setup.database, too_many_hashed_secrets).await.unwrap(),
            crate::swap::CheckStateOutcome::MaxInputsExceeded
        );
        let too_many_outputs = vec![eight_output.blinded_message; 101];
        assert_eq!(
            crate::swap::restore(&setup.database, too_many_outputs).await.unwrap(),
            crate::swap::RestoreOutcome::MaxOutputsExceeded
        );
    }

    #[tokio::test]
    async fn concurrent_double_spend_behind_barrier_succeeds_exactly_once() {
        const RACERS: usize = 8;
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let shared_proof = mint_proof_directly(&keys, &initial, 8, "raced-proof", 31);
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(RACERS));
        let mut tasks = tokio::task::JoinSet::new();
        for racer in 0..RACERS {
            let database = setup.database.clone();
            let keys = std::sync::Arc::clone(&keys);
            let proof = shared_proof.clone();
            let (output, _) = make_output(
                initial.keyset_id().get(),
                8,
                &format!("raced-out-{racer}"),
                u8::try_from(40 + racer).unwrap(),
            );
            let barrier = std::sync::Arc::clone(&barrier);
            tasks.spawn(async move {
                barrier.wait().await;
                crate::swap::swap(&database, &keys, vec![proof], vec![output]).await
            });
        }

        let mut swapped = 0_usize;
        let mut already_spent = 0_usize;
        while let Some(joined) = tasks.join_next().await {
            match joined.unwrap().unwrap() {
                crate::swap::SwapOutcome::Swapped(_) => swapped += 1,
                crate::swap::SwapOutcome::AlreadySpent => already_spent += 1,
                other => panic!("unexpected double-spend outcome: {other:?}"),
            }
        }
        assert_eq!((swapped, already_spent), (1, RACERS - 1));
        let signature_count: i64 = setup
            .client
            .query_one("SELECT count(*) FROM blind_signatures", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(signature_count, 1);
    }

    #[tokio::test]
    async fn concurrent_duplicate_output_behind_barrier_succeeds_exactly_once() {
        const RACERS: usize = 4;
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let (shared_output, _) = make_output(initial.keyset_id().get(), 8, "shared-output-b", 60);
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(RACERS));
        let mut tasks = tokio::task::JoinSet::new();
        let mut raced_hashed_secrets = Vec::with_capacity(RACERS);
        for racer in 0..RACERS {
            let secret = format!("distinct-proof-dup-out-{racer}");
            raced_hashed_secrets.push(cashu::hash_to_curve(secret.as_bytes()).unwrap());
            let database = setup.database.clone();
            let keys = std::sync::Arc::clone(&keys);
            let proof =
                mint_proof_directly(&keys, &initial, 8, &secret, u8::try_from(70 + racer).unwrap());
            let barrier = std::sync::Arc::clone(&barrier);
            tasks.spawn(async move {
                barrier.wait().await;
                crate::swap::swap(&database, &keys, vec![proof], vec![shared_output]).await
            });
        }

        let mut swapped = 0_usize;
        let mut already_signed = 0_usize;
        while let Some(joined) = tasks.join_next().await {
            match joined.unwrap().unwrap() {
                crate::swap::SwapOutcome::Swapped(_) => swapped += 1,
                crate::swap::SwapOutcome::AlreadySigned => already_signed += 1,
                other => panic!("unexpected duplicate-output outcome: {other:?}"),
            }
        }
        assert_eq!((swapped, already_signed), (1, RACERS - 1));

        let crate::swap::CheckStateOutcome::Checked(states) =
            crate::swap::check_state(&setup.database, raced_hashed_secrets).await.unwrap()
        else {
            panic!("expected Checked");
        };
        let spent_count =
            states.iter().filter(|entry| entry.state == crate::swap::TokenState::Spent).count();
        let unspent_count =
            states.iter().filter(|entry| entry.state == crate::swap::TokenState::Unspent).count();
        assert_eq!((spent_count, unspent_count), (1, RACERS - 1));
    }

    #[tokio::test]
    async fn reversed_order_overlapping_swaps_never_deadlock() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let first_proof = mint_proof_directly(&keys, &initial, 4, "overlap-proof-1", 81);
        let second_proof = mint_proof_directly(&keys, &initial, 4, "overlap-proof-2", 82);
        let (first_output, _) = make_output(initial.keyset_id().get(), 8, "overlap-out-1", 83);
        let (second_output, _) = make_output(initial.keyset_id().get(), 8, "overlap-out-2", 84);

        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
        let (left, right) = tokio::join!(
            {
                let database = setup.database.clone();
                let keys = std::sync::Arc::clone(&keys);
                let barrier = std::sync::Arc::clone(&barrier);
                let inputs = vec![first_proof.clone(), second_proof.clone()];
                let outputs = vec![first_output];
                async move {
                    barrier.wait().await;
                    crate::swap::swap(&database, &keys, inputs, outputs).await.unwrap()
                }
            },
            {
                let database = setup.database.clone();
                let keys = std::sync::Arc::clone(&keys);
                let barrier = std::sync::Arc::clone(&barrier);
                let inputs = vec![second_proof, first_proof];
                let outputs = vec![second_output];
                async move {
                    barrier.wait().await;
                    crate::swap::swap(&database, &keys, inputs, outputs).await.unwrap()
                }
            },
        );
        let outcomes = [left, right];
        let swapped = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, crate::swap::SwapOutcome::Swapped(_)))
            .count();
        let spent = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, crate::swap::SwapOutcome::AlreadySpent))
            .count();
        assert_eq!((swapped, spent), (1, 1), "{outcomes:?}");
    }

    #[tokio::test]
    async fn parallel_independent_swaps_on_small_table_behind_barrier_all_succeed() {
        const WORKERS: usize = 8;
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(WORKERS));
        let mut tasks = tokio::task::JoinSet::new();
        for worker in 0..WORKERS {
            let database = setup.database.clone();
            let keys = std::sync::Arc::clone(&keys);
            let proof = mint_proof_directly(
                &keys,
                &initial,
                8,
                &format!("parallel-in-{worker}"),
                u8::try_from(90 + worker).unwrap(),
            );
            let (output, _) = make_output(
                initial.keyset_id().get(),
                8,
                &format!("parallel-out-{worker}"),
                u8::try_from(110 + worker).unwrap(),
            );
            let barrier = std::sync::Arc::clone(&barrier);
            tasks.spawn(async move {
                barrier.wait().await;
                crate::swap::swap(&database, &keys, vec![proof], vec![output]).await
            });
        }

        let mut succeeded = 0_usize;
        while let Some(joined) = tasks.join_next().await {
            match joined.unwrap().unwrap() {
                crate::swap::SwapOutcome::Swapped(signatures) => {
                    assert_eq!(signatures.len(), 1);
                    succeeded += 1;
                },
                other => panic!("independent swap failed under SSI: {other:?}"),
            }
        }
        assert_eq!(succeeded, WORKERS);
    }

    #[tokio::test]
    async fn warm_and_cold_keyset_cache_preserve_identical_error_precedence() {
        let setup = crate::admin_sessions::tests::setup().await;
        let warm_keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &warm_keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let mut forged = mint_proof_directly(&warm_keys, &initial, 8, "cache-parity-secret", 41);
        let (four_output, _) = make_output(initial.keyset_id().get(), 4, "cache-parity-out-4", 42);
        let (sixteen_output, _) =
            make_output(initial.keyset_id().get(), 16, "cache-parity-out-16", 43);
        let unknown_id = cashu::KeysetId::from_bytes(&[0x00; cashu::KEYSET_ID_V1_BYTES]).unwrap();
        let (unknown_output, _) = make_output(unknown_id, 8, "cache-parity-unknown", 44);
        forged.signature = four_output.blinded_message;

        assert!(warm_keys.cached_keyset(initial.keyset_id().get()).is_some());

        for (outputs, expected) in [
            (vec![four_output, four_output], crate::swap::SwapOutcome::DuplicateOutputs),
            (vec![unknown_output], crate::swap::SwapOutcome::UnknownKeyset),
            (vec![sixteen_output], crate::swap::SwapOutcome::Unbalanced),
        ] {
            let cold_keys = mint_keys();
            assert!(cold_keys.cached_keyset(initial.keyset_id().get()).is_none());

            let warm_outcome = crate::swap::swap(
                &setup.database,
                &warm_keys,
                vec![forged.clone()],
                outputs.clone(),
            )
            .await
            .unwrap();
            let cold_outcome =
                crate::swap::swap(&setup.database, &cold_keys, vec![forged.clone()], outputs)
                    .await
                    .unwrap();
            assert_eq!(warm_outcome, expected);
            assert_eq!(cold_outcome, expected);
        }
    }
}
