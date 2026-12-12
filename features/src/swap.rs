const _: () = assert!(crate::keysets::ARRAY_LENGTH_MAX == 100);
const _: () = assert!(crate::keysets::ARRAY_LENGTH_MAX_USIZE == 100);
const _: () = assert!(database::queries::proofs::BATCH_MAX.get() == 100);
const _: () = assert!(database::queries::proofs::BATCH_MAX_USIZE == 100);
const _: () = assert!(database::queries::blind_signatures::BATCH_MAX.get() == 100);
const _: () = assert!(database::queries::blind_signatures::BATCH_MAX_USIZE == 100);
const _: () = assert!(crate::keysets::ARRAY_LENGTH_MAX_USIZE <= cashu::INPUT_FEES_MAX);
const _: () = assert!(
    (1_u64 << (crate::keysets::DENOMINATION_COUNT - 1)) == database::queries::DENOMINATION_MAX
);
const _: () = assert!(100_u64.checked_mul(database::queries::DENOMINATION_MAX).is_some());
const _: () = assert!(
    crate::keysets::ARRAY_LENGTH_MAX_USIZE * 2
        <= database::queries::keysets::KEYSET_COUNT_MAX_USIZE
);

pub type SwapBatch<T> =
    database::queries::NonEmptyBatch<T, { crate::keysets::ARRAY_LENGTH_MAX_USIZE }>;

pub type QueryBatch<T> =
    database::queries::BoundedBatch<T, { crate::keysets::ARRAY_LENGTH_MAX_USIZE }>;

type KeysetLookupBatch = database::queries::NonEmptyBatch<
    database::queries::keysets::KeysetIdV2,
    { database::queries::keysets::KEYSET_COUNT_MAX_USIZE },
>;

#[derive(Debug, Clone, PartialEq)]
pub struct ProofInput {
    pub amount: database::queries::Denomination,
    pub keyset_id: cashu::KeysetId,
    pub secret: database::queries::proofs::ProofSecret,
    pub signature: cashu::Point,
    pub witness: Option<database::queries::proofs::ProofWitness>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlindedMessageInput {
    pub amount: database::queries::Denomination,
    pub keyset_id: cashu::KeysetId,
    pub blinded_message: cashu::Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IssuedSignature {
    pub amount: database::queries::Denomination,
    pub keyset_id: database::queries::keysets::KeysetIdV2,
    pub blinded_signature: cashu::Point,
    pub dleq: cashu::DleqProof,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum SwapOutcome {
    Swapped(Vec<IssuedSignature>),
    DuplicateInputs,
    DuplicateOutputs,
    UnknownKeyset,
    InactiveKeyset,
    MultipleUnits,
    UnitMismatch,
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
    CryptoCancelled(tokio::task::JoinError),
}

impl std::fmt::Display for SwapError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(formatter, "swapping proofs: {error}"),
            Self::Derivation(error) => std::fmt::Display::fmt(error, formatter),
            Self::HashToCurve(error) => std::fmt::Display::fmt(error, formatter),
            Self::Dleq(error) => std::fmt::Display::fmt(error, formatter),
            Self::CryptoCancelled(error) => {
                write!(formatter, "swap cryptography was cancelled: {error}")
            },
        }
    }
}

impl std::error::Error for SwapError {}

struct StagedInput {
    amount: database::queries::Denomination,
    keyset_id: database::queries::keysets::KeysetIdV2,
    secret: database::queries::proofs::HashedProofSecret,
    signature: cashu::Point,
    witness: Option<database::queries::proofs::ProofWitness>,
}

#[derive(Clone, Copy)]
struct StagedOutput {
    amount: database::queries::Denomination,
    keyset_id: database::queries::keysets::KeysetIdV2,
    blinded_message: cashu::Point,
}

struct StagedSwap {
    inputs: SwapBatch<StagedInput>,
    outputs: SwapBatch<StagedOutput>,
    hashed_secrets: SwapBatch<cashu::Point>,
    distinct_keyset_ids: KeysetLookupBatch,
    input_sum: u64,
    output_sum: u64,
}

enum StageOutcome {
    Staged(StagedSwap),
    Refused(SwapOutcome),
}

struct ResolvedSwap {
    input_keysets: SwapBatch<database::queries::keysets::Keyset>,
    output_keysets: SwapBatch<database::queries::keysets::ActiveKeyset>,
    fee: u64,
}

enum ResolveOutcome {
    Ready(ResolvedSwap),
    Refused(SwapOutcome),
}

struct SignedSwap {
    new_proofs: SwapBatch<database::queries::proofs::NewSpentProof>,
    new_signatures: SwapBatch<database::queries::blind_signatures::NewBlindSignature>,
    issued: Vec<IssuedSignature>,
    hashed_secrets: SwapBatch<cashu::Point>,
    output_keyset_ids: KeysetLookupBatch,
}

enum VerifyAndSignOutcome {
    Signed(SignedSwap),
    Refused(SwapOutcome),
}

enum CommitOutcome {
    Committed,
    InactiveKeysets(KeysetLookupBatch),
}

