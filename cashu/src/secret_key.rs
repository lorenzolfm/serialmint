pub struct SecretKey(Box<zeroize::Zeroizing<[u8; crate::SCALAR_BYTES]>>);

impl zeroize::ZeroizeOnDrop for SecretKey {}

pub(crate) const fn wipes<T: zeroize::ZeroizeOnDrop>(_: &T) {}
const _: fn(&SecretKey) = |key| wipes(&*key.0);
const _: () = assert!(size_of::<SecretKey>() == size_of::<usize>());

impl SecretKey {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, crate::ScalarError> {
        if bytes.len() != crate::SCALAR_BYTES {
            return Err(crate::ScalarError::Length(bytes.len()));
        }
        let mut held = Box::new(zeroize::Zeroizing::new([0_u8; crate::SCALAR_BYTES]));
        held.copy_from_slice(bytes);
        let option: Option<k256::NonZeroScalar> =
            k256::NonZeroScalar::from_repr((**held).into()).into();
        let Some(scalar) = option else {
            return Err(crate::ScalarError::OutOfRange);
        };
        drop(zeroize::Zeroizing::new(scalar));
        Ok(Self(held))
    }

    #[must_use]
    pub fn public_key(&self) -> crate::Point {
        let scalar = self.non_zero_scalar();
        let point = k256::ProjectivePoint::GENERATOR * *scalar.as_ref();
        crate::Point::from_projective(point)
            .unwrap_or_else(|_| unreachable!("a valid secret key times G is never the identity"))
    }

    pub(crate) fn as_bytes(&self) -> &[u8; crate::SCALAR_BYTES] {
        &self.0
    }

    pub(crate) fn non_zero_scalar(&self) -> zeroize::Zeroizing<k256::NonZeroScalar> {
        let option: Option<k256::NonZeroScalar> =
            k256::NonZeroScalar::from_repr((**self.0).into()).into();
        let scalar = option.unwrap_or_else(|| unreachable!("SecretKey holds a valid scalar"));
        zeroize::Zeroizing::new(scalar)
    }
}
