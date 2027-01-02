use sha2::Digest as _;

const PARALLEL_ITEMS_PER_WORKER: usize = 16;
const PARALLEL_WORKERS_MAX: usize = 4;
const PARALLEL_HELPER_THREADS_MAX: std::num::NonZeroUsize =
    std::num::NonZeroUsize::new(64).unwrap();

pub const CHECK_STATE_BATCH_MAX: usize = database::queries::proofs::CHECK_STATE_BATCH_MAX_USIZE;

const _: () = assert!(PARALLEL_ITEMS_PER_WORKER > 0);
const _: () = assert!(PARALLEL_WORKERS_MAX >= 1);
const _: () = assert!(PARALLEL_HELPER_THREADS_MAX.get() >= PARALLEL_WORKERS_MAX);
const _: () = assert!(crate::keysets::ARRAY_LENGTH_MAX == 100);
const _: () = assert!(crate::keysets::ARRAY_LENGTH_MAX_USIZE == 100);
const _: () = assert!(database::queries::proofs::BATCH_MAX.get() == 100);
const _: () = assert!(database::queries::proofs::BATCH_MAX_USIZE == 100);
const _: () = assert!(database::queries::proofs::CHECK_STATE_BATCH_MAX.get() == 1000);
const _: () = assert!(database::queries::proofs::CHECK_STATE_BATCH_MAX_USIZE == 1000);
const _: () = assert!(CHECK_STATE_BATCH_MAX == 1000);
const _: () = assert!(database::queries::blind_signatures::BATCH_MAX.get() == 100);
const _: () = assert!(database::queries::blind_signatures::BATCH_MAX_USIZE == 100);
const _: () = assert!(crate::keysets::ARRAY_LENGTH_MAX_USIZE <= cashu::INPUT_FEES_MAX);
const _: () = assert!(crate::keysets::ARRAY_LENGTH_MAX_USIZE <= cashu::DLEQ_BATCH_MAX);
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

pub type CheckStateBatch<T> = database::queries::BoundedBatch<T, CHECK_STATE_BATCH_MAX>;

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

impl IssuedSignature {
    #[must_use]
    pub(crate) fn from_stored(
        signature: &database::queries::blind_signatures::StoredBlindSignature,
    ) -> Self {
        Self {
            amount: signature.amount(),
            keyset_id: signature.keyset_id(),
            blinded_signature: signature.blinded_signature(),
            dleq: signature.dleq(),
        }
    }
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
    SpendingConditionFailed(cashu::SpendingConditionError),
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

struct HashedInput {
    amount: database::queries::Denomination,
    keyset_id: cashu::KeysetId,
    secret: database::queries::proofs::HashedProofSecret,
    signature: cashu::Point,
    witness: Option<database::queries::proofs::ProofWitness>,
}

struct StagedInput {
    amount: database::queries::Denomination,
    keyset_id: database::queries::keysets::KeysetIdV2,
    secret: database::queries::proofs::HashedProofSecret,
    signature: cashu::Point,
    witness: Option<database::queries::proofs::ProofWitness>,
}

impl StagedInput {
    fn as_input_to_verify(&self) -> InputToVerify<'_> {
        InputToVerify {
            amount: self.amount,
            keyset_id: self.keyset_id.get(),
            secret: &self.secret,
            signature: self.signature,
            witness: self.witness.as_ref(),
        }
    }
}

#[derive(Clone, Copy)]
struct StagedOutput {
    amount: database::queries::Denomination,
    keyset_id: database::queries::keysets::KeysetIdV2,
    blinded_message: cashu::Point,
}

pub struct StagedSwap {
    inputs: SwapBatch<StagedInput>,
    outputs: SwapBatch<StagedOutput>,
    hashed_secrets: SwapBatch<cashu::Point>,
    distinct_keyset_ids: crate::keysets::KeysetLookupBatch,
    input_sum: u64,
    output_sum: u64,
}

#[must_use]
pub enum StageOutcome {
    Staged(StagedSwap),
    Refused(SwapOutcome),
}

struct ResolvedSwap {
    input_keysets: SwapBatch<crate::keysets::CachedKeyset>,
    output_keyset: database::queries::keysets::ActiveKeyset,
    fee: u64,
}

enum ResolveOutcome {
    Ready(ResolvedSwap),
    InactiveOutputKeyset { input_keysets: SwapBatch<crate::keysets::CachedKeyset> },
    Refused(SwapOutcome),
}

struct SwapCommit {
    request_digest: database::queries::RequestDigest,
    hashed_secrets: SwapBatch<cashu::Point>,
    new_proofs: SwapBatch<database::queries::proofs::NewSpentProof>,
    new_signatures: SwapBatch<database::queries::blind_signatures::NewBlindSignature>,
    output_keyset: database::queries::keysets::ActiveKeyset,
}

struct SignedSwap {
    commit: SwapCommit,
    issued: Vec<IssuedSignature>,
}

enum VerifyAndSignOutcome {
    Signed(SignedSwap),
    Refused(SwapOutcome),
}

enum CommitOutcome {
    Committed,
    ReplayedAfterRotation(Vec<IssuedSignature>),
    InactiveKeyset,
}

pub fn stage(
    inputs: SwapBatch<ProofInput>,
    outputs: SwapBatch<BlindedMessageInput>,
) -> Result<StageOutcome, cashu::HashToCurveError> {
    let hashed_inputs = try_map_swap_batch(inputs, |input| {
        let secret = database::queries::proofs::HashedProofSecret::new(input.secret)?;
        Ok(HashedInput {
            amount: input.amount,
            keyset_id: input.keyset_id,
            secret,
            signature: input.signature,
            witness: input.witness,
        })
    })?;
    let mut staged_inputs = Vec::with_capacity(hashed_inputs.len());
    let mut hashed_secrets = Vec::with_capacity(hashed_inputs.len());
    let mut seen_inputs = std::collections::HashSet::with_capacity(hashed_inputs.len());
    let mut distinct_keyset_ids = Vec::new();
    let mut seen_keyset_ids = std::collections::HashSet::new();
    let mut input_sum: u64 = 0;
    let mut unknown_keyset = false;
    for input in hashed_inputs.into_vec() {
        input_sum = input_sum
            .checked_add(input.amount.get())
            .unwrap_or_else(|| unreachable!("ARRAY_LENGTH_MAX * DENOMINATION_MAX fits in u64"));
        let hashed_secret = input.secret.hashed_secret();
        if !seen_inputs.insert(hashed_secret.to_compressed_bytes()) {
            return Ok(StageOutcome::Refused(SwapOutcome::DuplicateInputs));
        }
        if let Ok(keyset_id) = database::queries::keysets::KeysetIdV2::try_from(input.keyset_id) {
            if seen_keyset_ids.insert(keyset_id) {
                distinct_keyset_ids.push(keyset_id);
            }
            hashed_secrets.push(hashed_secret);
            staged_inputs.push(StagedInput {
                amount: input.amount,
                keyset_id,
                secret: input.secret,
                signature: input.signature,
                witness: input.witness,
            });
        } else {
            unknown_keyset = true;
        }
    }

    let mut staged_outputs = Vec::with_capacity(outputs.len());
    let mut seen_outputs = std::collections::HashSet::with_capacity(outputs.len());
    let mut output_sum: u64 = 0;
    for output in outputs.into_vec() {
        output_sum = output_sum
            .checked_add(output.amount.get())
            .unwrap_or_else(|| unreachable!("ARRAY_LENGTH_MAX * DENOMINATION_MAX fits in u64"));
        if !seen_outputs.insert(output.blinded_message.to_compressed_bytes()) {
            return Ok(StageOutcome::Refused(SwapOutcome::DuplicateOutputs));
        }
        if let Ok(keyset_id) = database::queries::keysets::KeysetIdV2::try_from(output.keyset_id) {
            if seen_keyset_ids.insert(keyset_id) {
                distinct_keyset_ids.push(keyset_id);
            }
            staged_outputs.push(StagedOutput {
                amount: output.amount,
                keyset_id,
                blinded_message: output.blinded_message,
            });
        } else {
            unknown_keyset = true;
        }
    }

    if unknown_keyset {
        return Ok(StageOutcome::Refused(SwapOutcome::UnknownKeyset));
    }

    assert_eq!(staged_inputs.len(), seen_inputs.len());
    assert_eq!(staged_outputs.len(), seen_outputs.len());
    assert_eq!(hashed_secrets.len(), staged_inputs.len());
    assert_eq!(distinct_keyset_ids.len(), seen_keyset_ids.len());
    assert!(input_sum > 0, "every denomination is at least one");
    assert!(output_sum > 0, "every denomination is at least one");

    let inputs = SwapBatch::try_from_vec(staged_inputs)
        .unwrap_or_else(|_| unreachable!("staged_inputs came from SwapBatch"));
    let outputs = SwapBatch::try_from_vec(staged_outputs)
        .unwrap_or_else(|_| unreachable!("staged_outputs came from SwapBatch"));
    let hashed_secrets = SwapBatch::try_from_vec(hashed_secrets)
        .unwrap_or_else(|_| unreachable!("hashed_secrets came from SwapBatch"));
    let distinct_keyset_ids = crate::keysets::KeysetLookupBatch::try_from_vec(distinct_keyset_ids)
        .unwrap_or_else(|_| {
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
    let keysets =
        crate::keysets::resolve_metadata(database, mint_keys, &staged.distinct_keyset_ids).await?;

    let mut input_fees = Vec::with_capacity(staged.inputs.len());
    let mut input_keysets: Vec<crate::keysets::CachedKeyset> =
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

    let mut first_output_keyset: Option<crate::keysets::CachedKeyset> = None;
    let mut active_output_keyset: Option<database::queries::keysets::ActiveKeyset> = None;
    let mut multiple_output_keysets = false;
    for staged_output in staged.outputs.iter() {
        let Some(keyset) = keysets.get(&staged_output.keyset_id).copied() else {
            return Ok(ResolveOutcome::Refused(SwapOutcome::UnknownKeyset));
        };
        if let Some(first) = first_output_keyset {
            if first.unit() != keyset.unit() {
                return Ok(ResolveOutcome::Refused(SwapOutcome::MultipleUnits));
            }
            if first.keyset_id() != keyset.keyset_id() {
                multiple_output_keysets = true;
            }
        } else {
            first_output_keyset = Some(keyset);
        }
        if let crate::keysets::CachedKeyset::Active(active) = keyset {
            if let Some(first_active) = active_output_keyset {
                assert_eq!(
                    first_active.keyset_id(),
                    active.keyset_id(),
                    "at most one active keyset per unit"
                );
            } else {
                active_output_keyset = Some(active);
            }
        }
    }

    let input_keysets = SwapBatch::try_from_vec(input_keysets)
        .unwrap_or_else(|_| unreachable!("input_keysets came from SwapBatch"));
    let first_output_keyset =
        first_output_keyset.unwrap_or_else(|| unreachable!("staged.outputs is non-empty"));
    assert_eq!(input_keysets.len(), staged.inputs.len());

    let input_unit = input_keysets.first().unit();
    if input_unit != first_output_keyset.unit() {
        return Ok(ResolveOutcome::Refused(SwapOutcome::UnitMismatch));
    }

    let fee = cashu::input_fee(&input_fees)
        .unwrap_or_else(|_| unreachable!("inputs bounded by ARRAY_LENGTH_MAX <= INPUT_FEES_MAX"));
    if staged.input_sum.checked_sub(fee) != Some(staged.output_sum) {
        return Ok(ResolveOutcome::Refused(SwapOutcome::Unbalanced));
    }

    if multiple_output_keysets {
        return Ok(ResolveOutcome::Refused(SwapOutcome::InactiveKeyset));
    }
    let Some(output_keyset) = active_output_keyset else {
        return Ok(ResolveOutcome::InactiveOutputKeyset { input_keysets });
    };

    Ok(ResolveOutcome::Ready(ResolvedSwap { input_keysets, output_keyset, fee }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BatchWorkers(std::num::NonZeroUsize);

impl BatchWorkers {
    #[must_use]
    pub(crate) const fn get(self) -> usize {
        self.0.get()
    }
}

pub(crate) struct SignedOutputs {
    pub(crate) new_signatures: SwapBatch<database::queries::blind_signatures::NewBlindSignature>,
    pub(crate) issued: Vec<IssuedSignature>,
}

type SignedOutputChunk =
    (Vec<database::queries::blind_signatures::NewBlindSignature>, Vec<IssuedSignature>);

fn host_parallelism() -> std::num::NonZeroUsize {
    static PARALLELISM: std::sync::LazyLock<std::num::NonZeroUsize> =
        std::sync::LazyLock::new(|| {
            std::thread::available_parallelism().unwrap_or(std::num::NonZeroUsize::MIN)
        });
    *PARALLELISM
}

fn batch_pool_thread_count(parallelism: std::num::NonZeroUsize) -> std::num::NonZeroUsize {
    parallelism.min(PARALLEL_HELPER_THREADS_MAX)
}

fn batch_thread_pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: std::sync::LazyLock<Option<rayon::ThreadPool>> = std::sync::LazyLock::new(|| {
        let num_threads = batch_pool_thread_count(host_parallelism());
        match rayon::ThreadPoolBuilder::new()
            .num_threads(num_threads.get())
            .thread_name(|index| format!("serialmint-crypto-{index}"))
            .build()
        {
            Ok(pool) => Some(pool),
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    num_threads,
                    "failed to initialize batch crypto thread pool; running chunks inline"
                );
                None
            },
        }
    });
    POOL.as_ref()
}

pub(crate) fn batch_worker_count(item_count: usize, available_parallelism: usize) -> BatchWorkers {
    let needed = item_count / PARALLEL_ITEMS_PER_WORKER;
    let count = needed.clamp(1, available_parallelism.clamp(1, PARALLEL_WORKERS_MAX));
    assert!(count >= 1);
    assert!(count <= PARALLEL_WORKERS_MAX);
    let non_zero = std::num::NonZeroUsize::new(count)
        .unwrap_or_else(|| unreachable!("clamped worker count is at least 1"));
    BatchWorkers(non_zero)
}

pub(crate) fn available_batch_workers(item_count: usize) -> BatchWorkers {
    let workers = batch_worker_count(item_count, host_parallelism().get());
    assert!(workers.get() <= PARALLEL_WORKERS_MAX);
    workers
}

pub(crate) type DerivedKeysetCache = std::collections::HashMap<
    database::queries::keysets::KeysetIdV2,
    std::sync::Arc<crate::keysets::DerivedKeyset>,
>;

#[derive(Clone, Copy)]
pub(crate) struct InputToVerify<'a> {
    pub(crate) amount: database::queries::Denomination,
    pub(crate) keyset_id: cashu::KeysetId,
    pub(crate) secret: &'a database::queries::proofs::HashedProofSecret,
    pub(crate) signature: cashu::Point,
    pub(crate) witness: Option<&'a database::queries::proofs::ProofWitness>,
}

pub(crate) fn derive_keysets<'a>(
    mint_keys: &crate::keysets::MintKeys,
    keysets: impl ExactSizeIterator<Item = &'a crate::keysets::CachedKeyset>,
) -> Result<DerivedKeysetCache, crate::keysets::KeysetDerivationError> {
    let keysets_count = keysets.len();
    let mut derived_cache = DerivedKeysetCache::new();
    for keyset in keysets {
        if let std::collections::hash_map::Entry::Vacant(vacant) =
            derived_cache.entry(keyset.keyset_id())
        {
            let derived = mint_keys.cached_keyset_for(keyset)?;
            vacant.insert(derived);
        }
    }
    assert!(!derived_cache.is_empty());
    assert!(derived_cache.len() <= keysets_count);
    Ok(derived_cache)
}

