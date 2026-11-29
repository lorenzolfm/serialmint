use sha2::Digest as _;

const _: () = assert!(
    crate::keysets::MAX_ARRAY_LENGTH == 100
        && database::queries::proofs::BATCH_MAX.get() == 100
        && database::queries::blind_signatures::BATCH_MAX.get() == 100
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
    OutputsPending,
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

#[derive(Clone)]
struct PreparedInput {
    input: ProofInput,
    hashed_secret: cashu::Point,
    verified_before_transaction: bool,
}

#[derive(Clone)]
struct PreparedOutput {
    output: BlindedMessageInput,
    precomputed: Option<(cashu::Point, cashu::DleqProof)>,
}

pub async fn swap(
    database: &database::Pool,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    inputs: Vec<ProofInput>,
    outputs: Vec<BlindedMessageInput>,
) -> Result<SwapOutcome, SwapError> {
    let max_items = usize::try_from(crate::keysets::MAX_ARRAY_LENGTH)
        .unwrap_or_else(|_| unreachable!("MAX_ARRAY_LENGTH fits in usize"));
    if inputs.is_empty() {
        return Ok(SwapOutcome::EmptyInputs);
    }
    if inputs.len() > max_items {
        return Ok(SwapOutcome::MaxInputsExceeded);
    }
    if outputs.is_empty() {
        return Ok(SwapOutcome::EmptyOutputs);
    }
    if outputs.len() > max_items {
        return Ok(SwapOutcome::MaxOutputsExceeded);
    }

    let mut prepared_inputs = Vec::with_capacity(inputs.len());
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

        let verified_before_transaction =
            if let Some(derived) = mint_keys.cached_keyset(input.keyset_id) {
                let Some(secret_key) = derived.secret_key(input.amount) else {
                    return Ok(SwapOutcome::ProofVerificationFailed);
                };
                if cashu::verify_point(secret_key, &hashed_secret, &input.signature).is_err() {
                    return Ok(SwapOutcome::ProofVerificationFailed);
                }
                true
            } else {
                false
            };

        prepared_inputs.push(PreparedInput { input, hashed_secret, verified_before_transaction });
    }

    let mut prepared_outputs = Vec::with_capacity(outputs.len());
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

        let precomputed = if let Some(derived) = mint_keys.cached_keyset(output.keyset_id) {
            if let Some(secret_key) = derived.secret_key(output.amount) {
                let blinded_signature = cashu::sign(secret_key, &output.blinded_message);
                let dleq =
                    cashu::prove_dleq(secret_key, &output.blinded_message, &blinded_signature)
                        .map_err(SwapError::Dleq)?;
                Some((blinded_signature, dleq))
            } else {
                None
            }
        } else {
            None
        };

        prepared_outputs.push(PreparedOutput { output, precomputed });
    }

    let p2pk_inputs: Vec<cashu::P2pkProofInput<'_>> = prepared_inputs
        .iter()
        .map(|prepared| cashu::P2pkProofInput {
            secret: prepared.input.secret.as_str(),
            signature: prepared.input.signature,
            witness: prepared
                .input
                .witness
                .as_ref()
                .map(database::queries::proofs::ProofWitness::as_str),
        })
        .collect();
    let p2pk_outputs: Vec<cashu::P2pkOutputInput> = prepared_outputs
        .iter()
        .map(|prepared| cashu::P2pkOutputInput {
            amount: prepared.output.amount,
            blinded_message: prepared.output.blinded_message,
        })
        .collect();
    if cashu::verify_p2pk_inputs(
        &p2pk_inputs,
        cashu::P2pkOperation::Swap { outputs: &p2pk_outputs },
        database.now().get().unix_timestamp(),
    )
    .is_err()
    {
        return Ok(SwapOutcome::ProofVerificationFailed);
    }

    let request_digest = swap_request_digest(&prepared_inputs, &prepared_outputs);
    let owned_mint_keys = std::sync::Arc::clone(mint_keys);
    let inputs_for_write = prepared_inputs.clone();
    let outputs_for_write = prepared_outputs.clone();
    let written = database
        .write(async move |connection| {
            execute_swap(
                connection,
                &owned_mint_keys,
                request_digest,
                &inputs_for_write,
                &outputs_for_write,
                input_sum,
                output_sum,
            )
            .await
        })
        .await;

    match written {
        Ok(std::ops::ControlFlow::Continue(outcome)) => Ok(outcome),
        Ok(std::ops::ControlFlow::Break(SwapInternalError::Derivation(error))) => {
            Err(SwapError::Derivation(error))
        },
        Ok(std::ops::ControlFlow::Break(SwapInternalError::Dleq(error))) => {
            Err(SwapError::Dleq(error))
        },
        Err(error) => match error.unique_violation_constraint() {
            Some(database::queries::proofs::PRIMARY_KEY_CONSTRAINT) => {
                classify_swap_conflict(
                    database,
                    request_digest,
                    &prepared_inputs,
                    &prepared_outputs,
                    hashed_secrets,
                    false,
                )
                .await
            },
            Some(database::queries::blind_signatures::PRIMARY_KEY_CONSTRAINT) => {
                classify_swap_conflict(
                    database,
                    request_digest,
                    &prepared_inputs,
                    &prepared_outputs,
                    hashed_secrets,
                    true,
                )
                .await
            },
            _ => Err(SwapError::Database(error)),
        },
    }
}

