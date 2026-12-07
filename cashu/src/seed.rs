use hmac::KeyInit as _;
use hmac::Mac as _;

pub const SEED_BYTES: usize = 64;
pub const DERIVE_ATTEMPTS_MAX: u16 = 256;

const KEY_DERIVATION_DOMAIN: &[u8] = b"Cashu_Mint_Key_v1\0";

pub type SeedError = keytext::KeyError<SEED_BYTES>;

pub struct Seed(pub(crate) Box<zeroize::Zeroizing<[u8; SEED_BYTES]>>);

impl zeroize::ZeroizeOnDrop for Seed {}

const _: fn(&Seed) = |seed| crate::secret_key::wipes(&*seed.0);
const _: () = assert!(size_of::<Seed>() == size_of::<usize>());
const _: () = assert!(DERIVE_ATTEMPTS_MAX == 1 << u8::BITS);
const _: () = assert!(crate::SCALAR_BYTES <= 64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeriveKeyError;

impl std::fmt::Display for DeriveKeyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "key derivation produced no valid scalar within {DERIVE_ATTEMPTS_MAX} attempts"
        )
    }
}

impl std::error::Error for DeriveKeyError {}

impl Seed {
    pub fn derive_secret_key(
        &self,
        unit: crate::Unit,
        derivation_index: u32,
        amount: std::num::NonZeroU64,
    ) -> Result<crate::SecretKey, DeriveKeyError> {
        let unit_bytes = unit.as_bytes();
        let unit_length = u32::try_from(unit_bytes.len())
            .unwrap_or_else(|_| unreachable!("unit length is bounded by UNIT_BYTES_MAX"));
        for counter in u8::MIN..=u8::MAX {
            let mut mac = hmac::Hmac::<sha2::Sha512>::new_from_slice(&**self.0)
                .unwrap_or_else(|_| unreachable!("HMAC-SHA512 accepts any key length"));
            mac.update(KEY_DERIVATION_DOMAIN);
            mac.update(&unit_length.to_be_bytes());
            mac.update(unit_bytes);
            mac.update(&derivation_index.to_be_bytes());
            mac.update(&amount.get().to_be_bytes());
            mac.update(&[counter]);
            let digest = zeroize::Zeroizing::new(mac.finalize().into_bytes());
            let mut candidate = zeroize::Zeroizing::new([0_u8; crate::SCALAR_BYTES]);
            candidate.copy_from_slice(&digest[..crate::SCALAR_BYTES]);
            if let Some(secret_key) = crate::SecretKey::from_array(&candidate) {
                return Ok(secret_key);
            }
        }
        Err(DeriveKeyError)
    }
}

impl std::str::FromStr for Seed {
    type Err = SeedError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        keytext::decode(text).map(Self)
    }
}