fn verify_bdhke_slice<T>(
    inputs: &[T],
    input_keysets: &[crate::keysets::CachedKeyset],
    derived_cache: &DerivedKeysetCache,
    extract: impl Fn(&T) -> InputToVerify<'_>,
) -> bool {
    assert!(!inputs.is_empty());
    assert!(inputs.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);
    assert_eq!(inputs.len(), input_keysets.len());
    assert!(!derived_cache.is_empty());
    for (staged_input, keyset) in inputs.iter().zip(input_keysets.iter()) {
        let input = extract(staged_input);
        assert_eq!(input.keyset_id, keyset.keyset_id().get());
        let derived = &derived_cache[&keyset.keyset_id()];
        let secret_key = derived.secret_key(input.amount);
        let hashed_secret = input.secret.hashed_secret();
        if cashu::verify_point(
            secret_key,
            cashu::PointSignature { hashed_secret: &hashed_secret, signature: &input.signature },
        )
        .is_err()
        {
            return false;
        }
    }
    true
}

pub(crate) fn build_spending_condition_inputs<'a, T>(
    inputs: &'a SwapBatch<T>,
    extract: impl Fn(&'a T) -> InputToVerify<'a>,
) -> SwapBatch<cashu::SpendingConditionProofInput<'a>> {
    let condition_inputs: Vec<cashu::SpendingConditionProofInput<'a>> = inputs
        .iter()
        .map(|input| {
            let input = extract(input);
            cashu::SpendingConditionProofInput {
                secret: input.secret.secret().as_str(),
                signature: input.signature,
                witness: input.witness.map(database::queries::proofs::ProofWitness::as_str),
            }
        })
        .collect();
    let condition_inputs = SwapBatch::try_from_vec(condition_inputs)
        .unwrap_or_else(|_| unreachable!("condition_inputs came from SwapBatch"));
    assert_eq!(condition_inputs.len(), inputs.len());
    condition_inputs
}

pub(crate) fn prepare_sorted_spent_proofs<T>(
    inputs: &SwapBatch<T>,
    input_keysets: &SwapBatch<crate::keysets::CachedKeyset>,
    expected_sum: u64,
    extract: impl Fn(&T) -> InputToVerify<'_>,
) -> SwapBatch<database::queries::proofs::NewSpentProof> {
    assert_eq!(inputs.len(), input_keysets.len());
    assert!(expected_sum > 0);
    let new_proofs: Vec<database::queries::proofs::NewSpentProof> = inputs
        .iter()
        .zip(input_keysets.iter())
        .map(|(staged_input, keyset)| {
            let input = extract(staged_input);
            assert_eq!(input.keyset_id, keyset.keyset_id().get());
            database::queries::proofs::NewSpentProof {
                secret: input.secret.clone(),
                keyset_row_id: keyset.id(),
                amount: input.amount,
                signature: input.signature,
                witness: input.witness.cloned(),
            }
        })
        .collect();
    let mut new_proofs = SwapBatch::try_from_vec(new_proofs)
        .unwrap_or_else(|_| unreachable!("new_proofs came from SwapBatch"));
    new_proofs.sort_unstable_by_key(|proof| proof.secret.hashed_secret().to_compressed_bytes());
    assert_eq!(new_proofs.len(), inputs.len());
    assert!(new_proofs.windows(2).all(|pair| {
        pair[0].secret.hashed_secret().to_compressed_bytes()
            < pair[1].secret.hashed_secret().to_compressed_bytes()
    }));
    let proofs_sum: u64 = new_proofs
        .iter()
        .try_fold(0_u64, |total, proof| total.checked_add(proof.amount.get()))
        .unwrap_or_else(|| unreachable!("ARRAY_LENGTH_MAX * DENOMINATION_MAX fits in u64"));
    assert_eq!(proofs_sum, expected_sum);
    new_proofs
}

fn run_batch_chunks_inline<C, I: Iterator<Item = C>, R>(
    item_count: usize,
    make_chunks: impl FnOnce(usize) -> I,
    run_chunk: impl Fn(C) -> R,
) -> Vec<R> {
    let results: Vec<R> = make_chunks(item_count).map(run_chunk).collect();
    assert_eq!(results.len(), 1);
    results
}

fn run_bounded_batch_chunks<const MAX: usize, C: Send, I: Iterator<Item = C>, R: Send>(
    item_count: usize,
    workers: BatchWorkers,
    make_chunks: impl FnOnce(usize) -> I,
    run_chunk: impl Fn(C) -> R + Sync,
) -> Vec<R> {
    const {
        assert!(MAX > 0);
        assert!(MAX <= CHECK_STATE_BATCH_MAX);
    }
    assert!(item_count > 0);
    assert!(item_count <= MAX);
    assert!(workers.get() <= PARALLEL_WORKERS_MAX);
    if workers.get() == 1 {
        return run_batch_chunks_inline(item_count, make_chunks, run_chunk);
    }
    let Some(pool) = batch_thread_pool() else {
        return run_batch_chunks_inline(item_count, make_chunks, run_chunk);
    };
    let chunk_size = item_count.div_ceil(workers.get());
    let mut chunks = make_chunks(chunk_size);
    let first_chunk = chunks.next().unwrap_or_else(|| unreachable!("batch is never empty"));
    let helper_chunks: Vec<C> = chunks.collect();
    let helper_chunks_count = helper_chunks.len();
    assert!(helper_chunks_count < workers.get());

    let run_chunk = &run_chunk;
    let mut helper_results: Vec<Option<R>> = helper_chunks.iter().map(|_| None).collect();
    let first_result = pool.in_place_scope(|scope| {
        for (chunk, result) in helper_chunks.into_iter().zip(&mut helper_results) {
            scope.spawn(move |_| *result = Some(run_chunk(chunk)));
        }
        run_chunk(first_chunk)
    });

    let mut results = Vec::with_capacity(workers.get());
    results.push(first_result);
    results.extend(helper_results.into_iter().map(|result| {
        result.unwrap_or_else(|| unreachable!("the scope waits for every helper chunk"))
    }));
    assert_eq!(results.len(), 1 + helper_chunks_count);
    assert!(results.len() <= workers.get());
    results
}

pub(crate) fn run_batch_chunks<C: Send, I: Iterator<Item = C>, R: Send>(
    item_count: usize,
    workers: BatchWorkers,
    make_chunks: impl FnOnce(usize) -> I,
    run_chunk: impl Fn(C) -> R + Sync,
) -> Vec<R> {
    assert!(item_count <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);
    run_bounded_batch_chunks::<{ crate::keysets::ARRAY_LENGTH_MAX_USIZE }, _, _, _>(
        item_count,
        workers,
        make_chunks,
        run_chunk,
    )
}

fn try_map_bounded_batch_with_workers<const MAX: usize, T: Send, U: Send, E: Send>(
    batch: database::queries::BoundedBatch<T, MAX>,
    workers: BatchWorkers,
    map: impl Fn(T) -> Result<U, E> + Sync,
) -> Result<database::queries::BoundedBatch<U, MAX>, E> {
    const {
        assert!(MAX > 0);
        assert!(MAX <= CHECK_STATE_BATCH_MAX);
    }
    let item_count = batch.len();
    assert!(item_count <= MAX);
    if item_count == 0 || workers.get() == 1 {
        let mapped = batch.try_map_into(map)?;
        assert_eq!(mapped.len(), item_count);
        return Ok(mapped);
    }
    let map = &map;
    let chunk_results = run_bounded_batch_chunks::<MAX, _, _, _>(
        item_count,
        workers,
        move |chunk_size| {
            let mut iter = batch.into_vec().into_iter();
            std::iter::from_fn(move || {
                let chunk: Vec<T> = iter.by_ref().take(chunk_size).collect();
                (!chunk.is_empty()).then_some(chunk)
            })
        },
        |chunk| {
            let mut mapped_chunk = Vec::with_capacity(chunk.len());
            for item in chunk {
                mapped_chunk.push(map(item)?);
            }
            Ok(mapped_chunk)
        },
    );
    let mut mapped = Vec::with_capacity(item_count);
    for chunk_result in chunk_results {
        mapped.extend(chunk_result?);
    }
    assert_eq!(mapped.len(), item_count);
    Ok(database::queries::BoundedBatch::try_from_vec(mapped)
        .unwrap_or_else(|_| unreachable!("try_map_bounded_batch preserves BoundedBatch length")))
}

fn try_map_query_batch_with_workers<T: Send, U: Send, E: Send>(
    batch: QueryBatch<T>,
    workers: BatchWorkers,
    map: impl Fn(T) -> Result<U, E> + Sync,
) -> Result<QueryBatch<U>, E> {
    assert!(batch.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);
    try_map_bounded_batch_with_workers(batch, workers, map)
}

pub fn try_map_query_batch<T: Send, U: Send, E: Send>(
    batch: QueryBatch<T>,
    map: impl Fn(T) -> Result<U, E> + Sync,
) -> Result<QueryBatch<U>, E> {
    let item_count = batch.len();
    let workers = available_batch_workers(item_count);
    let mapped = try_map_query_batch_with_workers(batch, workers, map)?;
    assert_eq!(mapped.len(), item_count);
    Ok(mapped)
}

pub fn try_map_check_state_batch<T: Send, U: Send, E: Send>(
    batch: CheckStateBatch<T>,
    map: impl Fn(T) -> Result<U, E> + Sync,
) -> Result<CheckStateBatch<U>, E> {
    let item_count = batch.len();
    let workers = available_batch_workers(item_count);
    let mapped = try_map_bounded_batch_with_workers(batch, workers, map)?;
    assert_eq!(mapped.len(), item_count);
    Ok(mapped)
}

pub fn try_map_swap_batch<T: Send, U: Send, E: Send>(
    batch: SwapBatch<T>,
    map: impl Fn(T) -> Result<U, E> + Sync,
) -> Result<SwapBatch<U>, E> {
    let item_count = batch.len();
    let query_batch = QueryBatch::try_from_vec(batch.into_vec())
        .unwrap_or_else(|_| unreachable!("SwapBatch length fits in QueryBatch"));
    let mapped = try_map_query_batch(query_batch, map)?;
    assert_eq!(mapped.len(), item_count);
    Ok(SwapBatch::try_from_vec(mapped.into_vec())
        .unwrap_or_else(|_| unreachable!("try_map_query_batch preserves SwapBatch length")))
}

fn run_chunks<A: Sync, B: Sync, R: Send>(
    left: &SwapBatch<A>,
    right: &SwapBatch<B>,
    workers: BatchWorkers,
    run_chunk: impl Fn(&[A], &[B]) -> R + Sync,
) -> Vec<R> {
    assert_eq!(left.len(), right.len());
    run_batch_chunks(
        left.len(),
        workers,
        |chunk_size| left.chunks(chunk_size).zip(right.chunks(chunk_size)),
        |(left_chunk, right_chunk)| run_chunk(left_chunk, right_chunk),
    )
}

pub(crate) fn verify_inputs<T: Sync>(
    inputs: &SwapBatch<T>,
    input_keysets: &SwapBatch<crate::keysets::CachedKeyset>,
    derived_cache: &DerivedKeysetCache,
    workers: BatchWorkers,
    extract: impl Fn(&T) -> InputToVerify<'_> + Sync,
) -> bool {
    run_chunks(inputs, input_keysets, workers, |inputs_chunk, keysets_chunk| {
        verify_bdhke_slice(inputs_chunk, keysets_chunk, derived_cache, &extract)
    })
    .into_iter()
    .all(std::convert::identity)
}

pub(crate) struct OutputToSign {
    pub(crate) amount: database::queries::Denomination,
    pub(crate) keyset_id: cashu::KeysetId,
    pub(crate) blinded_message: cashu::Point,
}