async fn classify_swap_conflict(
    database: &database::Pool,
    request_digest: database::queries::RequestDigest,
    inputs: &[PreparedInput],
    outputs: &[PreparedOutput],
    hashed_secrets: Vec<cashu::Point>,
    signature_conflict: bool,
) -> Result<SwapOutcome, SwapError> {
    let blinded_messages: Vec<cashu::Point> =
        outputs.iter().map(|prepared| prepared.output.blinded_message).collect();
    let (keysets_list, existing_proofs, existing_signatures) = database
        .read(async move |connection| {
            let keysets_list = database::queries::keysets::list(connection).await?;
            let existing_proofs =
                database::queries::proofs::find_by_hashed_secrets(connection, &hashed_secrets)
                    .await?;
            let existing_signatures =
                database::queries::blind_signatures::find_by_blinded_messages(
                    connection,
                    &blinded_messages,
                )
                .await?;
            Ok((keysets_list, existing_proofs, existing_signatures))
        })
        .await
        .map_err(SwapError::Database)?;

    let keysets: std::collections::HashMap<cashu::KeysetId, database::queries::keysets::Keyset> =
        keysets_list.into_iter().map(|keyset| (keyset.keyset_id(), keyset)).collect();
    let input_keysets: Option<Vec<database::queries::keysets::Keyset>> =
        inputs.iter().map(|prepared| keysets.get(&prepared.input.keyset_id).copied()).collect();
    if let Some(input_keysets) = input_keysets
        && let Some(replayed) = match_swap_replay(
            request_digest,
            inputs,
            &input_keysets,
            outputs,
            &existing_proofs,
            &existing_signatures,
        )
    {
        return Ok(SwapOutcome::Swapped(replayed));
    }
    if signature_conflict {
        return Ok(SwapOutcome::AlreadySigned);
    }
    if existing_proofs
        .iter()
        .any(|proof| matches!(proof.state(), database::queries::proofs::ProofState::Spent { .. }))
    {
        return Ok(SwapOutcome::AlreadySpent);
    }
    Ok(SwapOutcome::Pending)
}