fn stage_swap(
    inputs: SwapBatch<ProofInput>,
    outputs: SwapBatch<BlindedMessageInput>,
) -> Result<StageOutcome, cashu::HashToCurveError> {
    let mut hashed_inputs = Vec::with_capacity(inputs.len());
    let mut hashed_secrets = Vec::with_capacity(inputs.len());
    let mut seen_inputs = std::collections::HashSet::with_capacity(inputs.len());
    let mut input_sum: u64 = 0;
    for input in inputs.into_vec() {
        input_sum = input_sum
            .checked_add(input.amount.get())
            .unwrap_or_else(|| unreachable!("ARRAY_LENGTH_MAX * DENOMINATION_MAX fits in u64"));
        let hashed = database::queries::proofs::HashedProofSecret::new(input.secret)?;
        let hashed_secret = hashed.hashed_secret();
        if !seen_inputs.insert(hashed_secret.to_compressed_bytes()) {
            return Ok(StageOutcome::Refused(SwapOutcome::DuplicateInputs));
        }
        hashed_secrets.push(hashed_secret);
        hashed_inputs.push((input.amount, input.keyset_id, hashed, input.signature, input.witness));
    }

    let mut raw_outputs = Vec::with_capacity(outputs.len());
    let mut seen_outputs = std::collections::HashSet::with_capacity(outputs.len());
    let mut output_sum: u64 = 0;
    for output in outputs.into_vec() {
        output_sum = output_sum
            .checked_add(output.amount.get())
            .unwrap_or_else(|| unreachable!("ARRAY_LENGTH_MAX * DENOMINATION_MAX fits in u64"));
        if !seen_outputs.insert(output.blinded_message.to_compressed_bytes()) {
            return Ok(StageOutcome::Refused(SwapOutcome::DuplicateOutputs));
        }
        raw_outputs.push(output);
    }

    let mut distinct_keyset_ids = Vec::new();
    let mut seen_keyset_ids = std::collections::HashSet::new();

    let mut staged_inputs = Vec::with_capacity(hashed_inputs.len());
    for (amount, keyset_id, secret, signature, witness) in hashed_inputs {
        let Ok(keyset_id) = database::queries::keysets::KeysetIdV2::try_from(keyset_id) else {
            return Ok(StageOutcome::Refused(SwapOutcome::UnknownKeyset));
        };
        if seen_keyset_ids.insert(keyset_id) {
            distinct_keyset_ids.push(keyset_id);
        }
        staged_inputs.push(StagedInput { amount, keyset_id, secret, signature, witness });
    }

    let mut staged_outputs = Vec::with_capacity(raw_outputs.len());
    for output in raw_outputs {
        let Ok(keyset_id) = database::queries::keysets::KeysetIdV2::try_from(output.keyset_id)
        else {
            return Ok(StageOutcome::Refused(SwapOutcome::UnknownKeyset));
        };
        if seen_keyset_ids.insert(keyset_id) {
            distinct_keyset_ids.push(keyset_id);
        }
        staged_outputs.push(StagedOutput {
            amount: output.amount,
            keyset_id,
            blinded_message: output.blinded_message,
        });
    }

    assert_eq!(staged_inputs.len(), seen_inputs.len());
    assert_eq!(staged_outputs.len(), seen_outputs.len());
    assert_eq!(hashed_secrets.len(), staged_inputs.len());
    assert_eq!(distinct_keyset_ids.len(), seen_keyset_ids.len());

    let inputs = SwapBatch::try_from_vec(staged_inputs)
        .unwrap_or_else(|_| unreachable!("staged_inputs came from SwapBatch"));
    let outputs = SwapBatch::try_from_vec(staged_outputs)
        .unwrap_or_else(|_| unreachable!("staged_outputs came from SwapBatch"));
    let hashed_secrets = SwapBatch::try_from_vec(hashed_secrets)
        .unwrap_or_else(|_| unreachable!("hashed_secrets came from SwapBatch"));
    let distinct_keyset_ids =
        KeysetLookupBatch::try_from_vec(distinct_keyset_ids).unwrap_or_else(|_| {
            unreachable!("distinct_keyset_ids is non-empty and bounded by 2 * ARRAY_LENGTH_MAX")
        });

    Ok(StageOutcome::Staged(StagedSwap {
        inputs,
        outputs,
        hashed_secrets,
        distinct_keyset_ids,
        input_sum,
        output_sum,
    }))
}

async fn resolve_keysets(
    database: &database::Pool,
    mint_keys: &crate::keysets::MintKeys,
    staged: &StagedSwap,
) -> Result<ResolveOutcome, database::Error> {
    let (mut keysets, missing) = mint_keys.cached_metadata(&staged.distinct_keyset_ids);
    if !missing.is_empty() {
        let missing = KeysetLookupBatch::try_from_vec(missing).unwrap_or_else(|_| {
            unreachable!("missing is a non-empty subset of distinct_keyset_ids")
        });
        let loaded = database
            .read(async move |connection| {
                database::queries::keysets::find_by_keyset_ids(connection, &missing).await
            })
            .await?;
        mint_keys.cache_metadata(&loaded);
        for keyset in loaded {
            assert!(keysets.insert(keyset.keyset_id(), keyset).is_none());
        }
    }

    let mut input_fees = Vec::with_capacity(staged.inputs.len());
    let mut input_keysets: Vec<database::queries::keysets::Keyset> =
        Vec::with_capacity(staged.inputs.len());
    for staged_input in staged.inputs.iter() {
        let Some(keyset) = keysets.get(&staged_input.keyset_id).copied() else {
            return Ok(ResolveOutcome::Refused(SwapOutcome::UnknownKeyset));
        };
        if let Some(first) = input_keysets.first()
            && first.unit() != keyset.unit()
        {
            return Ok(ResolveOutcome::Refused(SwapOutcome::MultipleUnits));
        }
        input_fees.push(keyset.input_fee_parts_per_thousand().get());
        input_keysets.push(keyset);
    }

    let mut output_keysets: Vec<database::queries::keysets::ActiveKeyset> =
        Vec::with_capacity(staged.outputs.len());
    for staged_output in staged.outputs.iter() {
        let Some(keyset) = keysets.get(&staged_output.keyset_id).copied() else {
            return Ok(ResolveOutcome::Refused(SwapOutcome::UnknownKeyset));
        };
        let database::queries::keysets::Keyset::Active(active) = keyset else {
            return Ok(ResolveOutcome::Refused(SwapOutcome::InactiveKeyset));
        };
        if let Some(first) = output_keysets.first()
            && first.unit() != active.unit()
        {
            return Ok(ResolveOutcome::Refused(SwapOutcome::MultipleUnits));
        }
        output_keysets.push(active);
    }

    let input_keysets = SwapBatch::try_from_vec(input_keysets)
        .unwrap_or_else(|_| unreachable!("input_keysets came from SwapBatch"));
    let output_keysets = SwapBatch::try_from_vec(output_keysets)
        .unwrap_or_else(|_| unreachable!("output_keysets came from SwapBatch"));
    assert_eq!(input_keysets.len(), staged.inputs.len());
    assert_eq!(output_keysets.len(), staged.outputs.len());

    let input_unit = input_keysets.first().unit();
    let output_unit = output_keysets.first().unit();
    if input_unit != output_unit {
        return Ok(ResolveOutcome::Refused(SwapOutcome::UnitMismatch));
    }

    let fee = cashu::input_fee(&input_fees)
        .unwrap_or_else(|_| unreachable!("inputs bounded by ARRAY_LENGTH_MAX <= INPUT_FEES_MAX"));
    if staged.input_sum.checked_sub(fee) != Some(staged.output_sum) {
        return Ok(ResolveOutcome::Refused(SwapOutcome::Unbalanced));
    }

    Ok(ResolveOutcome::Ready(ResolvedSwap { input_keysets, output_keysets, fee }))
}