fn sign_keyset_output_chunk<T>(
    outputs: &[T],
    output_keyset: &database::queries::keysets::ActiveKeyset,
    output_derived: &crate::keysets::DerivedKeyset,
    extract: &(impl Fn(&T) -> OutputToSign + Sync),
) -> Result<SignedOutputChunk, cashu::DleqError> {
    assert!(!outputs.is_empty());
    assert!(outputs.len() <= crate::keysets::ARRAY_LENGTH_MAX_USIZE);
    let mut extracted = Vec::with_capacity(outputs.len());
    let mut batch_inputs = Vec::with_capacity(outputs.len());
    for output in outputs {
        let item = extract(output);
        assert_eq!(item.keyset_id, output_keyset.keyset_id().get());
        batch_inputs.push((output_derived.keypair(item.amount), item.blinded_message));
        extracted.push(item);
    }
    assert_eq!(extracted.len(), outputs.len());
    assert_eq!(batch_inputs.len(), outputs.len());
    let signed_batch = cashu::sign_with_dleq_batch(&batch_inputs)?;
    assert_eq!(signed_batch.len(), outputs.len());
    let mut new_signatures = Vec::with_capacity(outputs.len());
    let mut issued = Vec::with_capacity(outputs.len());
    for (OutputToSign { amount, blinded_message, .. }, signed) in
        extracted.into_iter().zip(signed_batch)
    {
        new_signatures.push(database::queries::blind_signatures::NewBlindSignature::new(
            output_keyset,
            blinded_message,
            amount,
            signed,
        ));
        issued.push(IssuedSignature {
            amount,
            keyset_id: output_keyset.keyset_id(),
            blinded_signature: signed.blinded_signature,
            dleq: signed.dleq,
        });
    }
    assert_eq!(new_signatures.len(), outputs.len());
    assert_eq!(issued.len(), outputs.len());
    Ok((new_signatures, issued))
}

fn collect_signed_chunks(
    expected_len: usize,
    chunk_results: Vec<Result<SignedOutputChunk, cashu::DleqError>>,
) -> Result<SignedOutputs, cashu::DleqError> {
    let mut new_signatures = Vec::with_capacity(expected_len);
    let mut issued = Vec::with_capacity(expected_len);
    for chunk in chunk_results {
        let (chunk_signatures, chunk_issued) = chunk?;
        new_signatures.extend(chunk_signatures);
        issued.extend(chunk_issued);
    }
    assert_eq!(new_signatures.len(), expected_len);
    assert_eq!(issued.len(), expected_len);
    let new_signatures = SwapBatch::try_from_vec(new_signatures)
        .unwrap_or_else(|_| unreachable!("new_signatures came from SwapBatch"));
    Ok(SignedOutputs { new_signatures, issued })
}

pub(crate) fn sign_outputs_for_keyset<T: Sync>(
    outputs: &SwapBatch<T>,
    output_keyset: &database::queries::keysets::ActiveKeyset,
    output_derived: &crate::keysets::DerivedKeyset,
    workers: BatchWorkers,
    extract: impl Fn(&T) -> OutputToSign + Sync,
) -> Result<SignedOutputs, cashu::DleqError> {
    let chunk_results = run_batch_chunks(
        outputs.len(),
        workers,
        |chunk_size| outputs.chunks(chunk_size),
        |outputs_chunk| {
            sign_keyset_output_chunk(outputs_chunk, output_keyset, output_derived, &extract)
        },
    );
    collect_signed_chunks(outputs.len(), chunk_results)
}

pub(crate) fn sort_and_verify_blind_signatures(
    signatures: &mut SwapBatch<database::queries::blind_signatures::NewBlindSignature>,
    expected_len: usize,
) {
    signatures.sort_unstable_by_key(|signature| signature.blinded_message().to_compressed_bytes());
    assert_eq!(signatures.len(), expected_len);
    assert!(signatures.windows(2).all(|pair| {
        pair[0].blinded_message().to_compressed_bytes()
            < pair[1].blinded_message().to_compressed_bytes()
    }));
}

pub(crate) fn sort_and_verify_signed_outputs(
    signed: SignedOutputs,
    expected_len: usize,
    expected_sum: u64,
) -> SignedOutputs {
    let SignedOutputs { mut new_signatures, issued } = signed;
    sort_and_verify_blind_signatures(&mut new_signatures, expected_len);
    assert_eq!(issued.len(), expected_len);
    let signatures_sum: u64 = new_signatures
        .iter()
        .try_fold(0_u64, |total, signature| total.checked_add(signature.amount().get()))
        .unwrap_or_else(|| unreachable!("ARRAY_LENGTH_MAX * DENOMINATION_MAX fits in u64"));
    assert_eq!(signatures_sum, expected_sum);
    SignedOutputs { new_signatures, issued }
}

fn verify_spending_conditions_for_swap(
    staged: &StagedSwap,
    now_unix: i64,
) -> Result<(), cashu::SpendingConditionError> {
    let inputs = build_spending_condition_inputs(&staged.inputs, StagedInput::as_input_to_verify);
    let outputs: Vec<cashu::SpendingConditionOutputInput> = staged
        .outputs
        .iter()
        .map(|output| cashu::SpendingConditionOutputInput {
            amount: output.amount.get(),
            blinded_message: output.blinded_message,
        })
        .collect();
    cashu::verify_spending_conditions(
        &inputs,
        cashu::SpendingConditionOperation::Swap { outputs: &outputs },
        now_unix,
    )
}

fn verify_and_sign(
    mint_keys: &crate::keysets::MintKeys,
    staged: &StagedSwap,
    resolved: &ResolvedSwap,
    request_digest: database::queries::RequestDigest,
    now_unix: i64,
) -> Result<VerifyAndSignOutcome, SwapError> {
    assert_eq!(resolved.input_keysets.len(), staged.inputs.len());

    let derived_cache =
        derive_keysets(mint_keys, resolved.input_keysets.iter()).map_err(SwapError::Derivation)?;

    let verify_workers = available_batch_workers(staged.inputs.len());
    if !verify_inputs(
        &staged.inputs,
        &resolved.input_keysets,
        &derived_cache,
        verify_workers,
        StagedInput::as_input_to_verify,
    ) {
        return Ok(VerifyAndSignOutcome::Refused(SwapOutcome::ProofVerificationFailed));
    }

    if let Err(error) = verify_spending_conditions_for_swap(staged, now_unix) {
        return Ok(VerifyAndSignOutcome::Refused(SwapOutcome::SpendingConditionFailed(error)));
    }

    let output_keyset = resolved.output_keyset;
    let output_derived = match derived_cache.get(&output_keyset.keyset_id()) {
        Some(derived) => std::sync::Arc::clone(derived),
        None => mint_keys.active_keyset_for(&output_keyset).map_err(SwapError::Derivation)?,
    };

    let sign_workers = available_batch_workers(staged.outputs.len());
    let signed = sign_outputs_for_keyset(
        &staged.outputs,
        &output_keyset,
        &output_derived,
        sign_workers,
        |output| OutputToSign {
            amount: output.amount,
            keyset_id: output.keyset_id.get(),
            blinded_message: output.blinded_message,
        },
    )
    .map_err(SwapError::Dleq)?;

    let new_proofs = prepare_sorted_spent_proofs(
        &staged.inputs,
        &resolved.input_keysets,
        staged.input_sum,
        StagedInput::as_input_to_verify,
    );
    let SignedOutputs { new_signatures, issued } =
        sort_and_verify_signed_outputs(signed, staged.outputs.len(), staged.output_sum);
    assert_eq!(staged.input_sum.checked_sub(resolved.fee), Some(staged.output_sum));

    Ok(VerifyAndSignOutcome::Signed(SignedSwap {
        commit: SwapCommit {
            request_digest,
            hashed_secrets: staged.hashed_secrets.clone(),
            new_proofs,
            new_signatures,
            output_keyset,
        },
        issued,
    }))
}

async fn swap_commit(
    connection: &mut database::WriteConnection<'_>,
    commit: &SwapCommit,
    staged: &StagedSwap,
    input_keysets: &[crate::keysets::CachedKeyset],
) -> Result<CommitOutcome, database::Error> {
    if !database::queries::keysets::is_active(connection, commit.output_keyset.id()).await? {
        if let Some(replayed) =
            try_swap_replay_on_connection(connection, commit.request_digest, staged, input_keysets)
                .await?
        {
            return Ok(CommitOutcome::ReplayedAfterRotation(replayed));
        }
        return Ok(CommitOutcome::InactiveKeyset);
    }

    database::queries::proofs::insert_spent(
        connection,
        &commit.new_proofs,
        Some(commit.request_digest),
    )
    .await?;
    database::queries::proofs::bump_state_versions(connection, &commit.hashed_secrets).await?;
    database::queries::blind_signatures::insert_batch(
        connection,
        &commit.new_signatures,
        database::queries::blind_signatures::SignatureQuote::Swap,
        Some(commit.request_digest),
    )
    .await?;
    crate::watch::changed_many::<ProofStateWatch>(connection, &commit.hashed_secrets).await?;

    Ok(CommitOutcome::Committed)
}

#[cfg(test)]
pub(crate) async fn swap(
    database: &database::Pool,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    inputs: SwapBatch<ProofInput>,
    outputs: SwapBatch<BlindedMessageInput>,
) -> Result<SwapOutcome, SwapError> {
    let outputs_count = outputs.len();
    let staged = crate::admins::off_the_workers(move || stage(inputs, outputs))
        .await
        .map_err(|cancelled| SwapError::CryptoCancelled(cancelled.0))?
        .map_err(SwapError::HashToCurve)?;
    let outcome = match staged {
        StageOutcome::Staged(staged) => swap_staged(database, mint_keys, staged).await?,
        StageOutcome::Refused(outcome) => outcome,
    };
    if let SwapOutcome::Swapped(ref signatures) = outcome {
        assert_eq!(signatures.len(), outputs_count);
    }
    Ok(outcome)
}

pub async fn swap_staged(
    database: &database::Pool,
    mint_keys: &std::sync::Arc<crate::keysets::MintKeys>,
    staged: StagedSwap,
) -> Result<SwapOutcome, SwapError> {
    let outputs_count = staged.outputs.len();
    let request_digest = swap_request_digest(&staged.inputs, &staged.outputs);
    let now_unix = database.now().get().unix_timestamp();
    let staged = std::sync::Arc::new(staged);

    let resolved =
        resolve_keysets(database, mint_keys, &staged).await.map_err(SwapError::Database)?;
    let resolved = match resolved {
        ResolveOutcome::Ready(resolved) => resolved,
        ResolveOutcome::InactiveOutputKeyset { input_keysets } => {
            let staged_for_replay = std::sync::Arc::clone(&staged);
            let replayed = database
                .read(async move |connection| {
                    try_swap_replay_on_connection(
                        connection,
                        request_digest,
                        &staged_for_replay,
                        &input_keysets,
                    )
                    .await
                })
                .await
                .map_err(SwapError::Database)?;
            let Some(replayed) = replayed else {
                return Ok(SwapOutcome::InactiveKeyset);
            };
            let staged_for_conditions = std::sync::Arc::clone(&staged);
            let conditions = crate::admins::off_the_workers(move || {
                verify_spending_conditions_for_swap(&staged_for_conditions, now_unix)
            })
            .await
            .map_err(|cancelled| SwapError::CryptoCancelled(cancelled.0))?;
            if let Err(error) = conditions {
                return Ok(SwapOutcome::SpendingConditionFailed(error));
            }
            return Ok(SwapOutcome::Swapped(replayed));
        },
        ResolveOutcome::Refused(outcome) => return Ok(outcome),
    };

    let resolved = std::sync::Arc::new(resolved);
    let owned_mint_keys = std::sync::Arc::clone(mint_keys);
    let staged_for_sign = std::sync::Arc::clone(&staged);
    let resolved_for_sign = std::sync::Arc::clone(&resolved);
    let signed = crate::admins::off_the_workers(move || {
        verify_and_sign(
            &owned_mint_keys,
            &staged_for_sign,
            &resolved_for_sign,
            request_digest,
            now_unix,
        )
    })
    .await
    .map_err(|cancelled| SwapError::CryptoCancelled(cancelled.0))??;
    let SignedSwap { commit, issued } = match signed {
        VerifyAndSignOutcome::Signed(signed) => signed,
        VerifyAndSignOutcome::Refused(outcome) => return Ok(outcome),
    };

    let output_keyset_id = commit.output_keyset.keyset_id();
    let staged_for_commit = std::sync::Arc::clone(&staged);
    let resolved_for_commit = std::sync::Arc::clone(&resolved);
    let written = database
        .write(async move |connection| {
            swap_commit(connection, &commit, &staged_for_commit, &resolved_for_commit.input_keysets)
                .await
        })
        .await;

    match written {
        Ok(CommitOutcome::Committed) => {
            assert_eq!(issued.len(), outputs_count);
            Ok(SwapOutcome::Swapped(issued))
        },
        Ok(CommitOutcome::ReplayedAfterRotation(replayed)) => {
            mint_keys.mark_inactive_metadata(output_keyset_id);
            Ok(SwapOutcome::Swapped(replayed))
        },
        Ok(CommitOutcome::InactiveKeyset) => {
            mint_keys.mark_inactive_metadata(output_keyset_id);
            Ok(SwapOutcome::InactiveKeyset)
        },
        Err(error) => match error.unique_violation_constraint() {
            Some(database::queries::proofs::PRIMARY_KEY_CONSTRAINT) => {
                swap_classify_conflict(database, request_digest, staged, resolved, false).await
            },
            Some(database::queries::blind_signatures::BLINDED_MESSAGES_PRIMARY_KEY_CONSTRAINT) => {
                swap_classify_conflict(database, request_digest, staged, resolved, true).await
            },
            _ => Err(SwapError::Database(error)),
        },
    }
}

async fn swap_classify_conflict(
    database: &database::Pool,
    request_digest: database::queries::RequestDigest,
    staged: std::sync::Arc<StagedSwap>,
    resolved: std::sync::Arc<ResolvedSwap>,
    output_conflict: bool,
) -> Result<SwapOutcome, SwapError> {
    let proof_query = QueryBatch::try_from_vec(staged.hashed_secrets.to_vec())
        .unwrap_or_else(|_| unreachable!("staged.hashed_secrets came from SwapBatch"));
    let blinded_query = QueryBatch::try_from_vec(
        staged.outputs.iter().map(|output| output.blinded_message).collect(),
    )
    .unwrap_or_else(|_| unreachable!("staged.outputs came from SwapBatch"));
    let (existing_proofs, existing_signatures) = database
        .read(async move |connection| {
            let existing_proofs =
                database::queries::proofs::find_by_hashed_secrets(connection, &proof_query).await?;
            let existing_signatures =
                database::queries::blind_signatures::find_by_blinded_messages(
                    connection,
                    &blinded_query,
                )
                .await?;
            Ok((existing_proofs, existing_signatures))
        })
        .await
        .map_err(SwapError::Database)?;
    if let Some(replayed) = match_swap_replay(
        request_digest,
        &staged,
        &resolved.input_keysets,
        &existing_proofs,
        &existing_signatures,
    ) {
        return Ok(SwapOutcome::Swapped(replayed));
    }
    if output_conflict {
        if !existing_signatures.is_empty() {
            return Ok(SwapOutcome::AlreadySigned);
        }
        return Ok(SwapOutcome::OutputsPending);
    }
    if existing_proofs
        .iter()
        .any(|proof| matches!(proof.state(), database::queries::proofs::ProofState::Spent { .. }))
    {
        return Ok(SwapOutcome::AlreadySpent);
    }
    Ok(SwapOutcome::Pending)
}

