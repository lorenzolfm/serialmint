use k256::elliptic_curve::point::AffineCoordinates as _;
use sha2::Digest as _;

pub const SCHNORR_SIGNATURE_BYTES: usize = 64;

const SCHNORR_SIGNATURE_HEX_BYTES: usize = SCHNORR_SIGNATURE_BYTES * 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchnorrError {
    InvalidHex,
    InvalidSignature,
    VerificationFailed,
}

impl std::fmt::Display for SchnorrError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidHex => write!(
                formatter,
                "not a {SCHNORR_SIGNATURE_HEX_BYTES}-character hexadecimal BIP-340 Schnorr \
                 signature"
            ),
            Self::InvalidSignature => formatter.write_str("invalid BIP-340 Schnorr signature"),
            Self::VerificationFailed => {
                formatter.write_str("BIP-340 Schnorr signature verification failed")
            },
        }
    }
}

impl std::error::Error for SchnorrError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchnorrSignature(k256::schnorr::Signature);

impl SchnorrSignature {
    pub fn from_bytes(bytes: &[u8; SCHNORR_SIGNATURE_BYTES]) -> Result<Self, SchnorrError> {
        let parsed = k256::schnorr::Signature::from_bytes(bytes)
            .map_err(|_| SchnorrError::InvalidSignature)?;
        assert_eq!(&parsed.to_bytes(), bytes);
        Ok(Self(parsed))
    }

    pub fn from_hex(text: &str) -> Result<Self, SchnorrError> {
        let bytes = crate::hex::decode_array::<SCHNORR_SIGNATURE_BYTES>(text)
            .map_err(|_| SchnorrError::InvalidHex)?;
        Self::from_bytes(&bytes)
    }

    #[must_use]
    pub fn to_bytes(&self) -> [u8; SCHNORR_SIGNATURE_BYTES] {
        self.0.to_bytes()
    }

    #[must_use]
    pub fn to_hex(&self) -> String {
        crate::hex::encode_lowercase(&self.to_bytes())
    }
}

impl std::str::FromStr for SchnorrSignature {
    type Err = SchnorrError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_hex(text)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchnorrVerifyingKey(k256::schnorr::VerifyingKey);

impl SchnorrVerifyingKey {
    #[must_use]
    pub fn from_point(public_key: &crate::Point) -> Self {
        let affine = public_key.affine();
        let verifying_key = k256::schnorr::VerifyingKey::try_from(affine)
            .unwrap_or_else(|_| unreachable!("Point is a valid non-identity secp256k1 point"));
        assert_eq!(verifying_key.to_bytes(), affine.x());
        Self(verifying_key)
    }

    #[must_use]
    pub fn x_bytes(&self) -> [u8; 32] {
        self.0.to_bytes().into()
    }