fn verify_and_sign(
    mint_keys: &crate::keysets::MintKeys,
    staged: &StagedSwap,
    resolved: &ResolvedSwap,
) -> Result<VerifyAndSignOutcome, SwapError> {
    assert_eq!(resolved.input_keysets.len(), staged.inputs.len());
    assert_eq!(resolved.output_keysets.len(), staged.outputs.len());

    let mut derived_cache: std::collections::HashMap<
        database::queries::keysets::KeysetIdV2,
        std::sync::Arc<crate::keysets::DerivedKeyset>,
    > = std::collections::HashMap::new();
    for keyset in resolved.input_keysets.iter() {
        if let std::collections::hash_map::Entry::Vacant(vacant) =
            derived_cache.entry(keyset.keyset_id())
        {
            let derived = mint_keys.keyset_for(keyset).map_err(SwapError::Derivation)?;
            vacant.insert(derived);
        }
    }

    for (staged_input, keyset) in staged.inputs.iter().zip(resolved.input_keysets.iter()) {
        let derived = &derived_cache[&keyset.keyset_id()];
        let secret_key = derived.secret_key(staged_input.amount);
        let hashed_secret = staged_input.secret.hashed_secret();
        if cashu::verify_point(
            secret_key,
            cashu::PointSignature {
                hashed_secret: &hashed_secret,
                signature: &staged_input.signature,
            },
        )
        .is_err()
        {
            return Ok(VerifyAndSignOutcome::Refused(SwapOutcome::ProofVerificationFailed));
        }
    }

    let new_proofs: Vec<database::queries::proofs::NewSpentProof> = staged
        .inputs
        .iter()
        .zip(resolved.input_keysets.iter())
        .map(|(staged_input, keyset)| database::queries::proofs::NewSpentProof {
            secret: staged_input.secret.clone(),
            keyset_row_id: keyset.id(),
            amount: staged_input.amount,
            signature: staged_input.signature,
            witness: staged_input.witness.clone(),
        })
        .collect();

    let mut output_keyset_ids = Vec::with_capacity(resolved.output_keysets.len());
    let mut seen_output_keyset_ids = std::collections::HashSet::new();
    for active in resolved.output_keysets.iter() {
        if seen_output_keyset_ids.insert(active.keyset_id()) {
            output_keyset_ids.push(active.keyset_id());
        }
        if let std::collections::hash_map::Entry::Vacant(vacant) =
            derived_cache.entry(active.keyset_id())
        {
            let derived = mint_keys.active_keyset_for(active).map_err(SwapError::Derivation)?;
            vacant.insert(derived);
        }
    }

    let mut new_signatures = Vec::with_capacity(staged.outputs.len());
    let mut issued = Vec::with_capacity(staged.outputs.len());
    for (staged_output, active) in staged.outputs.iter().zip(resolved.output_keysets.iter()) {
        let derived = &derived_cache[&active.keyset_id()];
        let secret_key = derived.secret_key(staged_output.amount);
        let signed = cashu::sign_with_dleq(secret_key, &staged_output.blinded_message)
            .map_err(SwapError::Dleq)?;
        new_signatures.push(database::queries::blind_signatures::NewBlindSignature::new(
            active,
            staged_output.blinded_message,
            staged_output.amount,
            signed,
        ));
        issued.push(IssuedSignature {
            amount: staged_output.amount,
            keyset_id: active.keyset_id(),
            blinded_signature: signed.blinded_signature,
            dleq: signed.dleq,
        });
    }

    let mut new_proofs = SwapBatch::try_from_vec(new_proofs)
        .unwrap_or_else(|_| unreachable!("new_proofs came from SwapBatch"));
    let mut new_signatures = SwapBatch::try_from_vec(new_signatures)
        .unwrap_or_else(|_| unreachable!("new_signatures came from SwapBatch"));
    let output_keyset_ids = KeysetLookupBatch::try_from_vec(output_keyset_ids)
        .unwrap_or_else(|_| unreachable!("output_keyset_ids came from SwapBatch"));

    new_proofs.sort_unstable_by_key(|proof| proof.secret.hashed_secret().to_compressed_bytes());
    new_signatures
        .sort_unstable_by_key(|signature| signature.blinded_message().to_compressed_bytes());

    assert_eq!(new_proofs.len(), staged.inputs.len());
    assert_eq!(new_signatures.len(), staged.outputs.len());
    assert_eq!(issued.len(), staged.outputs.len());
    assert!(new_proofs.windows(2).all(|pair| {
        pair[0].secret.hashed_secret().to_compressed_bytes()
            < pair[1].secret.hashed_secret().to_compressed_bytes()
    }));
    assert!(new_signatures.windows(2).all(|pair| {
        pair[0].blinded_message().to_compressed_bytes()
            < pair[1].blinded_message().to_compressed_bytes()
    }));
    let proofs_sum: u64 = new_proofs
        .iter()
        .try_fold(0_u64, |total, proof| total.checked_add(proof.amount.get()))
        .unwrap_or_else(|| unreachable!("ARRAY_LENGTH_MAX * DENOMINATION_MAX fits in u64"));
    let signatures_sum: u64 = new_signatures
        .iter()
        .try_fold(0_u64, |total, signature| total.checked_add(signature.amount().get()))
        .unwrap_or_else(|| unreachable!("ARRAY_LENGTH_MAX * DENOMINATION_MAX fits in u64"));
    assert_eq!(proofs_sum, staged.input_sum);
    assert_eq!(signatures_sum, staged.output_sum);
    assert_eq!(proofs_sum.checked_sub(resolved.fee), Some(signatures_sum));

    Ok(VerifyAndSignOutcome::Signed(SignedSwap {
        new_proofs,
        new_signatures,
        issued,
        hashed_secrets: staged.hashed_secrets.clone(),
        output_keyset_ids,
    }))
}

async fn swap_commit(
    connection: &mut database::WriteConnection<'_>,
    signed: &SignedSwap,
) -> Result<CommitOutcome, database::Error> {
    let active_ids = database::queries::keysets::find_active_ids_by_keyset_ids(
        connection,
        &signed.output_keyset_ids,
    )
    .await?;
    if active_ids.len() != signed.output_keyset_ids.len() {
        let inactive: Vec<database::queries::keysets::KeysetIdV2> = signed
            .output_keyset_ids
            .iter()
            .copied()
            .filter(|required_id| !active_ids.contains(required_id))
            .collect();
        let inactive = KeysetLookupBatch::try_from_vec(inactive).unwrap_or_else(|_| {
            unreachable!("active_ids is a strict subset of distinct output_keyset_ids")
        });
        return Ok(CommitOutcome::InactiveKeysets(inactive));
    }

    database::queries::proofs::insert_spent(connection, &signed.new_proofs).await?;
    database::queries::blind_signatures::insert_batch(connection, &signed.new_signatures, None)
        .await?;

    Ok(CommitOutcome::Committed)
}