async fn try_swap_replay_on_connection(
    connection: &mut database::ReadConnection<'_>,
    request_digest: database::queries::RequestDigest,
    staged: &StagedSwap,
    input_keysets: &[crate::keysets::CachedKeyset],
) -> Result<Option<Vec<IssuedSignature>>, database::Error> {
    let proof_query = QueryBatch::try_from_vec(staged.hashed_secrets.to_vec())
        .unwrap_or_else(|_| unreachable!("staged.hashed_secrets came from SwapBatch"));
    let blinded_query = QueryBatch::try_from_vec(
        staged.outputs.iter().map(|output| output.blinded_message).collect(),
    )
    .unwrap_or_else(|_| unreachable!("staged.outputs came from SwapBatch"));
    let existing_proofs =
        database::queries::proofs::find_by_hashed_secrets(connection, &proof_query).await?;
    let existing_signatures =
        database::queries::blind_signatures::find_by_blinded_messages(connection, &blinded_query)
            .await?;
    Ok(match_swap_replay(
        request_digest,
        staged,
        input_keysets,
        &existing_proofs,
        &existing_signatures,
    ))
}

pub(crate) struct DigestOutput {
    pub(crate) keyset_id: cashu::KeysetId,
    pub(crate) amount: u64,
    pub(crate) blinded_message: cashu::Point,
}

pub(crate) struct Nut19DigestHasher {
    hasher: sha2::Sha256,
}

impl Nut19DigestHasher {
    pub(crate) fn new(domain: &[u8]) -> Self {
        let mut hasher = sha2::Sha256::new();
        hasher.update(domain);
        Self { hasher }
    }

    pub(crate) fn update_quote_digest(
        &mut self,
        quote_digest: database::queries::mint_quotes::QuoteDigest,
    ) {
        self.hasher.update(quote_digest.to_hex().as_bytes());
    }

    fn update_length(&mut self, length: usize) {
        let length = u32::try_from(length)
            .unwrap_or_else(|_| unreachable!("NUT-19 framed length fits in u32"));
        self.hasher.update(length.to_be_bytes());
    }

    fn update_keyset_id(&mut self, keyset_id: cashu::KeysetId) {
        let keyset_bytes = keyset_id.as_bytes();
        self.update_length(keyset_bytes.len());
        self.hasher.update(keyset_bytes);
    }

    fn update_amount(&mut self, amount: u64) {
        self.hasher.update(amount.to_be_bytes());
    }

    fn update_point(&mut self, point: cashu::Point) {
        self.hasher.update(point.to_compressed_bytes());
    }