    pub fn verify_digest(
        &self,
        digest: &[u8; 32],
        signature: &SchnorrSignature,
    ) -> Result<(), SchnorrError> {
        #[cfg(feature = "testing")]
        record_schnorr_verification(digest);
        self.0.verify_raw(digest, &signature.0).map_err(|_| SchnorrError::VerificationFailed)
    }
}

pub fn verify_schnorr_digest(
    public_key: &crate::Point,
    digest: &[u8; 32],
    signature: &SchnorrSignature,
) -> Result<(), SchnorrError> {
    let verifying_key = SchnorrVerifyingKey::from_point(public_key);
    verifying_key.verify_digest(digest, signature)
}

pub fn verify_schnorr_message(
    public_key: &crate::Point,
    message: &[u8],
    signature: &SchnorrSignature,
) -> Result<(), SchnorrError> {
    let digest: [u8; 32] = sha2::Sha256::digest(message).into();
    verify_schnorr_digest(public_key, &digest, signature)
}

#[cfg(any(test, feature = "testing"))]
#[must_use]
pub fn sign_schnorr_message(secret_key: &crate::SecretKey, message: &[u8]) -> SchnorrSignature {
    let digest: [u8; 32] = sha2::Sha256::digest(message).into();
    let bytes = secret_key.to_bytes();
    let signing_key = k256::schnorr::SigningKey::from_bytes(&k256::FieldBytes::from(*bytes))
        .unwrap_or_else(|_| unreachable!("SecretKey is a valid non-zero secp256k1 scalar"));
    let signature = signing_key
        .sign_raw(&digest, &[0_u8; 32])
        .unwrap_or_else(|_| unreachable!("BIP-340 signing with valid scalar and aux_rand"));
    SchnorrSignature(signature)
}

#[cfg(feature = "testing")]
const PROBE_WATCHERS_MAX: usize = 64;

#[cfg(feature = "testing")]
const _: () = assert!(PROBE_WATCHERS_MAX > 0);

#[cfg(feature = "testing")]
struct ProbeEntry {
    digest: [u8; 32],
    counter: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[cfg(feature = "testing")]
static PROBE_WATCHERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(feature = "testing")]
static PROBE_REGISTRY: std::sync::OnceLock<std::sync::Mutex<Vec<ProbeEntry>>> =
    std::sync::OnceLock::new();

#[cfg(feature = "testing")]
fn probe_registry() -> &'static std::sync::Mutex<Vec<ProbeEntry>> {
    PROBE_REGISTRY.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

#[cfg(feature = "testing")]
fn record_schnorr_verification(digest: &[u8; 32]) {
    if PROBE_WATCHERS.load(std::sync::atomic::Ordering::Acquire) == 0 {
        return;
    }
    let count = {
        let entries = probe_registry()
            .lock()
            .unwrap_or_else(|_| unreachable!("schnorr probe registry mutex is never poisoned"));
        for entry in entries.iter().take(PROBE_WATCHERS_MAX) {
            if &entry.digest == digest {
                entry.counter.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            }
        }
        entries.len()
    };
    assert!(count <= PROBE_WATCHERS_MAX);
}

#[cfg(feature = "testing")]
pub struct SchnorrVerificationProbe {
    counter: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[cfg(feature = "testing")]
impl SchnorrVerificationProbe {
    #[must_use]
    pub fn for_message(message: &[u8]) -> Self {
        let digest: [u8; 32] = sha2::Sha256::digest(message).into();
        let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (pushed, previous, after) = {
            let mut entries = probe_registry()
                .lock()
                .unwrap_or_else(|_| unreachable!("schnorr probe registry mutex is never poisoned"));
            if entries.len() < PROBE_WATCHERS_MAX {
                entries.push(ProbeEntry { digest, counter: std::sync::Arc::clone(&counter) });
                let previous = PROBE_WATCHERS.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                (true, previous, entries.len())
            } else {
                (false, entries.len(), entries.len())
            }
        };
        assert!(
            pushed,
            "at most {PROBE_WATCHERS_MAX} concurrent SchnorrVerificationProbe watchers"
        );
        assert_eq!(previous + 1, after);
        Self { counter }
    }

    #[must_use]
    pub fn count(&self) -> usize {
        self.counter.load(std::sync::atomic::Ordering::Acquire)
    }

    #[must_use]
    pub fn watcher_count_for_message(message: &[u8]) -> usize {
        let digest: [u8; 32] = sha2::Sha256::digest(message).into();
        let (total, matched) = {
            let entries = probe_registry()
                .lock()
                .unwrap_or_else(|_| unreachable!("schnorr probe registry mutex is never poisoned"));
            let matched = entries
                .iter()
                .take(PROBE_WATCHERS_MAX)
                .filter(|entry| entry.digest == digest)
                .count();
            (entries.len(), matched)
        };
        assert!(total <= PROBE_WATCHERS_MAX);
        assert!(matched <= total);
        matched
    }
}

#[cfg(feature = "testing")]
impl Drop for SchnorrVerificationProbe {
    fn drop(&mut self) {
        let (before, after, previous) = {
            let mut entries = probe_registry()
                .lock()
                .unwrap_or_else(|_| unreachable!("schnorr probe registry mutex is never poisoned"));
            let before = entries.len();
            entries.retain(|entry| !std::sync::Arc::ptr_eq(&entry.counter, &self.counter));
            let after = entries.len();
            let previous = PROBE_WATCHERS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            (before, after, previous)
        };
        assert!(before <= PROBE_WATCHERS_MAX);
        assert_eq!(after + 1, before);
        assert_eq!(previous, before);
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "testing")]
    #[test]
    fn probe_enforces_watcher_cap_without_poisoning_registry() {
        let message = b"probe-watcher-cap-message";
        let probes: Vec<super::SchnorrVerificationProbe> = (0..super::PROBE_WATCHERS_MAX)
            .map(|_| super::SchnorrVerificationProbe::for_message(message))
            .collect();
        assert_eq!(
            super::SchnorrVerificationProbe::watcher_count_for_message(message),
            super::PROBE_WATCHERS_MAX
        );

        let overflow =
            std::panic::catch_unwind(|| super::SchnorrVerificationProbe::for_message(message));
        assert!(overflow.is_err());
        assert_eq!(
            super::SchnorrVerificationProbe::watcher_count_for_message(message),
            super::PROBE_WATCHERS_MAX
        );

        drop(probes);
        assert_eq!(super::SchnorrVerificationProbe::watcher_count_for_message(message), 0);

        let after_drop = super::SchnorrVerificationProbe::for_message(message);
        assert_eq!(super::SchnorrVerificationProbe::watcher_count_for_message(message), 1);
        drop(after_drop);
        assert_eq!(super::SchnorrVerificationProbe::watcher_count_for_message(message), 0);
    }
}