async fn execute_swap(
    connection: &mut database::WriteConnection<'_>,
    mint_keys: &crate::keysets::MintKeys,
    request_digest: database::queries::RequestDigest,
    inputs: &[PreparedInput],
    outputs: &[PreparedOutput],
    input_sum: u64,
    output_sum: u64,
) -> Result<std::ops::ControlFlow<SwapInternalError, SwapOutcome>, database::Error> {
    let keysets_list = database::queries::keysets::list(connection).await?;
    let keysets: std::collections::HashMap<cashu::KeysetId, database::queries::keysets::Keyset> =
        keysets_list.into_iter().map(|keyset| (keyset.keyset_id(), keyset)).collect();

    let mut input_unit: Option<database::queries::keysets::MintUnit> = None;
    let mut input_fees = Vec::with_capacity(inputs.len());
    let mut input_keysets = Vec::with_capacity(inputs.len());
    for prepared in inputs {
        let Some(keyset) = keysets.get(&prepared.input.keyset_id).copied() else {
            return Ok(std::ops::ControlFlow::Continue(SwapOutcome::UnknownKeyset));
        };
        if let Some(unit) = input_unit {
            if unit != keyset.unit() {
                return Ok(std::ops::ControlFlow::Continue(SwapOutcome::MultipleUnits));
            }
        } else {
            input_unit = Some(keyset.unit());
        }
        input_fees.push(keyset.input_fee_parts_per_thousand());
        input_keysets.push(keyset);
    }

    let mut output_unit: Option<database::queries::keysets::MintUnit> = None;
    let mut output_keysets = Vec::with_capacity(outputs.len());
    let mut any_inactive_output_keyset = false;
    for prepared in outputs {
        let Some(keyset) = keysets.get(&prepared.output.keyset_id).copied() else {
            return Ok(std::ops::ControlFlow::Continue(SwapOutcome::UnknownKeyset));
        };
        if !keyset.is_active() {
            any_inactive_output_keyset = true;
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

    if input_unit != output_unit {
        return Ok(std::ops::ControlFlow::Continue(SwapOutcome::UnitMismatch));
    }

    let Ok(fee) = cashu::input_fee(&input_fees) else {
        return Ok(std::ops::ControlFlow::Continue(SwapOutcome::Unbalanced));
    };
    if input_sum.checked_sub(fee) != Some(output_sum) {
        return Ok(std::ops::ControlFlow::Continue(SwapOutcome::Unbalanced));
    }

    let mut derived_cache: std::collections::HashMap<
        cashu::KeysetId,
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

    let mut new_proofs = Vec::with_capacity(inputs.len());
    let mut hashed_secrets = Vec::with_capacity(inputs.len());
    for (prepared, keyset) in inputs.iter().zip(&input_keysets) {
        if !prepared.verified_before_transaction {
            let derived = &derived_cache[&keyset.keyset_id()];
            let Some(secret_key) = derived.secret_key(prepared.input.amount) else {
                return Ok(std::ops::ControlFlow::Continue(SwapOutcome::ProofVerificationFailed));
            };
            if cashu::verify_point(secret_key, &prepared.hashed_secret, &prepared.input.signature)
                .is_err()
            {
                return Ok(std::ops::ControlFlow::Continue(SwapOutcome::ProofVerificationFailed));
            }
        }
        let Ok(amount) = database::queries::Denomination::new(prepared.input.amount) else {
            return Ok(std::ops::ControlFlow::Continue(SwapOutcome::ProofVerificationFailed));
        };
        hashed_secrets.push(prepared.hashed_secret);
        new_proofs.push(database::queries::proofs::NewSpentProof {
            hashed_secret: prepared.hashed_secret,
            keyset_row_id: keyset.id(),
            amount,
            secret: prepared.input.secret.clone(),
            signature: prepared.input.signature,
            witness: prepared.input.witness.clone(),
        });
    }

    for (prepared, keyset) in outputs.iter().zip(&output_keysets) {
        let derived = &derived_cache[&keyset.keyset_id()];
        if derived.secret_key(prepared.output.amount).is_none() {
            return Ok(std::ops::ControlFlow::Continue(SwapOutcome::AmountOutOfRange));
        }
    }

    let existing_proofs =
        database::queries::proofs::find_by_hashed_secrets(connection, &hashed_secrets).await?;
    let blinded_messages: Vec<cashu::Point> =
        outputs.iter().map(|prepared| prepared.output.blinded_message).collect();
    let existing_signatures = database::queries::blind_signatures::find_by_blinded_messages(
        connection,
        &blinded_messages,
    )
    .await?;

    if !existing_proofs.is_empty()
        && let Some(replayed) = match_swap_replay(
            request_digest,
            inputs,
            &input_keysets,
            outputs,
            &existing_proofs,
            &existing_signatures,
        )
    {
        return Ok(std::ops::ControlFlow::Continue(SwapOutcome::Swapped(replayed)));
    }
    if any_inactive_output_keyset {
        return Ok(std::ops::ControlFlow::Continue(SwapOutcome::InactiveKeyset));
    }
    if !existing_proofs.is_empty() {
        if existing_proofs.iter().any(|proof| {
            matches!(proof.state(), database::queries::proofs::ProofState::Spent { .. })
        }) {
            return Ok(std::ops::ControlFlow::Continue(SwapOutcome::AlreadySpent));
        }
        return Ok(std::ops::ControlFlow::Continue(SwapOutcome::Pending));
    }

    if !existing_signatures.is_empty() {
        return Ok(std::ops::ControlFlow::Continue(SwapOutcome::AlreadySigned));
    }
    let pending_change = database::queries::melt_quotes::find_change_outputs_by_blinded_messages(
        connection,
        &blinded_messages,
    )
    .await?;
    if !pending_change.is_empty() {
        return Ok(std::ops::ControlFlow::Continue(SwapOutcome::OutputsPending));
    }

    let mut new_signatures = Vec::with_capacity(outputs.len());
    let mut issued = Vec::with_capacity(outputs.len());
    for (prepared, keyset) in outputs.iter().zip(&output_keysets) {
        let (blinded_signature, dleq) = if let Some(pair) = prepared.precomputed {
            pair
        } else {
            let derived = &derived_cache[&keyset.keyset_id()];
            let secret_key = derived
                .secret_key(prepared.output.amount)
                .unwrap_or_else(|| unreachable!("output denomination already validated"));
            let blinded_signature = cashu::sign(secret_key, &prepared.output.blinded_message);
            let dleq = match cashu::prove_dleq(
                secret_key,
                &prepared.output.blinded_message,
                &blinded_signature,
            ) {
                Ok(dleq) => dleq,
                Err(error) => {
                    return Ok(std::ops::ControlFlow::Break(SwapInternalError::Dleq(error)));
                },
            };
            (blinded_signature, dleq)
        };
        let amount = database::queries::Denomination::new(prepared.output.amount)
            .unwrap_or_else(|_| unreachable!("supported output denomination is valid"));
        new_signatures.push(database::queries::blind_signatures::NewBlindSignature {
            blinded_message: prepared.output.blinded_message,
            keyset_row_id: keyset.id(),
            amount,
            blinded_signature,
            dleq,
        });
        issued.push(IssuedSignature {
            amount: prepared.output.amount,
            keyset_id: keyset.keyset_id(),
            blinded_signature,
            dleq,
        });
    }

    new_proofs.sort_unstable_by_key(|proof| proof.hashed_secret.to_compressed_bytes());
    new_signatures
        .sort_unstable_by_key(|signature| signature.blinded_message.to_compressed_bytes());

    database::queries::proofs::insert_spent(connection, &new_proofs, Some(request_digest)).await?;
    database::queries::proofs::bump_state_versions(connection, &hashed_secrets).await?;
    database::queries::blind_signatures::insert_batch(
        connection,
        &new_signatures,
        database::queries::blind_signatures::SignatureQuote::Swap,
        Some(request_digest),
    )
    .await?;
    for hashed_secret in &hashed_secrets {
        crate::watch::changed::<ProofStateWatch>(connection, hashed_secret).await?;
    }

    assert_eq!(issued.len(), outputs.len());
    Ok(std::ops::ControlFlow::Continue(SwapOutcome::Swapped(issued)))
}

fn swap_request_digest(
    inputs: &[PreparedInput],
    outputs: &[PreparedOutput],
) -> database::queries::RequestDigest {
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"cashu-mint:nut19:swap:v1");
    let input_count =
        u32::try_from(inputs.len()).unwrap_or_else(|_| unreachable!("inputs length fits in u32"));
    hasher.update(input_count.to_be_bytes());
    for prepared in inputs {
        let keyset_bytes = prepared.input.keyset_id.as_bytes();
        let keyset_length = u32::try_from(keyset_bytes.len())
            .unwrap_or_else(|_| unreachable!("keyset id length fits in u32"));
        hasher.update(keyset_length.to_be_bytes());
        hasher.update(keyset_bytes);
        hasher.update(prepared.input.amount.to_be_bytes());
        hasher.update(prepared.hashed_secret.to_compressed_bytes());
        hasher.update(prepared.input.signature.to_compressed_bytes());
    }
    let output_count =
        u32::try_from(outputs.len()).unwrap_or_else(|_| unreachable!("outputs length fits in u32"));
    hasher.update(output_count.to_be_bytes());
    for prepared in outputs {
        let keyset_bytes = prepared.output.keyset_id.as_bytes();
        let keyset_length = u32::try_from(keyset_bytes.len())
            .unwrap_or_else(|_| unreachable!("keyset id length fits in u32"));
        hasher.update(keyset_length.to_be_bytes());
        hasher.update(keyset_bytes);
        hasher.update(prepared.output.amount.to_be_bytes());
        hasher.update(prepared.output.blinded_message.to_compressed_bytes());
    }
    database::queries::RequestDigest::new(hasher.finalize().into())
}

fn match_swap_replay(
    request_digest: database::queries::RequestDigest,
    inputs: &[PreparedInput],
    input_keysets: &[database::queries::keysets::Keyset],
    outputs: &[PreparedOutput],
    existing_proofs: &[database::queries::proofs::StoredProof],
    existing_signatures: &[database::queries::blind_signatures::StoredBlindSignature],
) -> Option<Vec<IssuedSignature>> {
    if existing_proofs.len() != inputs.len() || existing_signatures.len() != outputs.len() {
        return None;
    }
    let proofs_by_secret: std::collections::HashMap<
        [u8; cashu::POINT_COMPRESSED_BYTES],
        &database::queries::proofs::StoredProof,
    > = existing_proofs
        .iter()
        .map(|proof| (proof.hashed_secret().to_compressed_bytes(), proof))
        .collect();
    for (prepared, keyset) in inputs.iter().zip(input_keysets) {
        let stored = proofs_by_secret.get(&prepared.hashed_secret.to_compressed_bytes())?;
        let database::queries::proofs::ProofState::Spent { .. } = stored.state() else {
            return None;
        };
        if stored.melt_quote_id().is_some()
            || stored.request_digest() != Some(request_digest)
            || stored.keyset_row_id() != keyset.id()
            || stored.amount() != prepared.input.amount
            || stored.signature() != prepared.input.signature
        {
            return None;
        }
    }

    let signatures_by_blinded: std::collections::HashMap<
        [u8; cashu::POINT_COMPRESSED_BYTES],
        &database::queries::blind_signatures::StoredBlindSignature,
    > = existing_signatures
        .iter()
        .map(|signature| (signature.blinded_message().to_compressed_bytes(), signature))
        .collect();
    let mut replayed = Vec::with_capacity(outputs.len());
    for prepared in outputs {
        let stored =
            signatures_by_blinded.get(&prepared.output.blinded_message.to_compressed_bytes())?;
        if stored.mint_quote_id().is_some()
            || stored.melt_quote_id().is_some()
            || stored.request_digest() != Some(request_digest)
            || stored.keyset_id() != prepared.output.keyset_id
            || stored.amount() != prepared.output.amount
        {
            return None;
        }
        replayed.push(IssuedSignature {
            amount: stored.amount(),
            keyset_id: stored.keyset_id(),
            blinded_signature: stored.blinded_signature(),
            dleq: stored.dleq(),
        });
    }
    Some(replayed)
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

pub struct ProofStateWatch;

impl crate::watch::Watch for ProofStateWatch {
    const TOPIC: crate::watch::Topic = crate::watch::Topic::new("proof-state");

    type Key = cashu::Point;

    type Value = CheckedProofState;

    fn key(text: &str) -> Option<Self::Key> {
        cashu::Point::from_hex(text).ok()
    }

    fn format_key(key: &Self::Key) -> String {
        key.to_hex()
    }

    async fn read(
        connection: &mut database::ReadConnection<'_>,
        keys: &[Self::Key],
    ) -> Result<crate::watch::Values<Self>, database::Error> {
        assert!(keys.len() <= crate::watch::READ_KEYS_MAX, "{} proof keys", keys.len());
        let found = database::queries::proofs::find_by_hashed_secrets(connection, keys).await?;
        let versions = database::queries::proofs::find_state_versions(connection, keys).await?;
        let by_point: std::collections::HashMap<
            cashu::Point,
            database::queries::proofs::StoredProof,
        > = found.into_iter().map(|proof| (proof.hashed_secret(), proof)).collect();
        let version_by_point: std::collections::HashMap<cashu::Point, u64> =
            versions.into_iter().collect();
        let mut results = Vec::with_capacity(keys.len());
        for &hashed_secret in keys {
            let (fallback_version, state, witness) = match by_point.get(&hashed_secret) {
                Some(proof) => match proof.state() {
                    database::queries::proofs::ProofState::Pending => {
                        (1_u64, TokenState::Pending, None)
                    },
                    database::queries::proofs::ProofState::Spent { .. } => {
                        (2_u64, TokenState::Spent, proof.witness().map(str::to_owned))
                    },
                },
                None => (0_u64, TokenState::Unspent, None),
            };
            let version = version_by_point.get(&hashed_secret).copied().unwrap_or(fallback_version);
            results.push((
                hashed_secret,
                crate::watch::Versioned {
                    version: crate::watch::Version::new(version),
                    value: CheckedProofState { hashed_secret, state, witness },
                },
            ));
        }
        Ok(results)
    }

    fn is_last(value: &Self::Value) -> bool {
        value.state == TokenState::Spent
    }
}

pub async fn watch_proof_state(
    database: &database::Pool,
    hub: &crate::watch::Hub<ProofStateWatch>,
    hashed_secret: cashu::Point,
) -> Result<crate::watch::Opened<ProofStateWatch>, database::Error> {
    hub.open(database, hashed_secret).await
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
    let max_items = usize::try_from(crate::keysets::MAX_ARRAY_LENGTH)
        .unwrap_or_else(|_| unreachable!("MAX_ARRAY_LENGTH fits in usize"));
    if hashed_secrets.len() > max_items {
        return Ok(CheckStateOutcome::MaxInputsExceeded);
    }
    if hashed_secrets.is_empty() {
        return Ok(CheckStateOutcome::Checked(Vec::new()));
    }

    let mut unique = Vec::with_capacity(hashed_secrets.len());
    let mut seen = std::collections::HashSet::with_capacity(hashed_secrets.len());
    for point in &hashed_secrets {
        if seen.insert(point.to_compressed_bytes()) {
            unique.push(*point);
        }
    }

    let found = database
        .read(async move |connection| {
            database::queries::proofs::find_by_hashed_secrets(connection, &unique).await
        })
        .await?;

    let by_point: std::collections::HashMap<
        [u8; cashu::POINT_COMPRESSED_BYTES],
        database::queries::proofs::StoredProof,
    > = found
        .into_iter()
        .map(|proof| (proof.hashed_secret().to_compressed_bytes(), proof))
        .collect();

    let states = hashed_secrets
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
    let max_items = usize::try_from(crate::keysets::MAX_ARRAY_LENGTH)
        .unwrap_or_else(|_| unreachable!("MAX_ARRAY_LENGTH fits in usize"));
    if blinded_messages.len() > max_items {
        return Ok(RestoreOutcome::MaxOutputsExceeded);
    }
    if blinded_messages.is_empty() {
        return Ok(RestoreOutcome::Restored(Vec::new()));
    }

    let mut unique = Vec::with_capacity(blinded_messages.len());
    let mut seen = std::collections::HashSet::with_capacity(blinded_messages.len());
    for blinded_message in &blinded_messages {
        if seen.insert(blinded_message.to_compressed_bytes()) {
            unique.push(*blinded_message);
        }
    }

    let found = database
        .read(async move |connection| {
            database::queries::blind_signatures::find_by_blinded_messages(connection, &unique).await
        })
        .await?;

    let by_point: std::collections::HashMap<
        [u8; cashu::POINT_COMPRESSED_BYTES],
        database::queries::blind_signatures::StoredBlindSignature,
    > = found
        .into_iter()
        .map(|signature| (signature.blinded_message().to_compressed_bytes(), signature))
        .collect();

    let mut restored = Vec::new();
    for blinded_message in blinded_messages {
        if let Some(stored) = by_point.get(&blinded_message.to_compressed_bytes()) {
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
        keyset: &database::queries::keysets::Keyset,
        amount: u64,
        secret: &str,
        blinding_byte: u8,
    ) -> crate::swap::ProofInput {
        let derived = keys.keyset_for(keyset).unwrap();
        let secret_key = derived.secret_key(amount).unwrap();
        let blinding = scalar_from(blinding_byte);
        let blinded_message = cashu::blind(secret.as_bytes(), &blinding).unwrap();
        let blinded_signature = cashu::sign(secret_key, &blinded_message);
        let signature =
            cashu::unblind(&blinded_signature, &blinding, &secret_key.public_key()).unwrap();
        crate::swap::ProofInput {
            amount,
            keyset_id: keyset.keyset_id(),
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
            make_output(initial.keyset_id(), 4, "swapped-first", 12);
        let (second_output, second_blinding) =
            make_output(initial.keyset_id(), 4, "swapped-second", 13);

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

        let derived = keys.keyset_for(&initial).unwrap();
        let mut swapped_proofs = Vec::new();
        for ((output, blinding), signature) in
            [(first_output, first_blinding), (second_output, second_blinding)]
                .into_iter()
                .zip(&signatures)
        {
            assert_eq!(signature.amount, 4);
            assert_eq!(signature.keyset_id, initial.keyset_id());
            let mint_public_key = derived.public_keys()[&4];
            cashu::verify_dleq_blind_signature(
                &mint_public_key,
                &output.blinded_message,
                &signature.blinded_signature,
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

        let (unknown_output, _) = make_output(initial.keyset_id(), 4, "never-signed", 14);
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
                input_fee_parts_per_thousand: crate::keysets::InputFeePartsPerThousand::new(1000)
                    .unwrap(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        let proof_on_inactive = crate::swap::ProofInput {
            amount: 4,
            keyset_id: initial.keyset_id(),
            secret: database::queries::proofs::ProofSecret::try_from("swapped-first".to_owned())
                .unwrap(),
            signature: swapped_proofs[0].1,
            witness: None,
        };
        let (to_inactive_output, _) = make_output(initial.keyset_id(), 4, "blocked-inactive", 15);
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
            make_output(fee_keyset.keyset_id(), 4, "migrated-to-fee", 16);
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
        let fee_derived = keys.keyset_for(&fee_keyset).unwrap();
        let fee_proof = crate::swap::ProofInput {
            amount: 4,
            keyset_id: fee_keyset.keyset_id(),
            secret: database::queries::proofs::ProofSecret::try_from("migrated-to-fee".to_owned())
                .unwrap(),
            signature: cashu::unblind(
                &migrated_signatures[0].blinded_signature,
                &fee_blinding,
                &fee_derived.public_keys()[&4],
            )
            .unwrap(),
            witness: None,
        };

        let (unpaid_fee_output, _) = make_output(fee_keyset.keyset_id(), 4, "forgets-fee", 17);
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

        let (after_fee_two, _) = make_output(fee_keyset.keyset_id(), 2, "after-fee-2", 18);
        let (after_fee_one, _) = make_output(fee_keyset.keyset_id(), 1, "after-fee-1", 19);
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
        let (eight_output, _) = make_output(initial.keyset_id(), 8, "out-8", 22);
        let (four_left_output, _) = make_output(initial.keyset_id(), 4, "out-4-left", 23);
        let (four_right_output, _) = make_output(initial.keyset_id(), 4, "out-4-right", 24);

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
            keyset_id: initial.keyset_id(),
            blinded_message: eight_output.blinded_message,
        };
        let proof_four = mint_proof_directly(&keys, &initial, 4, "valid-4", 26);
        let (one_output, _) = make_output(initial.keyset_id(), 1, "out-1", 27);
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
        let melt_quote_id: i64 = setup
            .client
            .query_one(
                "INSERT INTO melt_quotes (
                   quote_sha256, unit, amount, fee_reserve, request, payment_hash,
                   created_at, expires_at, pending_at, state_version
                 ) VALUES (
                   decode(repeat('aa', 32), 'hex'), 'sat', 8, 2, 'lnbc80n1swaptest',
                   decode(repeat('bb', 32), 'hex'),
                   now(), now() + INTERVAL '15 minutes', now(), 1
                 )
                 RETURNING id",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        setup
            .client
            .execute(
                "INSERT INTO proofs (
                   hashed_secret, keyset_id, amount, secret, signature, witness,
                   seen_at, spent_at, melt_quote_id
                 ) VALUES ($1::bytea, $2, 8, 'pending-secret', $3::bytea, 'secret-preimage',
                   now(), NULL, $4)",
                &[
                    &pending_hashed_secret.to_compressed_bytes().as_slice(),
                    &*initial.id(),
                    &pending_proof.signature.to_compressed_bytes().as_slice(),
                    &melt_quote_id,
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
                initial.keyset_id(),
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

        let (shared_output, _) = make_output(initial.keyset_id(), 8, "shared-output-b", 60);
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
        let (first_output, _) = make_output(initial.keyset_id(), 8, "overlap-out-1", 83);
        let (second_output, _) = make_output(initial.keyset_id(), 8, "overlap-out-2", 84);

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
                initial.keyset_id(),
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
}