    pub(crate) fn update_inputs<'a, T: 'a>(
        &mut self,
        inputs: &'a [T],
        extract: impl Fn(&'a T) -> InputToVerify<'a>,
    ) {
        self.update_length(inputs.len());
        for item in inputs {
            let input = extract(item);
            self.update_keyset_id(input.keyset_id);
            self.update_amount(input.amount.get());
            self.update_point(input.secret.hashed_secret());
            self.update_point(input.signature);
        }
    }

    pub(crate) fn update_keyset_amount_outputs<T>(
        &mut self,
        outputs: &[T],
        extract: impl Fn(&T) -> DigestOutput,
    ) {
        self.update_length(outputs.len());
        for item in outputs {
            let output = extract(item);
            self.update_keyset_id(output.keyset_id);
            self.update_amount(output.amount);
            self.update_point(output.blinded_message);
        }
    }

    pub(crate) fn update_amount_keyset_outputs<T>(
        &mut self,
        outputs: &[T],
        extract: impl Fn(&T) -> DigestOutput,
    ) {
        self.update_length(outputs.len());
        for item in outputs {
            let output = extract(item);
            self.update_amount(output.amount);
            self.update_keyset_id(output.keyset_id);
            self.update_point(output.blinded_message);
        }
    }

    pub(crate) fn finish(self) -> database::queries::RequestDigest {
        database::queries::RequestDigest::new(self.hasher.finalize().into())
    }
}

fn swap_request_digest(
    inputs: &SwapBatch<StagedInput>,
    outputs: &SwapBatch<StagedOutput>,
) -> database::queries::RequestDigest {
    let mut hasher = Nut19DigestHasher::new(b"cashu-mint:nut19:swap:v1");
    hasher.update_inputs(inputs, StagedInput::as_input_to_verify);
    hasher.update_keyset_amount_outputs(outputs, |output| DigestOutput {
        keyset_id: output.keyset_id.get(),
        amount: output.amount.get(),
        blinded_message: output.blinded_message,
    });
    hasher.finish()
}

fn match_swap_replay(
    request_digest: database::queries::RequestDigest,
    staged: &StagedSwap,
    input_keysets: &[crate::keysets::CachedKeyset],
    existing_proofs: &[database::queries::proofs::StoredProof],
    existing_signatures: &[database::queries::blind_signatures::StoredBlindSignature],
) -> Option<Vec<IssuedSignature>> {
    let proofs_by_secret: std::collections::HashMap<
        [u8; cashu::POINT_COMPRESSED_BYTES],
        &database::queries::proofs::StoredProof,
    > = existing_proofs
        .iter()
        .map(|proof| (proof.hashed_secret().to_compressed_bytes(), proof))
        .collect();
    for (input, keyset) in staged.inputs.iter().zip(input_keysets) {
        let stored = proofs_by_secret.get(&input.secret.hashed_secret().to_compressed_bytes())?;
        let database::queries::proofs::ProofState::Spent { .. } = stored.state() else {
            return None;
        };
        if stored.request_digest() != Some(request_digest) {
            return None;
        }
        assert!(stored.melt_quote_id().is_none());
        assert_eq!(stored.keyset_row_id(), keyset.id());
        assert_eq!(stored.amount(), input.amount);
        assert_eq!(stored.signature(), input.signature);
    }

    let signatures_by_blinded: std::collections::HashMap<
        [u8; cashu::POINT_COMPRESSED_BYTES],
        &database::queries::blind_signatures::StoredBlindSignature,
    > = existing_signatures
        .iter()
        .map(|signature| (signature.blinded_message().to_compressed_bytes(), signature))
        .collect();
    let mut replayed = Vec::with_capacity(staged.outputs.len());
    for output in staged.outputs.iter() {
        let stored = signatures_by_blinded.get(&output.blinded_message.to_compressed_bytes())?;
        if stored.request_digest() != Some(request_digest) {
            return None;
        }
        assert!(stored.mint_quote_id().is_none());
        assert!(stored.melt_quote_id().is_none());
        assert_eq!(stored.keyset_id(), output.keyset_id);
        assert_eq!(stored.amount(), output.amount);
        replayed.push(IssuedSignature::from_stored(stored));
    }
    Some(replayed)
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

pub struct ProofStateWatch;

impl crate::watch::Watch for ProofStateWatch {
    const TOPIC: crate::watch::Topic = crate::watch::Topic::new("proof-state");

    type Key = cashu::Point;

    type Value = CheckedProofState;

    fn format_key(key: &Self::Key) -> String {
        key.to_hex()
    }

    async fn read(
        connection: &mut database::ReadConnection<'_>,
        keys: &[Self::Key],
    ) -> Result<crate::watch::Values<Self>, database::Error> {
        assert!(keys.len() <= crate::watch::READ_KEYS_MAX, "{} proof keys", keys.len());
        let batch = QueryBatch::try_from_vec(keys.to_vec())
            .unwrap_or_else(|_| unreachable!("READ_KEYS_MAX <= ARRAY_LENGTH_MAX_USIZE"));
        let found =
            database::queries::proofs::find_states_by_hashed_secrets(connection, &batch).await?;
        let versions = database::queries::proofs::find_state_versions(connection, keys).await?;
        let by_point: std::collections::HashMap<
            cashu::Point,
            database::queries::proofs::StoredProofState,
        > = found.into_iter().map(|proof| (proof.hashed_secret(), proof)).collect();
        let version_by_point: std::collections::HashMap<cashu::Point, u64> =
            versions.into_iter().collect();
        let mut results = Vec::with_capacity(keys.len());
        for &hashed_secret in keys {
            let (fallback_version, state) = match by_point.get(&hashed_secret) {
                Some(proof) => match proof.state() {
                    database::queries::proofs::ProofState::Pending => (1_u64, TokenState::Pending),
                    database::queries::proofs::ProofState::Spent { witness, .. } => {
                        (2_u64, TokenState::Spent { witness: witness.clone() })
                    },
                },
                None => (0_u64, TokenState::Unspent),
            };
            let version = version_by_point.get(&hashed_secret).copied().unwrap_or(fallback_version);
            results.push((
                hashed_secret,
                crate::watch::Versioned {
                    version: crate::watch::Version::new(version),
                    value: CheckedProofState { hashed_secret, state },
                },
            ));
        }
        Ok(results)
    }

    fn is_last(value: &Self::Value) -> bool {
        matches!(value.state, TokenState::Spent { .. })
    }
}

pub async fn watch_proof_states(
    database: &database::Pool,
    hub: &crate::watch::Hub<ProofStateWatch>,
    hashed_secrets: crate::watch::KeyBatch<cashu::Point>,
) -> Result<crate::watch::OpenedMany<ProofStateWatch>, database::Error> {
    hub.open_many_subscriber(database, hashed_secrets).await
}

async fn read_rows_by_point<const MAX: usize, Row, Query, Key>(
    database: &database::Pool,
    points: &database::queries::BoundedBatch<cashu::Point, MAX>,
    query: Query,
    key: Key,
) -> Result<std::collections::HashMap<cashu::Point, Row>, database::Error>
where
    Query: AsyncFn(
        &mut database::ReadConnection<'_>,
        &database::queries::BoundedBatch<cashu::Point, MAX>,
    ) -> Result<Vec<Row>, database::Error>,
    Key: Fn(&Row) -> cashu::Point,
{
    const {
        assert!(MAX > 0);
        assert!(MAX <= CHECK_STATE_BATCH_MAX);
    }
    assert!(points.len() <= MAX);
    if points.is_empty() {
        return Ok(std::collections::HashMap::new());
    }

    let requested_count = points.len();
    let mut unique = Vec::with_capacity(requested_count);
    let mut requested = std::collections::HashSet::with_capacity(requested_count);
    for &point in points.iter() {
        if requested.insert(point) {
            unique.push(point);
        }
    }
    assert!(unique.len() <= requested_count);
    let unique = database::queries::BoundedBatch::<cashu::Point, MAX>::try_from_vec(unique)
        .unwrap_or_else(|_| unreachable!("deduplicated subset stays within batch bound"));
    let unique_count = unique.len();

    let found = database.read(async move |connection| query(connection, &unique).await).await?;
    assert!(found.len() <= unique_count);

    let mut by_point = std::collections::HashMap::with_capacity(found.len());
    for row in found {
        let point = key(&row);
        assert!(requested.contains(&point), "a row answers a point nobody requested");
        assert!(by_point.insert(point, row).is_none(), "two rows answer one point");
    }
    Ok(by_point)
}

pub async fn check_state(
    database: &database::Pool,
    hashed_secrets: CheckStateBatch<cashu::Point>,
) -> Result<Vec<CheckedProofState>, database::Error> {
    let requested_count = hashed_secrets.len();
    let by_point = read_rows_by_point(
        database,
        &hashed_secrets,
        database::queries::proofs::find_states_by_hashed_secrets,
        database::queries::proofs::StoredProofState::hashed_secret,
    )
    .await?;

    let states: Vec<CheckedProofState> = hashed_secrets
        .into_vec()
        .into_iter()
        .map(|hashed_secret| match by_point.get(&hashed_secret) {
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
    let requested_count = blinded_messages.len();
    let by_point = read_rows_by_point(
        database,
        &blinded_messages,
        database::queries::blind_signatures::find_by_blinded_messages,
        database::queries::blind_signatures::StoredBlindSignature::blinded_message,
    )
    .await?;

    let mut restored = Vec::with_capacity(requested_count);
    for blinded_message in blinded_messages.into_vec() {
        if let Some(stored) = by_point.get(&blinded_message) {
            assert_eq!(stored.blinded_message(), blinded_message);
            restored.push(RestoredEntry {
                blinded_message: stored.blinded_message(),
                signature: IssuedSignature::from_stored(stored),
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

    fn check_state_batch<T>(items: Vec<T>) -> crate::swap::CheckStateBatch<T> {
        crate::swap::CheckStateBatch::try_from_vec(items).unwrap()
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
            crate::swap::check_state(&setup.database, check_state_batch(vec![input_hashed_secret]))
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
            crate::swap::check_state(&setup.database, check_state_batch(vec![input_hashed_secret]))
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
        let melt_quote_id: i64 = setup
            .client
            .query_one(
                "INSERT INTO melt_quotes (
                   quote_sha256, unit, amount, fee_reserve, request, payment_hash,
                   created_at, expires_at, pending_at, pay_message_id, state_version
                 ) VALUES (
                   decode(repeat('aa', 32), 'hex'), 'sat', 8, 2, 'lnbc80n1swaptest',
                   decode(repeat('bb', 32), 'hex'),
                   now(), now() + INTERVAL '15 minutes', now(), 1, 1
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
        let checked_pending = crate::swap::check_state(
            &setup.database,
            check_state_batch(vec![pending_hashed_secret]),
        )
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
                crate::swap::check_state(&setup.database, check_state_batch(Vec::new())),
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

    #[tokio::test]
    async fn check_state_and_restore_deduplicate_points_and_preserve_order() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let mut spent_proof = mint_proof_directly(&keys, &initial, 8, "dup-spent-8", 41);
        let witness = database::queries::proofs::ProofWitness::try_from(
            "{\"signatures\":[\"cafebabe\"]}".to_owned(),
        )
        .unwrap();
        spent_proof.witness = Some(witness.clone());
        let spent_hashed_secret = cashu::hash_to_curve(b"dup-spent-8").unwrap();
        let unspent_hashed_secret = cashu::hash_to_curve(b"dup-unspent-8").unwrap();
        let (first_output, _) = make_output(initial.keyset_id().get(), 4, "dup-out-first", 42);
        let (second_output, _) = make_output(initial.keyset_id().get(), 4, "dup-out-second", 43);
        let (unknown_output, _) = make_output(initial.keyset_id().get(), 4, "dup-out-unknown", 44);

        let crate::swap::SwapOutcome::Swapped(signatures) = crate::swap::swap(
            &setup.database,
            &keys,
            swap_batch(vec![spent_proof]),
            swap_batch(vec![first_output, second_output]),
        )
        .await
        .unwrap() else {
            panic!("expected Swapped");
        };
        assert_eq!(signatures.len(), 2);

        let checked = database::within(
            database::Budget::of(1),
            crate::swap::check_state(
                &setup.database,
                check_state_batch(vec![
                    spent_hashed_secret,
                    unspent_hashed_secret,
                    spent_hashed_secret,
                    unspent_hashed_secret,
                ]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(
            checked,
            vec![
                crate::swap::CheckedProofState {
                    hashed_secret: spent_hashed_secret,
                    state: crate::swap::TokenState::Spent { witness: Some(witness.clone()) },
                },
                crate::swap::CheckedProofState {
                    hashed_secret: unspent_hashed_secret,
                    state: crate::swap::TokenState::Unspent,
                },
                crate::swap::CheckedProofState {
                    hashed_secret: spent_hashed_secret,
                    state: crate::swap::TokenState::Spent { witness: Some(witness) },
                },
                crate::swap::CheckedProofState {
                    hashed_secret: unspent_hashed_secret,
                    state: crate::swap::TokenState::Unspent,
                },
            ]
        );

        let restored = database::within(
            database::Budget::of(1),
            crate::swap::restore(
                &setup.database,
                query_batch(vec![
                    first_output.blinded_message,
                    unknown_output.blinded_message,
                    second_output.blinded_message,
                    first_output.blinded_message,
                    unknown_output.blinded_message,
                ]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(
            restored,
            vec![
                crate::swap::RestoredEntry {
                    blinded_message: first_output.blinded_message,
                    signature: signatures[0],
                },
                crate::swap::RestoredEntry {
                    blinded_message: second_output.blinded_message,
                    signature: signatures[1],
                },
                crate::swap::RestoredEntry {
                    blinded_message: first_output.blinded_message,
                    signature: signatures[0],
                },
            ]
        );

        let deduplicated = super::read_rows_by_point(
            &setup.database,
            &query_batch(vec![spent_hashed_secret, unspent_hashed_secret, spent_hashed_secret]),
            async |connection, batch| {
                assert_eq!(batch.len(), 2);
                database::queries::proofs::find_states_by_hashed_secrets(connection, batch).await
            },
            database::queries::proofs::StoredProofState::hashed_secret,
        )
        .await
        .unwrap();
        assert_eq!(deduplicated.len(), 1);
        assert!(deduplicated.contains_key(&spent_hashed_secret));
    }

    #[tokio::test]
    #[should_panic = "a row answers a point nobody requested"]
    async fn read_rows_by_point_rejects_a_row_keyed_by_another_point() {
        let setup = crate::admin_sessions::tests::setup().await;
        let requested = cashu::hash_to_curve(b"requested-point").unwrap();
        let other = cashu::hash_to_curve(b"other-point").unwrap();
        let _ = super::read_rows_by_point(
            &setup.database,
            &query_batch(vec![requested]),
            async |_, _| Ok(vec![other]),
            |row| *row,
        )
        .await;
    }

    #[tokio::test]
    #[should_panic = "two rows answer one point"]
    async fn read_rows_by_point_rejects_two_rows_for_one_point() {
        let setup = crate::admin_sessions::tests::setup().await;
        let first = cashu::hash_to_curve(b"first-point").unwrap();
        let second = cashu::hash_to_curve(b"second-point").unwrap();
        let _ = super::read_rows_by_point(
            &setup.database,
            &query_batch(vec![first, second]),
            async |_, _| Ok(vec![first, first]),
            |row| *row,
        )
        .await;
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
            if is_spent {
                setup
                    .client
                    .execute(
                        "INSERT INTO proofs (
                           hashed_secret, keyset_id, amount, secret, signature, seen_at, spent_at
                         ) VALUES ($1::bytea, $2, 8, $3::text, $4::bytea, now(), now())",
                        &[
                            &hashed_secret.to_compressed_bytes().as_slice(),
                            &*initial.id(),
                            &secret,
                            &proof.signature.to_compressed_bytes().as_slice(),
                        ],
                    )
                    .await
                    .unwrap();
            } else {
                let melt_quote_id: i64 = setup
                    .client
                    .query_one(
                        "INSERT INTO melt_quotes (
                           quote_sha256, unit, amount, fee_reserve, request, payment_hash,
                           created_at, expires_at, pending_at, pay_message_id, state_version
                         ) VALUES (
                           decode(repeat('cc', 32), 'hex'), 'sat', 8, 2, 'lnbc80n1p0race',
                           decode(repeat('dd', 32), 'hex'),
                           now(), now() + INTERVAL '15 minutes', now(), 1, 1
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
                           hashed_secret, keyset_id, amount, secret, signature, seen_at,
                           spent_at, melt_quote_id
                         ) VALUES ($1::bytea, $2, 8, $3::text, $4::bytea, now(), NULL, $5)",
                        &[
                            &hashed_secret.to_compressed_bytes().as_slice(),
                            &*initial.id(),
                            &secret,
                            &proof.signature.to_compressed_bytes().as_slice(),
                            &melt_quote_id,
                        ],
                    )
                    .await
                    .unwrap();
            }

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

        setup.client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
        setup
            .client
            .execute(
                "INSERT INTO blinded_messages (blinded_message) VALUES ($1::bytea)",
                &[&output.blinded_message.to_compressed_bytes().as_slice()],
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
        setup.client.batch_execute("COMMIT").await.unwrap();

        assert_eq!(task.await.unwrap().unwrap(), crate::swap::SwapOutcome::AlreadySigned);

        let pending_proof = mint_proof_directly(&keys, &initial, 8, "race-pending-out-proof", 154);
        let (pending_output, _) =
            make_output(initial.keyset_id().get(), 8, "race-pending-output", 155);
        let melt_quote_id: i64 = setup
            .client
            .query_one(
                "INSERT INTO melt_quotes (
                   quote_sha256, unit, amount, fee_reserve, request, payment_hash,
                   created_at, expires_at, state_version
                 ) VALUES ($1::bytea, 'sat', 8, 2, 'lnbc80n1p0swaprace', $2::bytea,
                   now(), now() + INTERVAL '10 minutes', 0)
                 RETURNING id",
                &[&[0x81_u8; 32].as_slice(), &[0x82_u8; 32].as_slice()],
            )
            .await
            .unwrap()
            .get(0);
        setup.client.batch_execute("BEGIN ISOLATION LEVEL READ COMMITTED").await.unwrap();
        setup
            .client
            .execute(
                "INSERT INTO blinded_messages (blinded_message) VALUES ($1::bytea)",
                &[&pending_output.blinded_message.to_compressed_bytes().as_slice()],
            )
            .await
            .unwrap();

        let pending_task = tokio::spawn({
            let pool = pool.clone();
            let keys = std::sync::Arc::clone(&keys);
            async move {
                crate::swap::swap(
                    &pool,
                    &keys,
                    swap_batch(vec![pending_proof]),
                    swap_batch(vec![pending_output]),
                )
                .await
            }
        });

        wait_until_peer_blocked_on_lock(&setup.client).await;
        setup
            .client
            .execute(
                "INSERT INTO melt_change_outputs (
                   melt_quote_id, slot, blinded_message, keyset_id
                 ) VALUES ($1, 1, $2::bytea, $3)",
                &[
                    &melt_quote_id,
                    &pending_output.blinded_message.to_compressed_bytes().as_slice(),
                    &*initial.id(),
                ],
            )
            .await
            .unwrap();
        setup.client.batch_execute("COMMIT").await.unwrap();

        assert_eq!(pending_task.await.unwrap().unwrap(), crate::swap::SwapOutcome::OutputsPending);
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
        let (output, _) = make_output(initial.keyset_id().get(), 8, "released-pending-out", 31);
        let crate::swap::StageOutcome::Staged(staged) =
            crate::swap::stage(swap_batch(vec![proof]), swap_batch(vec![output])).unwrap()
        else {
            panic!("expected staged swap");
        };
        let request_digest = crate::swap::swap_request_digest(&staged.inputs, &staged.outputs);
        let crate::swap::ResolveOutcome::Ready(resolved) =
            crate::swap::resolve_keysets(&setup.database, &keys, &staged).await.unwrap()
        else {
            panic!("expected ready resolved swap");
        };

        let outcome = crate::swap::swap_classify_conflict(
            &setup.database,
            request_digest,
            std::sync::Arc::new(staged),
            std::sync::Arc::new(resolved),
            false,
        )
        .await
        .unwrap();
        assert_eq!(outcome, crate::swap::SwapOutcome::Pending);
    }

    static METER_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    struct MeterScope {
        _guard: tokio::sync::MutexGuard<'static, ()>,
        exporter: opentelemetry_sdk::metrics::InMemoryMetricExporter,
        meters: opentelemetry_sdk::metrics::SdkMeterProvider,
    }

    impl MeterScope {
        async fn start() -> Self {
            let guard = METER_LOCK.lock().await;
            let exporter = opentelemetry_sdk::metrics::InMemoryMetricExporter::default();
            let reader =
                opentelemetry_sdk::metrics::PeriodicReader::builder(exporter.clone()).build();
            let meters =
                opentelemetry_sdk::metrics::SdkMeterProvider::builder().with_reader(reader).build();
            opentelemetry::global::set_meter_provider(meters.clone());
            Self { _guard: guard, exporter, meters }
        }

        fn finish_serialization_failures(self) -> u64 {
            self.meters.force_flush().unwrap();
            let exported = self.exporter.get_finished_metrics().unwrap();
            let last = exported.last().expect("database pool must emit metrics to MeterScope");
            let saw_operation = last
                .scope_metrics()
                .flat_map(opentelemetry_sdk::metrics::data::ScopeMetrics::metrics)
                .any(|metric| metric.name() == "db.client.operation.duration");
            assert!(saw_operation, "expected db.client.operation.duration metrics");
            let failures = last
                .scope_metrics()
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
                .sum();
            self.meters.shutdown().unwrap();
            failures
        }
    }

    #[tokio::test]
    async fn concurrent_double_spend_behind_barrier_succeeds_exactly_once() {
        const RACERS: usize = 8;
        let meter_scope = MeterScope::start().await;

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
            meter_scope.finish_serialization_failures(),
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
        let meter_scope = MeterScope::start().await;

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
                    database::Budget::of(2),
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
            meter_scope.finish_serialization_failures(),
            0,
            "concurrent duplicate output must resolve via blinded_messages_pkey without 40001"
        );

        let states =
            crate::swap::check_state(&setup.database, check_state_batch(raced_hashed_secrets))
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
        let meter_scope = MeterScope::start().await;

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
            meter_scope.finish_serialization_failures(),
            0,
            "overlapping swaps must resolve via proofs_pkey without SSI 40001 retries"
        );
    }

    #[tokio::test]
    async fn parallel_independent_swaps_on_small_table_behind_barrier_all_succeed() {
        const WORKERS: usize = 8;
        let meter_scope = MeterScope::start().await;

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
            meter_scope.finish_serialization_failures(),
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
            database::Budget::of(2),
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
        let melt_quote_id: i64 = setup
            .client
            .query_one(
                "INSERT INTO melt_quotes (
                   quote_sha256, unit, amount, fee_reserve, request, payment_hash,
                   created_at, expires_at, pending_at, pay_message_id, state_version
                 ) VALUES (
                   decode(repeat('ab', 32), 'hex'), 'sat', 8, 2, 'lnbc80n1p0udget',
                   decode(repeat('cd', 32), 'hex'),
                   now(), now() + INTERVAL '15 minutes', now(), 1, 1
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
                   hashed_secret, keyset_id, amount, secret, signature, seen_at, spent_at,
                   melt_quote_id
                 ) VALUES ($1::bytea, $2, 8, 'budget-pending-1', $3::bytea, now(), NULL, $4)",
                &[
                    &pending_hashed.to_compressed_bytes().as_slice(),
                    &*initial.id(),
                    &pending_proof.signature.to_compressed_bytes().as_slice(),
                    &melt_quote_id,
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
            database::Budget::of(1),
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

        let follower_cached_deactivated = database::within(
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
        assert_eq!(follower_cached_deactivated, crate::swap::SwapOutcome::InactiveKeyset);

        let mixed_follower_keys = mint_keys();
        mixed_follower_keys.cache_metadata(&[database::queries::keysets::Keyset::Active(initial)]);
        let (out_mixed_old, _) =
            make_output(initial.keyset_id().get(), 4, "budget-mixed-old-out", 71);
        let (out_mixed_new, _) =
            make_output(rotated.keyset_id().get(), 4, "budget-mixed-new-out", 72);
        let mixed_rejected = database::within(
            database::Budget::of(1),
            crate::swap::swap(
                &setup.database,
                &mixed_follower_keys,
                swap_batch(vec![proof_two.clone()]),
                swap_batch(vec![out_mixed_old, out_mixed_new]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(mixed_rejected, crate::swap::SwapOutcome::InactiveKeyset);
        let mixed_cached_deactivated = database::within(
            database::Budget::of(1),
            crate::swap::swap(
                &setup.database,
                &mixed_follower_keys,
                swap_batch(vec![proof_two.clone()]),
                swap_batch(vec![out_two]),
            ),
        )
        .await
        .unwrap();
        assert_eq!(mixed_cached_deactivated, crate::swap::SwapOutcome::InactiveKeyset);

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

    #[test]
    fn batch_worker_count_bounds_parallelism_for_small_and_large_batches() {
        assert_eq!(crate::swap::batch_worker_count(1, 16).get(), 1);
        assert_eq!(crate::swap::batch_worker_count(16, 16).get(), 1);
        assert_eq!(crate::swap::batch_worker_count(31, 16).get(), 1);
        assert_eq!(crate::swap::batch_worker_count(32, 16).get(), 2);
        assert_eq!(crate::swap::batch_worker_count(48, 16).get(), 3);
        assert_eq!(crate::swap::batch_worker_count(64, 16).get(), 4);
        assert_eq!(crate::swap::batch_worker_count(100, 16).get(), 4);
        assert_eq!(crate::swap::batch_worker_count(100, 1).get(), 1);
        assert_eq!(crate::swap::batch_worker_count(100, 2).get(), 2);
        assert_eq!(crate::swap::batch_worker_count(100, 0).get(), 1);

        assert_eq!(crate::swap::available_batch_workers(1).get(), 1);
        let host_parallelism = std::thread::available_parallelism().unwrap().get();
        assert_eq!(
            crate::swap::available_batch_workers(64),
            crate::swap::batch_worker_count(64, host_parallelism),
        );
    }

    #[test]
    fn batch_thread_pool_reuses_bounded_workers_and_handles_concurrent_batches() {
        let parallelism_one = std::num::NonZeroUsize::MIN;
        let parallelism_four = std::num::NonZeroUsize::new(4).unwrap();
        let parallelism_max = crate::swap::PARALLEL_HELPER_THREADS_MAX;
        let parallelism_huge = parallelism_max.checked_add(10).unwrap();

        assert_eq!(crate::swap::batch_pool_thread_count(parallelism_one), parallelism_one);
        assert_eq!(crate::swap::batch_pool_thread_count(parallelism_four), parallelism_four);
        assert_eq!(
            crate::swap::batch_pool_thread_count(parallelism_max),
            crate::swap::PARALLEL_HELPER_THREADS_MAX,
        );
        assert_eq!(
            crate::swap::batch_pool_thread_count(parallelism_huge),
            crate::swap::PARALLEL_HELPER_THREADS_MAX,
        );

        let caller_id = std::thread::current().id();
        let small_items: Vec<usize> = (0..31).collect();
        let small_workers = crate::swap::batch_worker_count(small_items.len(), 16);
        assert_eq!(small_workers.get(), 1);
        let small_results = crate::swap::run_batch_chunks(
            small_items.len(),
            small_workers,
            |chunk_size| small_items.chunks(chunk_size),
            |chunk| (chunk.to_vec(), std::thread::current().id()),
        );
        assert_eq!(small_results.len(), 1);
        assert_eq!(small_results[0].0, small_items);
        assert_eq!(small_results[0].1, caller_id);

        let expected_pool_size =
            crate::swap::batch_pool_thread_count(crate::swap::host_parallelism()).get();
        let large_items: Vec<usize> = (0..100).collect();
        let large_workers = crate::swap::batch_worker_count(large_items.len(), 16);
        assert_eq!(large_workers.get(), crate::swap::PARALLEL_WORKERS_MAX);

        let mut observed_threads = std::collections::HashSet::new();
        for _ in 0..40 {
            let chunk_results = crate::swap::run_batch_chunks(
                large_items.len(),
                large_workers,
                |chunk_size| large_items.chunks(chunk_size),
                |chunk| (chunk.to_vec(), std::thread::current().id()),
            );
            assert_eq!(chunk_results.len(), large_workers.get());
            let mut flattened = Vec::with_capacity(large_items.len());
            for (index, (chunk, thread_id)) in chunk_results.into_iter().enumerate() {
                assert_eq!(thread_id == caller_id, index == 0);
                if index > 0 {
                    observed_threads.insert(thread_id);
                }
                flattened.extend(chunk);
            }
            assert_eq!(flattened, large_items);
        }
        assert!(!observed_threads.is_empty());
        assert!(observed_threads.len() <= expected_pool_size);

        let concurrent_threads = std::sync::Mutex::new(std::collections::HashSet::new());
        std::thread::scope(|scope| {
            for caller_index in 0..8_usize {
                let items: Vec<usize> = if caller_index.is_multiple_of(2) {
                    (0..64).collect()
                } else {
                    (0..100).collect()
                };
                let workers = crate::swap::batch_worker_count(items.len(), 16);
                let concurrent_threads = &concurrent_threads;
                scope.spawn(move || {
                    let caller_id = std::thread::current().id();
                    let mut local_threads = std::collections::HashSet::new();
                    for _ in 0..25 {
                        let chunk_results = crate::swap::run_batch_chunks(
                            items.len(),
                            workers,
                            |chunk_size| items.chunks(chunk_size),
                            |chunk| (chunk.to_vec(), std::thread::current().id()),
                        );
                        let mut flattened = Vec::with_capacity(items.len());
                        for (index, (chunk, thread_id)) in chunk_results.into_iter().enumerate() {
                            assert_eq!(thread_id == caller_id, index == 0);
                            if index > 0 {
                                local_threads.insert(thread_id);
                            }
                            flattened.extend(chunk);
                        }
                        assert_eq!(flattened, items);
                    }
                    concurrent_threads.lock().unwrap().extend(local_threads);
                });
            }
        });
        let all_concurrent_threads = concurrent_threads.into_inner().unwrap();
        assert!(!all_concurrent_threads.is_empty());
        assert!(all_concurrent_threads.len() <= expected_pool_size);
        observed_threads.extend(all_concurrent_threads);
        assert!(observed_threads.len() <= expected_pool_size);

        let panic_items: Vec<usize> = (0..64).collect();
        let panic_workers = crate::swap::batch_worker_count(panic_items.len(), 16);
        for panicking_item in [0, 16, 48] {
            let panicked = std::panic::catch_unwind(|| {
                drop(crate::swap::run_batch_chunks(
                    panic_items.len(),
                    panic_workers,
                    |chunk_size| panic_items.chunks(chunk_size),
                    |chunk| {
                        assert!(chunk[0] != panicking_item, "simulated chunk panic");
                        chunk.len()
                    },
                ));
            });
            assert!(panicked.is_err());
        }
        let lengths_after_panic = crate::swap::run_batch_chunks(
            panic_items.len(),
            panic_workers,
            |chunk_size| panic_items.chunks(chunk_size),
            <[usize]>::len,
        );
        assert_eq!(lengths_after_panic, [16; 4]);
    }

    #[test]
    fn try_map_batch_preserves_order_first_error_and_small_batch_inline() {
        let empty_batch = crate::swap::QueryBatch::try_from_vec(Vec::<usize>::new()).unwrap();
        let empty = crate::swap::try_map_query_batch(empty_batch.clone(), Ok::<_, usize>);
        assert_eq!(empty.map(crate::swap::QueryBatch::into_vec), Ok(Vec::new()));

        let caller_id = std::thread::current().id();
        let small_items: Vec<usize> = (0..31).collect();
        let small_batch = crate::swap::QueryBatch::try_from_vec(small_items.clone()).unwrap();
        let small_mapped = crate::swap::try_map_query_batch(small_batch, |item| {
            Ok::<_, usize>((item * 2, std::thread::current().id()))
        })
        .unwrap();
        assert_eq!(small_mapped.len(), 31);
        for (index, (value, thread_id)) in small_mapped.into_vec().into_iter().enumerate() {
            assert_eq!(value, index * 2);
            assert_eq!(thread_id, caller_id);
        }

        let small_err = crate::swap::try_map_query_batch(
            crate::swap::QueryBatch::try_from_vec(small_items).unwrap(),
            |item| if item == 7 || item == 20 { Err(item) } else { Ok(item) },
        );
        assert_eq!(small_err, Err(7));

        let hundred: Vec<usize> = (0..crate::keysets::ARRAY_LENGTH_MAX_USIZE).collect();
        let four_workers = crate::swap::batch_worker_count(hundred.len(), 16);
        assert_eq!(four_workers.get(), crate::swap::PARALLEL_WORKERS_MAX);

        let empty_with_workers = crate::swap::try_map_query_batch_with_workers(
            empty_batch,
            four_workers,
            Ok::<_, usize>,
        );
        assert_eq!(empty_with_workers.map(crate::swap::QueryBatch::into_vec), Ok(Vec::new()));

        let chunk_size = hundred.len().div_ceil(four_workers.get());
        let mapped = crate::swap::try_map_query_batch_with_workers(
            crate::swap::QueryBatch::try_from_vec(hundred.clone()).unwrap(),
            four_workers,
            |item| Ok::<_, usize>((item * 3 + 1, std::thread::current().id())),
        )
        .unwrap();
        let expected: Vec<usize> = hundred.iter().map(|item| item * 3 + 1).collect();
        let mut mapped_values = Vec::with_capacity(hundred.len());
        let mut helper_threads = std::collections::HashSet::new();
        for (index, (value, thread_id)) in mapped.into_vec().into_iter().enumerate() {
            assert_eq!(thread_id == caller_id, index < chunk_size);
            if index >= chunk_size {
                helper_threads.insert(thread_id);
            }
            mapped_values.push(value);
        }
        assert_eq!(mapped_values, expected);
        assert!(!helper_threads.is_empty());

        let swap_batch = crate::swap::SwapBatch::try_from_vec(hundred.clone()).unwrap();
        let mapped_swap =
            crate::swap::try_map_swap_batch(swap_batch, |item| Ok::<_, usize>(item * 3 + 1))
                .unwrap();
        assert_eq!(mapped_swap.into_vec(), expected);

        let query_batch = crate::swap::QueryBatch::try_from_vec(hundred.clone()).unwrap();
        let mapped_query =
            crate::swap::try_map_query_batch(query_batch, |item| Ok::<_, usize>(item * 3 + 1))
                .unwrap();
        assert_eq!(mapped_query.into_vec(), expected);

        for (failing_indices, expected_first) in
            [(vec![5, 70], 5), (vec![30, 35, 80], 30), (vec![0, 25, 50, 75], 0), (vec![99], 99)]
        {
            for _ in 0..20 {
                let result = crate::swap::try_map_query_batch_with_workers(
                    crate::swap::QueryBatch::try_from_vec(hundred.clone()).unwrap(),
                    four_workers,
                    |item| {
                        if failing_indices.contains(&item) { Err(item) } else { Ok(item) }
                    },
                );
                assert_eq!(result, Err(expected_first));
            }
        }
    }

    #[test]
    fn try_map_check_state_batch_handles_200_and_1000_items_with_bounded_workers() {
        assert_eq!(crate::swap::CHECK_STATE_BATCH_MAX, 1000);
        assert_eq!(
            crate::swap::CheckStateBatch::try_from_vec(vec![0_usize; 1001]),
            Err(database::queries::BatchTooLargeError { length: 1001, max: 1000 })
        );

        let two_hundred: Vec<usize> = (0..200).collect();
        let workers_200 = crate::swap::batch_worker_count(two_hundred.len(), 16);
        assert_eq!(workers_200.get(), crate::swap::PARALLEL_WORKERS_MAX);
        let mapped_200 = crate::swap::try_map_check_state_batch(
            check_state_batch(two_hundred.clone()),
            |item| Ok::<_, usize>(item * 2 + 1),
        )
        .unwrap();
        let expected_200: Vec<usize> = two_hundred.iter().map(|item| item * 2 + 1).collect();
        assert_eq!(mapped_200.into_vec(), expected_200);

        let thousand: Vec<usize> = (0..crate::swap::CHECK_STATE_BATCH_MAX).collect();
        let workers_1000 = crate::swap::batch_worker_count(thousand.len(), 16);
        assert_eq!(workers_1000.get(), crate::swap::PARALLEL_WORKERS_MAX);
        let mapped_1000 =
            crate::swap::try_map_check_state_batch(check_state_batch(thousand.clone()), |item| {
                Ok::<_, usize>(item * 3 + 2)
            })
            .unwrap();
        let expected_1000: Vec<usize> = thousand.iter().map(|item| item * 3 + 2).collect();
        assert_eq!(mapped_1000.into_vec(), expected_1000);

        let err = crate::swap::try_map_check_state_batch(check_state_batch(thousand), |item| {
            if item == 199 || item == 777 { Err(item) } else { Ok(item) }
        });
        assert_eq!(err, Err(199));
    }

    #[tokio::test]
    async fn check_state_handles_200_and_1000_batches_with_duplicates_and_order() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let mut spent_proof = mint_proof_directly(&keys, &initial, 8, "large-checkstate-spent", 51);
        let witness = database::queries::proofs::ProofWitness::try_from(
            "{\"signatures\":[\"feedface\"]}".to_owned(),
        )
        .unwrap();
        spent_proof.witness = Some(witness.clone());
        let spent_y = cashu::hash_to_curve(b"large-checkstate-spent").unwrap();
        let (out_a, _) = make_output(initial.keyset_id().get(), 4, "large-checkstate-out-a", 52);
        let (out_b, _) = make_output(initial.keyset_id().get(), 4, "large-checkstate-out-b", 53);

        let crate::swap::SwapOutcome::Swapped(_) = crate::swap::swap(
            &setup.database,
            &keys,
            swap_batch(vec![spent_proof]),
            swap_batch(vec![out_a, out_b]),
        )
        .await
        .unwrap() else {
            panic!("expected Swapped");
        };

        let mut nutshell_ys: Vec<cashu::Point> = (0..199_usize)
            .map(|index| {
                cashu::hash_to_curve(format!("nutshell-unspent-{index}").as_bytes()).unwrap()
            })
            .collect();
        nutshell_ys.insert(100, spent_y);
        assert_eq!(nutshell_ys.len(), 200);

        let nutshell_states = database::within(
            database::Budget::of(1),
            crate::swap::check_state(&setup.database, check_state_batch(nutshell_ys.clone())),
        )
        .await
        .unwrap();
        assert_eq!(nutshell_states.len(), 200);
        for (index, (expected_y, entry)) in nutshell_ys.iter().zip(&nutshell_states).enumerate() {
            assert_eq!(entry.hashed_secret, *expected_y);
            if index == 100 {
                assert_eq!(
                    entry.state,
                    crate::swap::TokenState::Spent { witness: Some(witness.clone()) }
                );
            } else {
                assert_eq!(entry.state, crate::swap::TokenState::Unspent);
            }
        }

        let mut cdk_ys: Vec<cashu::Point> = (0..997_usize)
            .map(|index| cashu::hash_to_curve(format!("cdk-unspent-{index}").as_bytes()).unwrap())
            .collect();
        cdk_ys.insert(0, spent_y);
        cdk_ys.insert(500, spent_y);
        cdk_ys.push(cdk_ys[1]);
        assert_eq!(cdk_ys.len(), crate::swap::CHECK_STATE_BATCH_MAX);

        let cdk_states = database::within(
            database::Budget::of(1),
            crate::swap::check_state(&setup.database, check_state_batch(cdk_ys.clone())),
        )
        .await
        .unwrap();
        assert_eq!(cdk_states.len(), 1000);
        for (index, (expected_y, entry)) in cdk_ys.iter().zip(&cdk_states).enumerate() {
            assert_eq!(entry.hashed_secret, *expected_y);
            if index == 0 || index == 500 {
                assert_eq!(
                    entry.state,
                    crate::swap::TokenState::Spent { witness: Some(witness.clone()) }
                );
            } else {
                assert_eq!(entry.state, crate::swap::TokenState::Unspent);
            }
        }

        let mut over_limit = cdk_ys;
        over_limit.push(spent_y);
        assert_eq!(
            crate::swap::CheckStateBatch::try_from_vec(over_limit),
            Err(database::queries::BatchTooLargeError { length: 1001, max: 1000 })
        );
    }

    #[test]
    fn stage_hundred_inputs_and_outputs_preserves_order_and_refusal_precedence() {
        let count = crate::keysets::ARRAY_LENGTH_MAX_USIZE;
        let valid_v2_keyset = cashu::KeysetId::from_hex(
            "010101010101010101010101010101010101010101010101010101010101010101",
        )
        .unwrap();
        let v1_unknown_keyset = cashu::KeysetId::from_hex("00456a94ab4e1c46").unwrap();
        let denomination = database::queries::Denomination::new(2).unwrap();

        let make_inputs = |keyset_id: cashu::KeysetId| -> Vec<crate::swap::ProofInput> {
            (0..count)
                .map(|index| crate::swap::ProofInput {
                    amount: denomination,
                    keyset_id,
                    secret: database::queries::proofs::ProofSecret::try_from(format!(
                        "stage-100-secret-{index:03}"
                    ))
                    .unwrap(),
                    signature: cashu::hash_to_curve(format!("stage-100-sig-{index}").as_bytes())
                        .unwrap(),
                    witness: None,
                })
                .collect()
        };
        let make_outputs = |keyset_id: cashu::KeysetId| -> Vec<crate::swap::BlindedMessageInput> {
            (0..count)
                .map(|index| crate::swap::BlindedMessageInput {
                    amount: denomination,
                    keyset_id,
                    blinded_message: cashu::hash_to_curve(
                        format!("stage-100-bm-{index}").as_bytes(),
                    )
                    .unwrap(),
                })
                .collect()
        };

        let expected_hashes: Vec<cashu::Point> = (0..count)
            .map(|index| {
                cashu::hash_to_curve(format!("stage-100-secret-{index:03}").as_bytes()).unwrap()
            })
            .collect();

        let inputs = crate::swap::SwapBatch::try_from_vec(make_inputs(valid_v2_keyset)).unwrap();
        let outputs = crate::swap::SwapBatch::try_from_vec(make_outputs(valid_v2_keyset)).unwrap();
        let crate::swap::StageOutcome::Staged(staged) =
            crate::swap::stage(inputs, outputs).unwrap()
        else {
            panic!("expected 100-item swap stage to succeed");
        };
        assert_eq!(staged.hashed_secrets.as_ref(), expected_hashes.as_slice());
        assert_eq!(staged.input_sum, u64::try_from(count).unwrap() * 2);
        assert_eq!(staged.output_sum, u64::try_from(count).unwrap() * 2);

        let mut dup_inputs = make_inputs(v1_unknown_keyset);
        dup_inputs[80].secret = dup_inputs[12].secret.clone();
        let mut dup_outputs = make_outputs(v1_unknown_keyset);
        dup_outputs[90].blinded_message = dup_outputs[15].blinded_message;
        let outcome = crate::swap::stage(
            crate::swap::SwapBatch::try_from_vec(dup_inputs).unwrap(),
            crate::swap::SwapBatch::try_from_vec(dup_outputs.clone()).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            outcome,
            crate::swap::StageOutcome::Refused(crate::swap::SwapOutcome::DuplicateInputs)
        ));

        let outcome = crate::swap::stage(
            crate::swap::SwapBatch::try_from_vec(make_inputs(v1_unknown_keyset)).unwrap(),
            crate::swap::SwapBatch::try_from_vec(dup_outputs).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            outcome,
            crate::swap::StageOutcome::Refused(crate::swap::SwapOutcome::DuplicateOutputs)
        ));

        let outcome = crate::swap::stage(
            crate::swap::SwapBatch::try_from_vec(make_inputs(v1_unknown_keyset)).unwrap(),
            crate::swap::SwapBatch::try_from_vec(make_outputs(valid_v2_keyset)).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            outcome,
            crate::swap::StageOutcome::Refused(crate::swap::SwapOutcome::UnknownKeyset)
        ));
    }

    #[tokio::test]
    async fn stage_preserves_duplicate_precedence_over_unknown_keyset() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let unknown_id = cashu::KeysetId::from_bytes(&[0x00; cashu::KEYSET_ID_V1_BYTES]).unwrap();
        let mut unknown_input = mint_proof_directly(&keys, &initial, 8, "stage-prec-in", 61);
        unknown_input.keyset_id = unknown_id;
        let (valid_out, _) = make_output(initial.keyset_id().get(), 4, "stage-prec-out", 62);
        let (unknown_out, _) = make_output(unknown_id, 8, "stage-prec-unknown-out", 63);

        assert!(matches!(
            crate::swap::stage(
                swap_batch(vec![unknown_input.clone(), unknown_input.clone()]),
                swap_batch(vec![valid_out]),
            )
            .unwrap(),
            crate::swap::StageOutcome::Refused(crate::swap::SwapOutcome::DuplicateInputs)
        ));
        assert!(matches!(
            crate::swap::stage(
                swap_batch(vec![unknown_input.clone()]),
                swap_batch(vec![valid_out, valid_out]),
            )
            .unwrap(),
            crate::swap::StageOutcome::Refused(crate::swap::SwapOutcome::DuplicateOutputs)
        ));
        assert!(matches!(
            crate::swap::stage(swap_batch(vec![unknown_input]), swap_batch(vec![valid_out]))
                .unwrap(),
            crate::swap::StageOutcome::Refused(crate::swap::SwapOutcome::UnknownKeyset)
        ));
        let valid_input = mint_proof_directly(&keys, &initial, 8, "stage-prec-valid-in", 64);
        assert!(matches!(
            crate::swap::stage(swap_batch(vec![valid_input]), swap_batch(vec![unknown_out]))
                .unwrap(),
            crate::swap::StageOutcome::Refused(crate::swap::SwapOutcome::UnknownKeyset)
        ));
    }

    #[tokio::test]
    async fn parallel_large_batch_swap_verifies_every_chunk_and_preserves_output_order() {
        const COUNT: usize = 64;
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let inputs: Vec<crate::swap::ProofInput> = (0..COUNT)
            .map(|index| {
                mint_proof_directly(
                    &keys,
                    &initial,
                    1,
                    &format!("par-batch-in-{index}"),
                    u8::try_from(index + 1).unwrap(),
                )
            })
            .collect();
        let outputs_with_blinding: Vec<(crate::swap::BlindedMessageInput, cashu::Scalar)> = (0
            ..COUNT)
            .map(|index| {
                make_output(
                    initial.keyset_id().get(),
                    1,
                    &format!("par-batch-out-{index}"),
                    u8::try_from(index + 100).unwrap(),
                )
            })
            .collect();
        let outputs: Vec<crate::swap::BlindedMessageInput> =
            outputs_with_blinding.iter().map(|(output, _)| *output).collect();

        for forged_index in [0_usize, COUNT - 1] {
            let mut forged_inputs = inputs.clone();
            forged_inputs[forged_index].signature = outputs[0].blinded_message;
            let outcome = crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(forged_inputs),
                swap_batch(outputs.clone()),
            )
            .await
            .unwrap();
            assert_eq!(outcome, crate::swap::SwapOutcome::ProofVerificationFailed);
        }

        let crate::swap::SwapOutcome::Swapped(signatures) = crate::swap::swap(
            &setup.database,
            &keys,
            swap_batch(inputs),
            swap_batch(outputs.clone()),
        )
        .await
        .unwrap() else {
            panic!("expected Swapped");
        };
        assert_eq!(signatures.len(), COUNT);

        let derived = keys.active_keyset_for(&initial).unwrap();
        let mint_public_key = derived.public_key(denom(1));
        for (index, ((output, blinding), signature)) in
            outputs_with_blinding.iter().zip(&signatures).enumerate()
        {
            assert_eq!(signature.amount, denom(1));
            assert_eq!(signature.keyset_id, initial.keyset_id());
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
                cashu::unblind(&signature.blinded_signature, blinding, &mint_public_key).unwrap();
            let secret = format!("par-batch-out-{index}");
            cashu::verify(derived.secret_key(denom(1)), secret.as_bytes(), &unblinded).unwrap();
        }
    }

    #[tokio::test]
    async fn p2pk_enforcement_swap_replay_before_and_after_rotation_and_proof_state_watch() {
        use crate::watch::Watch as _;

        let hashed_point = cashu::hash_to_curve(b"watch-state-check").unwrap();
        assert!(!crate::swap::ProofStateWatch::is_last(&crate::swap::CheckedProofState {
            hashed_secret: hashed_point,
            state: crate::swap::TokenState::Unspent,
        }));
        assert!(!crate::swap::ProofStateWatch::is_last(&crate::swap::CheckedProofState {
            hashed_secret: hashed_point,
            state: crate::swap::TokenState::Pending,
        }));
        assert!(crate::swap::ProofStateWatch::is_last(&crate::swap::CheckedProofState {
            hashed_secret: hashed_point,
            state: crate::swap::TokenState::Spent { witness: None },
        }));

        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let p2pk_secret_key = cashu::SecretKey::from_bytes(&[0x3a; 32]).unwrap();
        let p2pk_public_key = p2pk_secret_key.public_key();
        let p2pk_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "swap-p2pk-nonce",
                "data": p2pk_public_key.to_hex(),
                "tags": [["sigflag", "SIG_INPUTS"]],
            }
        ])
        .to_string();

        let unsigned_input = mint_proof_directly(&keys, &initial, 8, &p2pk_secret, 11);
        let (output, _) = make_output(initial.keyset_id().get(), 8, "p2pk-replay-out", 12);

        let rejected = crate::swap::swap(
            &setup.database,
            &keys,
            swap_batch(vec![unsigned_input.clone()]),
            swap_batch(vec![output]),
        )
        .await
        .unwrap();
        assert_eq!(
            rejected,
            crate::swap::SwapOutcome::SpendingConditionFailed(
                cashu::SpendingConditionError::InsufficientSignatures,
            )
        );

        let signature = cashu::sign_schnorr_message(&p2pk_secret_key, p2pk_secret.as_bytes());
        let witness = database::queries::proofs::ProofWitness::try_from(
            serde_json::json!({ "signatures": [signature.to_hex()] }).to_string(),
        )
        .unwrap();
        let mut signed_input = unsigned_input.clone();
        signed_input.witness = Some(witness);

        let crate::swap::SwapOutcome::Swapped(first) = crate::swap::swap(
            &setup.database,
            &keys,
            swap_batch(vec![signed_input.clone()]),
            swap_batch(vec![output]),
        )
        .await
        .unwrap() else {
            panic!("expected Swapped");
        };

        let crate::swap::SwapOutcome::Swapped(replayed_active) = crate::swap::swap(
            &setup.database,
            &keys,
            swap_batch(vec![signed_input.clone()]),
            swap_batch(vec![output]),
        )
        .await
        .unwrap() else {
            panic!("expected active Swapped replay");
        };
        assert_eq!(replayed_active, first);

        let (other_output, _) = make_output(initial.keyset_id().get(), 8, "p2pk-different-out", 13);
        let conflict = crate::swap::swap(
            &setup.database,
            &keys,
            swap_batch(vec![signed_input.clone()]),
            swap_batch(vec![other_output]),
        )
        .await
        .unwrap();
        assert_eq!(conflict, crate::swap::SwapOutcome::AlreadySpent);

        let first_admin = crate::admin_permissions::tests::first(&setup).await;
        let operator =
            crate::admin_permissions::tests::other(&setup, "op-replay@example.com").await;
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
        let crate::keysets::RotateOutcome::Rotated(_) = crate::keysets::rotate(
            &setup.database,
            &step_up_keys,
            &keys,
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

        let rejected_replay = crate::swap::swap(
            &setup.database,
            &keys,
            swap_batch(vec![unsigned_input]),
            swap_batch(vec![output]),
        )
        .await
        .unwrap();
        assert_eq!(rejected_replay, rejected);

        let crate::swap::SwapOutcome::Swapped(replayed_rotated) = crate::swap::swap(
            &setup.database,
            &keys,
            swap_batch(vec![signed_input]),
            swap_batch(vec![output]),
        )
        .await
        .unwrap() else {
            panic!("expected Swapped replay after keyset rotation");
        };
        assert_eq!(replayed_rotated, first);

        let fresh_input = mint_proof_directly(&keys, &initial, 8, "fresh-after-rotate", 14);
        let (fresh_output, _) =
            make_output(initial.keyset_id().get(), 8, "fresh-after-rotate-out", 15);
        let inactive = crate::swap::swap(
            &setup.database,
            &keys,
            swap_batch(vec![fresh_input]),
            swap_batch(vec![fresh_output]),
        )
        .await
        .unwrap();
        assert_eq!(inactive, crate::swap::SwapOutcome::InactiveKeyset);
    }

    #[tokio::test]
    async fn swap_rejects_unknown_keyset_bad_c_and_over_cap_witness_without_schnorr() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };

        let max_keys = u8::try_from(cashu::SPENDING_CONDITION_KEYS_MAX).unwrap();
        let p2pk_pubkeys: Vec<String> = (1_u8..=max_keys)
            .map(|byte| cashu::SecretKey::from_bytes(&[byte; 32]).unwrap().public_key().to_hex())
            .collect();
        let mut pubkeys_tag = vec!["pubkeys".to_owned()];
        pubkeys_tag.extend(p2pk_pubkeys[1..].iter().cloned());
        let heavy_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "swap-dos-heavy-p2pk-unique",
                "data": p2pk_pubkeys[0],
                "tags": [pubkeys_tag, ["n_sigs", "8"]],
            }
        ])
        .to_string();

        let make_junk_sig = |seed: u8| {
            let sk = cashu::SecretKey::from_bytes(&[seed; 32]).unwrap();
            cashu::sign_schnorr_message(&sk, &[seed, 0xde, 0xad]).to_hex()
        };
        let within_cap_sigs: Vec<String> = (0..cashu::SPENDING_CONDITION_SIGNATURES_MAX)
            .map(|offset| make_junk_sig(u8::try_from(100 + offset).unwrap()))
            .collect();
        let within_cap_witness = database::queries::proofs::ProofWitness::try_from(
            serde_json::json!({ "signatures": within_cap_sigs }).to_string(),
        )
        .unwrap();

        let mut over_cap_sigs = within_cap_sigs;
        over_cap_sigs.push(make_junk_sig(200));
        let over_cap_witness = database::queries::proofs::ProofWitness::try_from(
            serde_json::json!({ "signatures": over_cap_sigs }).to_string(),
        )
        .unwrap();

        let mut valid_heavy_input = mint_proof_directly(&keys, &initial, 8, &heavy_secret, 41);
        valid_heavy_input.witness = Some(within_cap_witness);
        let (output_8, _) = make_output(initial.keyset_id().get(), 8, "swap-dos-out-8", 42);
        let (output_16, _) = make_output(initial.keyset_id().get(), 16, "swap-dos-out-16", 43);

        let probe = cashu::testing::SchnorrVerificationProbe::for_message(heavy_secret.as_bytes());

        let mut unknown_v2_bytes = [0x99_u8; cashu::KEYSET_ID_V2_BYTES];
        unknown_v2_bytes[0] = 0x01;
        let unknown_v2_id = cashu::KeysetId::from_bytes(&unknown_v2_bytes).unwrap();
        let mut unknown_v2_input = valid_heavy_input.clone();
        unknown_v2_input.keyset_id = unknown_v2_id;
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![unknown_v2_input]),
                swap_batch(vec![output_8]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::UnknownKeyset
        );
        assert_eq!(probe.count(), 0);

        let unknown_v1_id =
            cashu::KeysetId::from_bytes(&[0x00; cashu::KEYSET_ID_V1_BYTES]).unwrap();
        let mut unknown_v1_input = valid_heavy_input.clone();
        unknown_v1_input.keyset_id = unknown_v1_id;
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![unknown_v1_input]),
                swap_batch(vec![output_8]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::UnknownKeyset
        );
        assert_eq!(probe.count(), 0);

        let mut bad_c_input = valid_heavy_input.clone();
        bad_c_input.signature = output_8.blinded_message;
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![bad_c_input]),
                swap_batch(vec![output_8]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::ProofVerificationFailed
        );
        assert_eq!(probe.count(), 0);

        let mut second_unknown_keyset =
            mint_proof_directly(&keys, &initial, 8, "swap-dos-second-unknown", 44);
        second_unknown_keyset.keyset_id = unknown_v2_id;
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![valid_heavy_input.clone(), second_unknown_keyset]),
                swap_batch(vec![output_16]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::UnknownKeyset
        );
        assert_eq!(probe.count(), 0);

