use k256::elliptic_curve::PrimeField as _;

pub struct SecretKey(Box<zeroize::Zeroizing<k256::NonZeroScalar>>);

impl zeroize::ZeroizeOnDrop for SecretKey {}

pub(crate) const fn wipes<T: zeroize::ZeroizeOnDrop>(_: &T) {}
const _: fn(&SecretKey) = |key| wipes(&*key.0);
const _: () = assert!(size_of::<SecretKey>() == size_of::<usize>());

impl SecretKey {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, crate::ScalarBytesError> {
        let array: [u8; crate::SCALAR_BYTES] =
            bytes.try_into().map_err(|_| crate::ScalarBytesError::Length(bytes.len()))?;
        let array = zeroize::Zeroizing::new(array);
        Self::from_array(&array).ok_or(crate::ScalarBytesError::OutOfRange)
    }

    pub(crate) fn from_array(bytes: &[u8; crate::SCALAR_BYTES]) -> Option<Self> {
        let option: Option<k256::NonZeroScalar> =
            k256::NonZeroScalar::from_repr((*bytes).into()).into();
        let scalar = option?;
        Some(Self(Box::new(zeroize::Zeroizing::new(scalar))))
    }

    #[must_use]
    pub fn public_key(&self) -> crate::Point {
        let scalar = self.non_zero_scalar();
        let point = k256::ProjectivePoint::GENERATOR * *scalar.as_ref();
        crate::Point::from_projective(point)
            .unwrap_or_else(|| unreachable!("a valid secret key times G is never the identity"))
    }

    pub(crate) fn to_bytes(&self) -> zeroize::Zeroizing<[u8; crate::SCALAR_BYTES]> {
        let bytes: [u8; crate::SCALAR_BYTES] = self.0.to_repr().into();
        assert_ne!(bytes, [0_u8; crate::SCALAR_BYTES]);
        zeroize::Zeroizing::new(bytes)
    }

    pub(crate) fn non_zero_scalar(&self) -> &k256::NonZeroScalar {
        &self.0
    }
}