pub async fn swap(
    database: &database::Pool,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    inputs: SwapBatch<ProofInput>,
    outputs: SwapBatch<BlindedMessageInput>,
) -> Result<SwapOutcome, SwapError> {
    let outputs_count = outputs.len();
    let staged = crate::admins::off_the_workers(move || stage_swap(inputs, outputs))
        .await
        .map_err(|cancelled| SwapError::CryptoCancelled(cancelled.0))?
        .map_err(SwapError::HashToCurve)?;
    let staged = match staged {
        StageOutcome::Staged(staged) => std::sync::Arc::new(staged),
        StageOutcome::Refused(outcome) => return Ok(outcome),
    };

    let resolved =
        resolve_keysets(database, mint_keys, &staged).await.map_err(SwapError::Database)?;
    let resolved = match resolved {
        ResolveOutcome::Ready(resolved) => resolved,
        ResolveOutcome::Refused(outcome) => return Ok(outcome),
    };

    let owned_mint_keys = std::sync::Arc::clone(mint_keys);
    let signed = crate::admins::off_the_workers(move || {
        verify_and_sign(&owned_mint_keys, &staged, &resolved)
    })
    .await
    .map_err(|cancelled| SwapError::CryptoCancelled(cancelled.0))??;
    let signed = match signed {
        VerifyAndSignOutcome::Signed(signed) => std::sync::Arc::new(signed),
        VerifyAndSignOutcome::Refused(outcome) => return Ok(outcome),
    };

    let signed_for_commit = std::sync::Arc::clone(&signed);
    let written = database
        .write(async move |connection| swap_commit(connection, &signed_for_commit).await)
        .await;

    match written {
        Ok(CommitOutcome::Committed) => {
            assert_eq!(signed.issued.len(), outputs_count);
            Ok(SwapOutcome::Swapped(signed.issued.clone()))
        },
        Ok(CommitOutcome::InactiveKeysets(inactive)) => {
            mint_keys.evict_active_metadata(&inactive);
            Ok(SwapOutcome::InactiveKeyset)
        },
        Err(error) => match error.unique_violation_constraint() {
            Some(database::queries::proofs::PRIMARY_KEY_CONSTRAINT) => {
                swap_classify_proof_conflict(database, signed.hashed_secrets.clone()).await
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
    hashed_secrets: SwapBatch<cashu::Point>,
) -> Result<SwapOutcome, SwapError> {
    let has_spent = database
        .read(async move |connection| {
            database::queries::proofs::any_spent(connection, &hashed_secrets).await
        })
        .await
        .map_err(SwapError::Database)?;
    if has_spent { Ok(SwapOutcome::AlreadySpent) } else { Ok(SwapOutcome::Pending) }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenState {
    Unspent,
    Pending,
    Spent { witness: Option<database::queries::proofs::ProofWitness> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct CheckedProofState {
    pub hashed_secret: cashu::Point,
    pub state: TokenState,
}

pub async fn check_state(
    database: &database::Pool,
    hashed_secrets: QueryBatch<cashu::Point>,
) -> Result<Vec<CheckedProofState>, database::Error> {
    if hashed_secrets.is_empty() {
        return Ok(Vec::new());
    }

    let requested_count = hashed_secrets.len();
    let mut unique = Vec::with_capacity(requested_count);
    let mut seen = std::collections::HashSet::with_capacity(requested_count);
    for point in hashed_secrets.iter() {
        if seen.insert(point.to_compressed_bytes()) {
            unique.push(*point);
        }
    }
    assert!(unique.len() <= requested_count);
    let unique = QueryBatch::try_from_vec(unique)
        .unwrap_or_else(|_| unreachable!("deduplicated subset stays within ARRAY_LENGTH_MAX"));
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
        .into_vec()
        .into_iter()
        .map(|hashed_secret| match by_point.get(&hashed_secret.to_compressed_bytes()) {
            Some(proof) => match proof.state() {
                database::queries::proofs::ProofState::Pending => {
                    CheckedProofState { hashed_secret, state: TokenState::Pending }
                },
                database::queries::proofs::ProofState::Spent { witness, .. } => CheckedProofState {
                    hashed_secret,
                    state: TokenState::Spent { witness: witness.clone() },
                },
            },
            None => CheckedProofState { hashed_secret, state: TokenState::Unspent },
        })
        .collect();
    assert_eq!(states.len(), requested_count);

    Ok(states)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoredEntry {
    pub blinded_message: cashu::Point,
    pub signature: IssuedSignature,
}

pub async fn restore(
    database: &database::Pool,
    blinded_messages: QueryBatch<cashu::Point>,
) -> Result<Vec<RestoredEntry>, database::Error> {
    if blinded_messages.is_empty() {
        return Ok(Vec::new());
    }

    let requested_count = blinded_messages.len();
    let mut unique = Vec::with_capacity(requested_count);
    let mut seen = std::collections::HashSet::with_capacity(requested_count);
    for blinded_message in blinded_messages.iter() {
        if seen.insert(blinded_message.to_compressed_bytes()) {
            unique.push(*blinded_message);
        }
    }
    assert!(unique.len() <= requested_count);
    let unique = QueryBatch::try_from_vec(unique)
        .unwrap_or_else(|_| unreachable!("deduplicated subset stays within ARRAY_LENGTH_MAX"));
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
    for blinded_message in blinded_messages.into_vec() {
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

    Ok(restored)
}

#[cfg(test)]
mod tests {
    fn mint_keys() -> std::sync::Arc<crate::keysets::MintKeys> {
        std::sync::Arc::new(crate::keysets::MintKeys::new(cashu::testing::seed()).unwrap())
    }

    fn denom(amount: u64) -> database::queries::Denomination {
        database::queries::Denomination::new(amount).unwrap()
    }

    fn swap_batch<T>(items: Vec<T>) -> crate::swap::SwapBatch<T> {
        crate::swap::SwapBatch::try_from_vec(items).unwrap()
    }

    fn query_batch<T>(items: Vec<T>) -> crate::swap::QueryBatch<T> {
        crate::swap::QueryBatch::try_from_vec(items).unwrap()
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
        let amount = denom(amount);
        let derived = keys.active_keyset_for(keyset).unwrap();
        let secret_key = derived.secret_key(amount);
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
        (
            crate::swap::BlindedMessageInput { amount: denom(amount), keyset_id, blinded_message },
            blinding,
        )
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

        let before =
            crate::swap::check_state(&setup.database, query_batch(vec![input_hashed_secret]))
                .await
                .unwrap();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].state, crate::swap::TokenState::Unspent);

        let crate::swap::SwapOutcome::Swapped(signatures) = crate::swap::swap(
            &setup.database,
            &keys,
            swap_batch(vec![input_proof.clone()]),
            swap_batch(vec![first_output, second_output]),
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
            assert_eq!(signature.amount, denom(4));
            assert_eq!(signature.keyset_id, initial.keyset_id());
            let mint_public_key = derived.secret_key(denom(4)).public_key();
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

        let after =
            crate::swap::check_state(&setup.database, query_batch(vec![input_hashed_secret]))
                .await
                .unwrap();
        assert_eq!(
            after[0].state,
            crate::swap::TokenState::Spent {
                witness: Some(
                    database::queries::proofs::ProofWitness::try_from(
                        "{\"signatures\":[\"deadbeef\"]}".to_owned(),
                    )
                    .unwrap(),
                ),
            }
        );

        let (unknown_output, _) = make_output(initial.keyset_id().get(), 4, "never-signed", 14);
        let restored = crate::swap::restore(
            &setup.database,
            query_batch(vec![
                first_output.blinded_message,
                unknown_output.blinded_message,
                second_output.blinded_message,
            ]),
        )
        .await
        .unwrap();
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
            amount: denom(4),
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
                swap_batch(vec![proof_on_inactive.clone()]),
                swap_batch(vec![to_inactive_output]),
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
            swap_batch(vec![proof_on_inactive]),
            swap_batch(vec![to_active_output]),
        )
        .await
        .unwrap() else {
            panic!("expected Swapped from inactive keyset to active keyset");
        };
        let fee_derived = keys.active_keyset_for(&fee_keyset).unwrap();
        let fee_proof = crate::swap::ProofInput {
            amount: denom(4),
            keyset_id: fee_keyset.keyset_id().get(),
            secret: database::queries::proofs::ProofSecret::try_from("migrated-to-fee".to_owned())
                .unwrap(),
            signature: cashu::unblind(
                &migrated_signatures[0].blinded_signature,
                &fee_blinding,
                &fee_derived.secret_key(denom(4)).public_key(),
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
                swap_batch(vec![fee_proof.clone()]),
                swap_batch(vec![unpaid_fee_output]),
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
            swap_batch(vec![fee_proof]),
            swap_batch(vec![after_fee_two, after_fee_one]),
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
            crate::swap::SwapBatch::<crate::swap::ProofInput>::try_from_vec(vec![]),
            Err(database::queries::NonEmptyBatchError::Empty)
        );
        assert_eq!(
            crate::swap::SwapBatch::try_from_vec(vec![proof.clone(); 101]),
            Err(database::queries::NonEmptyBatchError::TooLarge { length: 101, max: 100 })
        );
        assert_eq!(
            crate::swap::SwapBatch::try_from_vec(vec![eight_output; 101]),
            Err(database::queries::NonEmptyBatchError::TooLarge { length: 101, max: 100 })
        );
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![proof.clone(), proof.clone()]),
                swap_batch(vec![eight_output]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::DuplicateInputs
        );
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![proof.clone()]),
                swap_batch(vec![four_left_output, four_left_output]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::DuplicateOutputs
        );

        let mut forged = proof.clone();
        forged.signature = eight_output.blinded_message;
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![forged]),
                swap_batch(vec![eight_output]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::ProofVerificationFailed
        );

        let unknown_id = cashu::KeysetId::from_bytes(&[0x00; cashu::KEYSET_ID_V1_BYTES]).unwrap();
        let (unknown_output, _) = make_output(unknown_id, 8, "unknown-out", 25);
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![proof.clone()]),
                swap_batch(vec![unknown_output]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::UnknownKeyset
        );

        assert!(database::queries::Denomination::new(3).is_err());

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
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![pending_proof]),
                swap_batch(vec![eight_output]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::Pending
        );
        let checked_pending =
            crate::swap::check_state(&setup.database, query_batch(vec![pending_hashed_secret]))
                .await
                .unwrap();
        assert_eq!(checked_pending[0].state, crate::swap::TokenState::Pending);

        assert!(matches!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![proof.clone()]),
                swap_batch(vec![eight_output]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::Swapped(_)
        ));
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![proof]),
                swap_batch(vec![four_left_output, four_right_output]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::AlreadySpent
        );

        let fresh_proof = mint_proof_directly(&keys, &initial, 8, "fresh-for-dup-out", 29);
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![fresh_proof]),
                swap_batch(vec![eight_output]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::AlreadySigned
        );

        assert_eq!(
            crate::swap::QueryBatch::try_from_vec(vec![pending_hashed_secret; 101]),
            Err(database::queries::BatchTooLargeError { length: 101, max: 100 })
        );
        assert_eq!(
            crate::swap::QueryBatch::try_from_vec(vec![eight_output.blinded_message; 101]),
            Err(database::queries::BatchTooLargeError { length: 101, max: 100 })
        );
        assert_eq!(
            database::within(
                database::Budget::of(0),
                crate::swap::check_state(&setup.database, query_batch(Vec::new())),
            )
            .await
            .unwrap(),
            Vec::new()
        );
        assert_eq!(
            database::within(
                database::Budget::of(0),
                crate::swap::restore(&setup.database, query_batch(Vec::new())),
            )
            .await
            .unwrap(),
            Vec::new()
        );
    }

    fn multi_connection_pool(setup: &crate::admin_sessions::tests::Setup) -> database::Pool {
        let clock = std::sync::Arc::clone(&setup.clock);
        database::testing::pool_with_clock(
            setup.test_database.url(),
            std::num::NonZeroU16::new(8).unwrap(),
            database::WaitTimeout::new(std::time::Duration::from_secs(10)).unwrap(),
            std::sync::Arc::new(move || *clock.lock().unwrap()),
        )
        .unwrap()
    }

    async fn wait_until_peer_blocked_on_lock(client: &tokio_postgres::Client) {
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
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for swap commit INSERT to block on unique-index lock"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn commit_unique_violation_race_classifies_spent_pending_and_already_signed() {
        let setup = crate::admin_sessions::tests::setup().await;
        let pool = multi_connection_pool(&setup);
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&pool, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        for (secret, is_spent, expected) in [
            ("race-spent-proof", true, crate::swap::SwapOutcome::AlreadySpent),
            ("race-pending-proof", false, crate::swap::SwapOutcome::Pending),
        ] {
            let proof = mint_proof_directly(&keys, &initial, 8, secret, 150);
            let hashed_secret = cashu::hash_to_curve(secret.as_bytes()).unwrap();
            let (output, _) =
                make_output(initial.keyset_id().get(), 8, &format!("{secret}-out"), 151);

            setup.client.batch_execute("BEGIN").await.unwrap();
            let insert_sql = if is_spent {
                "INSERT INTO proofs (
                   hashed_secret, keyset_id, amount, secret, signature, seen_at, spent_at
                 ) VALUES ($1::bytea, $2, 8, $3::text, $4::bytea, now(), now())"
            } else {
                "INSERT INTO proofs (
                   hashed_secret, keyset_id, amount, secret, signature, seen_at, spent_at
                 ) VALUES ($1::bytea, $2, 8, $3::text, $4::bytea, now(), NULL)"
            };
            setup
                .client
                .execute(
                    insert_sql,
                    &[
                        &hashed_secret.to_compressed_bytes().as_slice(),
                        &*initial.id(),
                        &secret,
                        &proof.signature.to_compressed_bytes().as_slice(),
                    ],
                )
                .await
                .unwrap();

            let task = tokio::spawn({
                let pool = pool.clone();
                let keys = std::sync::Arc::clone(&keys);
                async move {
                    crate::swap::swap(
                        &pool,
                        &keys,
                        swap_batch(vec![proof]),
                        swap_batch(vec![output]),
                    )
                    .await
                }
            });

            wait_until_peer_blocked_on_lock(&setup.client).await;
            setup.client.batch_execute("COMMIT").await.unwrap();

            assert_eq!(task.await.unwrap().unwrap(), expected);
        }

        let proof = mint_proof_directly(&keys, &initial, 8, "race-output-proof", 152);
        let (output, _) = make_output(initial.keyset_id().get(), 8, "race-dup-output", 153);
        let secret_key = keys.active_keyset_for(&initial).unwrap();
        let signed =
            cashu::sign_with_dleq(secret_key.secret_key(denom(8)), &output.blinded_message)
                .unwrap();

        setup.client.batch_execute("BEGIN").await.unwrap();
        setup
            .client
            .execute(
                "INSERT INTO blind_signatures (
                   blinded_message, keyset_id, amount, blinded_signature,
                   dleq_challenge, dleq_response, created_at
                 ) VALUES ($1::bytea, $2, 8, $3::bytea, $4::bytea, $5::bytea, now())",
                &[
                    &output.blinded_message.to_compressed_bytes().as_slice(),
                    &*initial.id(),
                    &signed.blinded_signature.to_compressed_bytes().as_slice(),
                    &signed.dleq.e.to_bytes().as_slice(),
                    &signed.dleq.s.to_bytes().as_slice(),
                ],
            )
            .await
            .unwrap();

        let task = tokio::spawn({
            let pool = pool.clone();
            let keys = std::sync::Arc::clone(&keys);
            async move {
                crate::swap::swap(&pool, &keys, swap_batch(vec![proof]), swap_batch(vec![output]))
                    .await
            }
        });

        wait_until_peer_blocked_on_lock(&setup.client).await;
        setup.client.batch_execute("COMMIT").await.unwrap();

        assert_eq!(task.await.unwrap().unwrap(), crate::swap::SwapOutcome::AlreadySigned);
    }

    #[tokio::test]
    async fn classify_proof_conflict_returns_pending_if_pending_row_was_released() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let proof = mint_proof_directly(&keys, &initial, 8, "released-pending-secret", 30);
        let hashed_secret = database::queries::proofs::HashedProofSecret::new(proof.secret)
            .unwrap()
            .hashed_secret();

        let outcome = crate::swap::swap_classify_proof_conflict(
            &setup.database,
            swap_batch(vec![hashed_secret]),
        )
        .await
        .unwrap();
        assert_eq!(outcome, crate::swap::SwapOutcome::Pending);
    }

    fn serialization_failures_count(
        meters: &opentelemetry_sdk::metrics::SdkMeterProvider,
        metrics: &opentelemetry_sdk::metrics::InMemoryMetricExporter,
    ) -> u64 {
        meters.force_flush().unwrap();
        let exported = metrics.get_finished_metrics().unwrap();
        let Some(last) = exported.last() else {
            return 0;
        };
        last.scope_metrics()
            .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
            .filter(|metric| metric.name() == "db.transaction.serialization_failures")
            .flat_map(|metric| {
                let opentelemetry_sdk::metrics::data::AggregatedMetrics::U64(
                    opentelemetry_sdk::metrics::data::MetricData::Sum(sum),
                ) = metric.data()
                else {
                    panic!("db.transaction.serialization_failures is a u64 sum");
                };
                sum.data_points()
                    .map(opentelemetry_sdk::metrics::data::SumDataPoint::value)
                    .collect::<Vec<_>>()
            })
            .sum()
    }

    #[tokio::test]
    async fn concurrent_double_spend_behind_barrier_succeeds_exactly_once() {
        const RACERS: usize = 8;
        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
        let meters =
            opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
        opentelemetry::global::set_meter_provider(meters.clone());

        let setup = crate::admin_sessions::tests::setup().await;
        let pool = multi_connection_pool(&setup);
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&pool, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let shared_proof = mint_proof_directly(&keys, &initial, 8, "raced-proof", 31);
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(RACERS));
        let mut tasks = tokio::task::JoinSet::new();
        for racer in 0..RACERS {
            let database = pool.clone();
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
                database::within(
                    database::Budget::of(2),
                    crate::swap::swap(
                        &database,
                        &keys,
                        swap_batch(vec![proof]),
                        swap_batch(vec![output]),
                    ),
                )
                .await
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
        assert_eq!(
            serialization_failures_count(&meters, &exporter),
            0,
            "concurrent double-spend must resolve via proofs_pkey without SSI 40001 retries"
        );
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
        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
        let meters =
            opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
        opentelemetry::global::set_meter_provider(meters.clone());

        let setup = crate::admin_sessions::tests::setup().await;
        let pool = multi_connection_pool(&setup);
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&pool, &keys).await.unwrap()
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
            let database = pool.clone();
            let keys = std::sync::Arc::clone(&keys);
            let proof =
                mint_proof_directly(&keys, &initial, 8, &secret, u8::try_from(70 + racer).unwrap());
            let barrier = std::sync::Arc::clone(&barrier);
            tasks.spawn(async move {
                barrier.wait().await;
                database::within(
                    database::Budget::of(1),
                    crate::swap::swap(
                        &database,
                        &keys,
                        swap_batch(vec![proof]),
                        swap_batch(vec![shared_output]),
                    ),
                )
                .await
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
        assert_eq!(
            serialization_failures_count(&meters, &exporter),
            0,
            "concurrent duplicate output must resolve via blind_signatures_pkey without 40001"
        );

        let states = crate::swap::check_state(&setup.database, query_batch(raced_hashed_secrets))
            .await
            .unwrap();
        let spent_count = states
            .iter()
            .filter(|entry| matches!(entry.state, crate::swap::TokenState::Spent { .. }))
            .count();
        let unspent_count =
            states.iter().filter(|entry| entry.state == crate::swap::TokenState::Unspent).count();
        assert_eq!((spent_count, unspent_count), (1, RACERS - 1));
    }

    #[tokio::test]
    async fn reversed_order_overlapping_swaps_never_deadlock() {
        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
        let meters =
            opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
        opentelemetry::global::set_meter_provider(meters.clone());

        let setup = crate::admin_sessions::tests::setup().await;
        let pool = multi_connection_pool(&setup);
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&pool, &keys).await.unwrap()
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
                let database = pool.clone();
                let keys = std::sync::Arc::clone(&keys);
                let barrier = std::sync::Arc::clone(&barrier);
                let inputs = swap_batch(vec![first_proof.clone(), second_proof.clone()]);
                let outputs = swap_batch(vec![first_output]);
                async move {
                    barrier.wait().await;
                    database::within(
                        database::Budget::of(2),
                        crate::swap::swap(&database, &keys, inputs, outputs),
                    )
                    .await
                    .unwrap()
                }
            },
            {
                let database = pool.clone();
                let keys = std::sync::Arc::clone(&keys);
                let barrier = std::sync::Arc::clone(&barrier);
                let inputs = swap_batch(vec![second_proof, first_proof]);
                let outputs = swap_batch(vec![second_output]);
                async move {
                    barrier.wait().await;
                    database::within(
                        database::Budget::of(2),
                        crate::swap::swap(&database, &keys, inputs, outputs),
                    )
                    .await
                    .unwrap()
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
        assert_eq!(
            serialization_failures_count(&meters, &exporter),
            0,
            "overlapping swaps must resolve via proofs_pkey without SSI 40001 retries"
        );
    }

    #[tokio::test]
    async fn parallel_independent_swaps_on_small_table_behind_barrier_all_succeed() {
        const WORKERS: usize = 8;
        let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
        let reader = opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
        let meters =
            opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
        opentelemetry::global::set_meter_provider(meters.clone());

        let setup = crate::admin_sessions::tests::setup().await;
        let pool = multi_connection_pool(&setup);
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&pool, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(WORKERS));
        let mut tasks = tokio::task::JoinSet::new();
        for worker in 0..WORKERS {
            let database = pool.clone();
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
                database::within(
                    database::Budget::of(1),
                    crate::swap::swap(
                        &database,
                        &keys,
                        swap_batch(vec![proof]),
                        swap_batch(vec![output]),
                    ),
                )
                .await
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
        assert_eq!(
            serialization_failures_count(&meters, &exporter),
            0,
            "disjoint concurrent swaps must not trigger SSI 40001 retries"
        );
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
                swap_batch(vec![forged.clone()]),
                swap_batch(outputs.clone()),
            )
            .await
            .unwrap();
            let cold_outcome = crate::swap::swap(
                &setup.database,
                &cold_keys,
                swap_batch(vec![forged.clone()]),
                swap_batch(outputs),
            )
            .await
            .unwrap();
            assert_eq!(warm_outcome, expected);
            assert_eq!(cold_outcome, expected);
        }
    }

    #[tokio::test]
    async fn rejected_pre_commit_swaps_never_derive_output_keys_to_sign() {
        let setup = crate::admin_sessions::tests::setup().await;
        let boot_keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &boot_keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let unknown_v1_id =
            cashu::KeysetId::from_bytes(&[0x00; cashu::KEYSET_ID_V1_BYTES]).unwrap();
        let mut fake_v1_input =
            mint_proof_directly(&boot_keys, &initial, 8, "fake-unknown-v1-in", 51);
        fake_v1_input.keyset_id = unknown_v1_id;
        let (active_out, _) = make_output(initial.keyset_id().get(), 8, "never-signed-out", 52);

        let cold_keys = mint_keys();
        assert!(cold_keys.cached_keyset(initial.keyset_id().get()).is_none());
        let outcome = database::within(
            database::Budget::of(0),
            crate::swap::swap(
                &setup.database,
                &cold_keys,
                swap_batch(vec![fake_v1_input]),
                swap_batch(vec![active_out]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(outcome, crate::swap::SwapOutcome::UnknownKeyset);
        assert!(
            cold_keys.cached_keyset(initial.keyset_id().get()).is_none(),
            "rejected unknown-keyset swap must not derive or sign outputs"
        );

        let mut unknown_v2_bytes = [0xee; cashu::KEYSET_ID_V2_BYTES];
        unknown_v2_bytes[0] = 0x01;
        let unknown_v2_id = cashu::KeysetId::from_bytes(&unknown_v2_bytes).unwrap();
        let mut fake_v2_input =
            mint_proof_directly(&boot_keys, &initial, 8, "fake-unknown-v2-in", 53);
        fake_v2_input.keyset_id = unknown_v2_id;
        let cold_keys_v2 = mint_keys();
        let outcome = database::within(
            database::Budget::of(1),
            crate::swap::swap(
                &setup.database,
                &cold_keys_v2,
                swap_batch(vec![fake_v2_input]),
                swap_batch(vec![active_out]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(outcome, crate::swap::SwapOutcome::UnknownKeyset);
        assert!(
            cold_keys_v2.cached_keyset(initial.keyset_id().get()).is_none(),
            "rejected unknown v2 keyset swap must not derive or sign outputs"
        );

        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator = crate::admin_permissions::tests::other(&setup, "op2@example.com").await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        assert_eq!(
            crate::admin_permissions::grant(
                &setup.database,
                &step_up_keys,
                &first_admin.token,
                password_proof(crate::admin_sessions::tests::NEW),
                crate::admin_permissions::Grant {
                    admin: operator.public_id,
                    permission: crate::admin_permissions::Permission::ROTATE_KEYSET,
                    expiry: database::queries::admin_user_permissions::Expiry::Never,
                },
            )
            .await
            .unwrap(),
            crate::admin_permissions::GrantOutcome::Granted
        );
        let crate::keysets::RotateOutcome::Rotated(next_active) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &boot_keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: initial.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        let mut forged_input = mint_proof_directly(&boot_keys, &initial, 8, "forged-pre-sign", 54);
        let (next_out, _) = make_output(next_active.keyset_id().get(), 8, "forged-out", 55);
        forged_input.signature = next_out.blinded_message;
        let cold_forged_keys = mint_keys();
        assert!(cold_forged_keys.cached_keyset(next_active.keyset_id().get()).is_none());
        let forged_outcome = database::within(
            database::Budget::of(1),
            crate::swap::swap(
                &setup.database,
                &cold_forged_keys,
                swap_batch(vec![forged_input]),
                swap_batch(vec![next_out]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(forged_outcome, crate::swap::SwapOutcome::ProofVerificationFailed);
        assert!(
            cold_forged_keys.cached_keyset(next_active.keyset_id().get()).is_none(),
            "forged proof must not derive output keyset or sign outputs"
        );
    }

    #[tokio::test]
    async fn warm_swap_budgets_and_cross_pod_keyset_rotation_cache_coherence() {
        let setup = crate::admin_sessions::tests::setup().await;
        let leader_keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &leader_keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        let follower_keys = mint_keys();
        assert_eq!(
            crate::keysets::boot(&setup.database, &follower_keys).await.unwrap(),
            crate::keysets::BootOutcome::Verified { count: 1 }
        );

        let proof_one = mint_proof_directly(&leader_keys, &initial, 8, "budget-happy-1", 61);
        let (out_one, _) = make_output(initial.keyset_id().get(), 8, "budget-happy-out-1", 62);
        let happy = database::within(
            database::Budget::of(1),
            crate::swap::swap(
                &setup.database,
                &leader_keys,
                swap_batch(vec![proof_one.clone()]),
                swap_batch(vec![out_one]),
            ),
        )
        .await
        .unwrap();
        assert!(matches!(happy, crate::swap::SwapOutcome::Swapped(sigs) if sigs.len() == 1));

        let proof_two = mint_proof_directly(&leader_keys, &initial, 8, "budget-dup-out-2", 63);
        let already_signed = database::within(
            database::Budget::of(1),
            crate::swap::swap(
                &setup.database,
                &leader_keys,
                swap_batch(vec![proof_two.clone()]),
                swap_batch(vec![out_one]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(already_signed, crate::swap::SwapOutcome::AlreadySigned);

        let (out_two, _) = make_output(initial.keyset_id().get(), 8, "budget-spent-out-2", 64);
        let already_spent = database::within(
            database::Budget::of(2),
            crate::swap::swap(
                &setup.database,
                &leader_keys,
                swap_batch(vec![proof_one.clone()]),
                swap_batch(vec![out_two]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(already_spent, crate::swap::SwapOutcome::AlreadySpent);

        let pending_proof = mint_proof_directly(&leader_keys, &initial, 8, "budget-pending-1", 65);
        let pending_hashed = cashu::hash_to_curve(b"budget-pending-1").unwrap();
        setup
            .client
            .execute(
                "INSERT INTO proofs (
                   hashed_secret, keyset_id, amount, secret, signature, seen_at, spent_at
                 ) VALUES ($1::bytea, $2, 8, 'budget-pending-1', $3::bytea, now(), NULL)",
                &[
                    &pending_hashed.to_compressed_bytes().as_slice(),
                    &*initial.id(),
                    &pending_proof.signature.to_compressed_bytes().as_slice(),
                ],
            )
            .await
            .unwrap();
        let pending_outcome = database::within(
            database::Budget::of(2),
            crate::swap::swap(
                &setup.database,
                &leader_keys,
                swap_batch(vec![pending_proof]),
                swap_batch(vec![out_two]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(pending_outcome, crate::swap::SwapOutcome::Pending);

        let (unbalanced_out, _) =
            make_output(initial.keyset_id().get(), 16, "budget-unbalanced", 66);
        let unbalanced = database::within(
            database::Budget::of(0),
            crate::swap::swap(
                &setup.database,
                &leader_keys,
                swap_batch(vec![proof_two.clone()]),
                swap_batch(vec![unbalanced_out]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(unbalanced, crate::swap::SwapOutcome::Unbalanced);

        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator = crate::admin_permissions::tests::other(&setup, "op-cache@example.com").await;
        let (cipher, indexes) = (seal::testing::cipher(), blind_index::testing::indexes());
        let relying_party = crate::admin_step_up::tests::relying_party();
        let step_up_keys = crate::admin_step_up::Keys {
            hasher: &setup.hasher,
            cipher: &cipher,
            indexes: &indexes,
            relying_party: &relying_party,
        };
        assert_eq!(
            crate::admin_permissions::grant(
                &setup.database,
                &step_up_keys,
                &first_admin.token,
                password_proof(crate::admin_sessions::tests::NEW),
                crate::admin_permissions::Grant {
                    admin: operator.public_id,
                    permission: crate::admin_permissions::Permission::ROTATE_KEYSET,
                    expiry: database::queries::admin_user_permissions::Expiry::Never,
                },
            )
            .await
            .unwrap(),
            crate::admin_permissions::GrantOutcome::Granted
        );
        let crate::keysets::RotateOutcome::Rotated(rotated) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &leader_keys,
            &operator.token,
            password_proof(crate::admin_sessions::tests::NEW),
            crate::keysets::Rotate {
                unit: database::queries::keysets::MintUnit::Sat,
                input_fee_parts_per_thousand:
                    database::queries::keysets::InputFeePartsPerThousand::ZERO,
                expected_active_keyset_id: initial.keyset_id(),
            },
        )
        .await
        .unwrap() else {
            panic!("expected Rotated");
        };

        let leader_inactive = database::within(
            database::Budget::of(0),
            crate::swap::swap(
                &setup.database,
                &leader_keys,
                swap_batch(vec![proof_two.clone()]),
                swap_batch(vec![out_two]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(leader_inactive, crate::swap::SwapOutcome::InactiveKeyset);

        let follower_stale_commit = database::within(
            database::Budget::of(1),
            crate::swap::swap(
                &setup.database,
                &follower_keys,
                swap_batch(vec![proof_two.clone()]),
                swap_batch(vec![out_two]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(follower_stale_commit, crate::swap::SwapOutcome::InactiveKeyset);

        let follower_refreshes_deactivated = database::within(
            database::Budget::of(1),
            crate::swap::swap(
                &setup.database,
                &follower_keys,
                swap_batch(vec![proof_two.clone()]),
                swap_batch(vec![out_two]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(follower_refreshes_deactivated, crate::swap::SwapOutcome::InactiveKeyset);

        let follower_cached_deactivated = database::within(
            database::Budget::of(0),
            crate::swap::swap(
                &setup.database,
                &follower_keys,
                swap_batch(vec![proof_two.clone()]),
                swap_batch(vec![out_two]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(follower_cached_deactivated, crate::swap::SwapOutcome::InactiveKeyset);

        let (out_rotated_one, _) =
            make_output(rotated.keyset_id().get(), 8, "budget-rotated-out-1", 67);
        let follower_cold_new_keyset = database::within(
            database::Budget::of(2),
            crate::swap::swap(
                &setup.database,
                &follower_keys,
                swap_batch(vec![proof_two]),
                swap_batch(vec![out_rotated_one]),
            ),
        )
        .await
        .unwrap();
        assert!(matches!(follower_cold_new_keyset, crate::swap::SwapOutcome::Swapped(_)));

        let proof_three = mint_proof_directly(&leader_keys, &initial, 8, "budget-warm-rotated", 68);
        let (out_rotated_two, _) =
            make_output(rotated.keyset_id().get(), 8, "budget-rotated-out-2", 69);
        let follower_warm_new_keyset = database::within(
            database::Budget::of(1),
            crate::swap::swap(
                &setup.database,
                &follower_keys,
                swap_batch(vec![proof_three]),
                swap_batch(vec![out_rotated_two]),
            ),
        )
        .await
        .unwrap();
        assert!(matches!(follower_warm_new_keyset, crate::swap::SwapOutcome::Swapped(_)));

        let cold_keys = mint_keys();
        let (out_rotated_three, _) =
            make_output(rotated.keyset_id().get(), 8, "budget-cold-spent-out", 70);
        let cold_spent = database::within(
            database::Budget::of(3),
            crate::swap::swap(
                &setup.database,
                &cold_keys,
                swap_batch(vec![proof_one]),
                swap_batch(vec![out_rotated_three]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(cold_spent, crate::swap::SwapOutcome::AlreadySpent);
    }
}