        let mut second_bad_c = mint_proof_directly(&keys, &initial, 8, "swap-dos-second-bad-c", 45);
        second_bad_c.signature = output_16.blinded_message;
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![valid_heavy_input.clone(), second_bad_c]),
                swap_batch(vec![output_16]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::ProofVerificationFailed
        );
        assert_eq!(probe.count(), 0);

        let mut over_cap_input = valid_heavy_input.clone();
        over_cap_input.witness = Some(over_cap_witness);
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![over_cap_input]),
                swap_batch(vec![output_8]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::SpendingConditionFailed(
                cashu::SpendingConditionError::TooManySignatures,
            )
        );
        assert_eq!(probe.count(), 0);

        let one_sig_secret = serde_json::json!([
            "P2PK",
            {
                "nonce": "swap-dos-one-sig-cap",
                "data": p2pk_pubkeys[0],
            }
        ])
        .to_string();
        let one_sig_probe =
            cashu::testing::SchnorrVerificationProbe::for_message(one_sig_secret.as_bytes());
        let mut one_sig_input = mint_proof_directly(&keys, &initial, 8, &one_sig_secret, 46);
        let three_junk_witness = database::queries::proofs::ProofWitness::try_from(
            serde_json::json!({
                "signatures": [make_junk_sig(210), make_junk_sig(211), make_junk_sig(212)],
            })
            .to_string(),
        )
        .unwrap();
        one_sig_input.witness = Some(three_junk_witness);
        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![one_sig_input]),
                swap_batch(vec![output_8]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::SpendingConditionFailed(
                cashu::SpendingConditionError::TooManySignatures,
            )
        );
        assert_eq!(one_sig_probe.count(), 0);

        assert_eq!(
            crate::swap::swap(
                &setup.database,
                &keys,
                swap_batch(vec![valid_heavy_input]),
                swap_batch(vec![output_8]),
            )
            .await
            .unwrap(),
            crate::swap::SwapOutcome::SpendingConditionFailed(
                cashu::SpendingConditionError::InsufficientSignatures,
            )
        );
        assert_eq!(
            probe.count(),
            (cashu::SPENDING_CONDITION_KEYS_MAX - 8 + 1) * cashu::SPENDING_CONDITION_SIGNATURES_MAX
        );
    }

    #[test]
    fn swap_request_digest_matches_golden_vector() {
        use sha2::Digest as _;
        use std::fmt::Write as _;

        let keyset_a = database::queries::keysets::KeysetIdV2::try_from(
            cashu::KeysetId::from_hex(
                "01000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            )
            .unwrap(),
        )
        .unwrap();
        let keyset_b = database::queries::keysets::KeysetIdV2::try_from(
            cashu::KeysetId::from_hex(
                "01202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f",
            )
            .unwrap(),
        )
        .unwrap();
        let point_1 = cashu::Point::from_hex(
            "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
        )
        .unwrap();
        let point_2 = cashu::Point::from_hex(
            "02c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5",
        )
        .unwrap();
        let point_3 = cashu::Point::from_hex(
            "02f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9",
        )
        .unwrap();
        let point_4 = cashu::Point::from_hex(
            "02e493dbf1c10d80f3581e4904930b1404cc6c13900ee0758474fa94abe8c4cd13",
        )
        .unwrap();
        let secret_1 = database::queries::proofs::HashedProofSecret::new(
            database::queries::proofs::ProofSecret::try_from("nut19-golden-secret-1".to_owned())
                .unwrap(),
        )
        .unwrap();
        let secret_2 = database::queries::proofs::HashedProofSecret::new(
            database::queries::proofs::ProofSecret::try_from("nut19-golden-secret-2".to_owned())
                .unwrap(),
        )
        .unwrap();

        let inputs = crate::swap::SwapBatch::try_from_vec(vec![
            crate::swap::StagedInput {
                amount: database::queries::Denomination::new(8).unwrap(),
                keyset_id: keyset_a,
                secret: secret_1.clone(),
                signature: point_1,
                witness: None,
            },
            crate::swap::StagedInput {
                amount: database::queries::Denomination::new(4).unwrap(),
                keyset_id: keyset_b,
                secret: secret_2.clone(),
                signature: point_2,
                witness: None,
            },
        ])
        .unwrap();
        let outputs = crate::swap::SwapBatch::try_from_vec(vec![
            crate::swap::StagedOutput {
                amount: database::queries::Denomination::new(8).unwrap(),
                keyset_id: keyset_a,
                blinded_message: point_3,
            },
            crate::swap::StagedOutput {
                amount: database::queries::Denomination::new(4).unwrap(),
                keyset_id: keyset_b,
                blinded_message: point_4,
            },
        ])
        .unwrap();

        let mut reference = sha2::Sha256::new();
        reference.update(b"cashu-mint:nut19:swap:v1");
        reference.update(2_u32.to_be_bytes());
        reference.update(33_u32.to_be_bytes());
        reference.update(keyset_a.get().as_bytes());
        reference.update(8_u64.to_be_bytes());
        reference.update(secret_1.hashed_secret().to_compressed_bytes());
        reference.update(point_1.to_compressed_bytes());
        reference.update(33_u32.to_be_bytes());
        reference.update(keyset_b.get().as_bytes());
        reference.update(4_u64.to_be_bytes());
        reference.update(secret_2.hashed_secret().to_compressed_bytes());
        reference.update(point_2.to_compressed_bytes());
        reference.update(2_u32.to_be_bytes());
        reference.update(33_u32.to_be_bytes());
        reference.update(keyset_a.get().as_bytes());
        reference.update(8_u64.to_be_bytes());
        reference.update(point_3.to_compressed_bytes());
        reference.update(33_u32.to_be_bytes());
        reference.update(keyset_b.get().as_bytes());
        reference.update(4_u64.to_be_bytes());
        reference.update(point_4.to_compressed_bytes());
        let expected = database::queries::RequestDigest::new(reference.finalize().into());

        let actual = crate::swap::swap_request_digest(&inputs, &outputs);
        assert_eq!(actual, expected);
        let mut actual_hex = String::with_capacity(64);
        for byte in actual.as_bytes() {
            write!(&mut actual_hex, "{byte:02x}").unwrap();
        }
        assert_eq!(actual_hex, "42d2481c0ff5df08d1cd77ddb22d5e6227239fb84ee6e18c678b5f817cb484a3");
    }

    #[tokio::test]
    async fn sort_and_verify_helpers_sort_and_enforce_invariants() {
        let setup = crate::admin_sessions::tests::setup().await;
        let keys = mint_keys();
        let crate::keysets::BootOutcome::CreatedInitial(initial) =
            crate::keysets::boot(&setup.database, &keys).await.unwrap()
        else {
            panic!("expected CreatedInitial");
        };
        let derived = keys.active_keyset_for(&initial).unwrap();
        let high_point = cashu::Point::from_hex(
            "02f9308a019258c31049344f85f89d5229b531c845836f99b08601f113bce036f9",
        )
        .unwrap();
        let low_point = cashu::Point::from_hex(
            "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798",
        )
        .unwrap();
        assert!(low_point.to_compressed_bytes() < high_point.to_compressed_bytes());

        let signed_high =
            cashu::sign_with_dleq_with_keypair(derived.keypair(denom(8)), &high_point).unwrap();
        let signed_low =
            cashu::sign_with_dleq_with_keypair(derived.keypair(denom(4)), &low_point).unwrap();
        let sig_high = database::queries::blind_signatures::NewBlindSignature::new(
            &initial,
            high_point,
            denom(8),
            signed_high,
        );
        let sig_low = database::queries::blind_signatures::NewBlindSignature::new(
            &initial,
            low_point,
            denom(4),
            signed_low,
        );
        let issued_high = crate::swap::IssuedSignature {
            amount: denom(8),
            keyset_id: initial.keyset_id(),
            blinded_signature: signed_high.blinded_signature,
            dleq: signed_high.dleq,
        };
        let issued_low = crate::swap::IssuedSignature {
            amount: denom(4),
            keyset_id: initial.keyset_id(),
            blinded_signature: signed_low.blinded_signature,
            dleq: signed_low.dleq,
        };

        let mut unsorted = swap_batch(vec![sig_high, sig_low]);
        crate::swap::sort_and_verify_blind_signatures(&mut unsorted, 2);
        assert_eq!(unsorted[0].blinded_message(), low_point);
        assert_eq!(unsorted[1].blinded_message(), high_point);

        let wrong_len = std::panic::catch_unwind(|| {
            let mut items = swap_batch(vec![sig_low]);
            crate::swap::sort_and_verify_blind_signatures(&mut items, 2);
        });
        assert!(wrong_len.is_err());

        let duplicate = std::panic::catch_unwind(|| {
            let mut items = swap_batch(vec![sig_low, sig_low]);
            crate::swap::sort_and_verify_blind_signatures(&mut items, 2);
        });
        assert!(duplicate.is_err());

        let signed_outputs = crate::swap::SignedOutputs {
            new_signatures: swap_batch(vec![sig_high, sig_low]),
            issued: vec![issued_high, issued_low],
        };
        let verified = crate::swap::sort_and_verify_signed_outputs(signed_outputs, 2, 12);
        assert_eq!(verified.new_signatures[0].blinded_message(), low_point);
        assert_eq!(verified.new_signatures[1].blinded_message(), high_point);
        assert_eq!(verified.issued, vec![issued_high, issued_low]);

        let wrong_issued_len = std::panic::catch_unwind(|| {
            let mismatched = crate::swap::SignedOutputs {
                new_signatures: swap_batch(vec![sig_high, sig_low]),
                issued: vec![issued_high],
            };
            drop(crate::swap::sort_and_verify_signed_outputs(mismatched, 2, 12));
        });
        assert!(wrong_issued_len.is_err());

        let wrong_sum = std::panic::catch_unwind(|| {
            let mismatched = crate::swap::SignedOutputs {
                new_signatures: swap_batch(vec![sig_high, sig_low]),
                issued: vec![issued_high, issued_low],
            };
            drop(crate::swap::sort_and_verify_signed_outputs(mismatched, 2, 16));
        });
        assert!(wrong_sum.is_err());
    }
}
