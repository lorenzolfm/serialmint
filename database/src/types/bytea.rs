#[derive(
    Debug, Clone, PartialEq, diesel::expression::AsExpression, diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::NonEmptyBytea)]
pub struct NonEmptyBytea(Vec<u8>);

impl std::ops::Deref for NonEmptyBytea {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl NonEmptyBytea {
    #[must_use]
    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }
}

#[derive(Debug, PartialEq)]
pub struct NonEmptyByteaError;

impl std::fmt::Display for NonEmptyByteaError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("is empty")
    }
}

impl std::error::Error for NonEmptyByteaError {}

impl TryFrom<Vec<u8>> for NonEmptyBytea {
    type Error = NonEmptyByteaError;

    fn try_from(bytes: Vec<u8>) -> Result<Self, Self::Error> {
        if bytes.is_empty() {
            return Err(NonEmptyByteaError);
        }
        Ok(Self(bytes))
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::NonEmptyBytea, diesel::pg::Pg>
    for NonEmptyBytea
{
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::Binary, diesel::pg::Pg>::to_sql(
            self.0.as_slice(),
            &mut out.reborrow(),
        )
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::NonEmptyBytea, diesel::pg::Pg>
    for NonEmptyBytea
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let bytes: Vec<u8> = diesel::deserialize::FromSql::<
            diesel::sql_types::Binary,
            diesel::pg::Pg,
        >::from_sql(bytes)?;
        Self::try_from(bytes).map_err(|error| format!("a non_empty_bytea that {error}").into())
    }
}

#[derive(diesel::expression::AsExpression, diesel::deserialize::FromSqlRow)]
#[diesel(sql_type = crate::schema::sql_types::SealedSensitive)]
#[diesel(sql_type = crate::schema::sql_types::SealedRegular)]
#[diesel(sql_type = crate::schema::sql_types::SealedTotp)]
#[diesel(sql_type = crate::schema::sql_types::SealedAdminLog)]
pub struct SealedBytea<C: seal::Class>(Vec<u8>, std::marker::PhantomData<fn() -> C>);

impl<C: seal::Class> std::fmt::Debug for SealedBytea<C> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_tuple("SealedBytea").field(&C::ID).field(&self.0).finish()
    }
}

impl<C: seal::Class> Clone for SealedBytea<C> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), std::marker::PhantomData)
    }
}

impl<C: seal::Class> PartialEq for SealedBytea<C> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<C: seal::Class> std::ops::Deref for SealedBytea<C> {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<C: seal::Class> SealedBytea<C> {
    #[must_use]
    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }

    fn rule(bytes: &[u8]) -> Result<(), SealedByteaError> {
        if bytes.len() <= seal::OVERHEAD_BYTES {
            return Err(SealedByteaError::TooShort(bytes.len()));
        }
        if bytes[0] != 0 {
            return Err(SealedByteaError::NoKeyId);
        }
        let id = C::ID.to_bytes();
        if bytes[..id.len()] != id {
            let found = u16::from_be_bytes([bytes[0], bytes[1]]);
            return Err(SealedByteaError::OtherClass { found, expected: C::ID });
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq)]
pub enum SealedByteaError {
    TooShort(usize),
    NoKeyId,
    OtherClass { found: u16, expected: seal::KeyId },
}

impl std::fmt::Display for SealedByteaError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooShort(bytes) => write!(
                formatter,
                "is {bytes} bytes, where a ciphertext is more than {}",
                seal::OVERHEAD_BYTES
            ),
            Self::NoKeyId => formatter.write_str("doesn't start with a key's id"),
            Self::OtherClass { found, expected } => {
                write!(formatter, "is of key id {found}, where its class is {expected:?}")
            },
        }
    }
}

impl std::error::Error for SealedByteaError {}

impl<C: seal::Class> TryFrom<Vec<u8>> for SealedBytea<C> {
    type Error = SealedByteaError;

    fn try_from(bytes: Vec<u8>) -> Result<Self, Self::Error> {
        Self::rule(&bytes)?;
        Ok(Self(bytes, std::marker::PhantomData))
    }
}

impl<C: seal::Class> From<&seal::Ciphertext<C>> for SealedBytea<C> {
    fn from(ciphertext: &seal::Ciphertext<C>) -> Self {
        let bytes = ciphertext.as_bytes();
        assert_eq!(Self::rule(bytes), Ok(()), "{} bytes", bytes.len());
        Self(bytes.to_vec(), std::marker::PhantomData)
    }
}

impl<C: seal::Class, O> seal::Opens<C, O> for SealedBytea<C>
where
    [u8]: seal::Opens<C, O>,
{
    fn open_with(&self, cipher: &(impl seal::Open + ?Sized)) -> Result<O, seal::OpenError> {
        <[u8] as seal::Opens<C, O>>::open_with(&self.0, cipher)
    }
}

macro_rules! sealed_columns {
    ($($class:ty: $sql:ty, $domain:literal;)+) => {
        $(
            impl diesel::serialize::ToSql<$sql, diesel::pg::Pg> for SealedBytea<$class> {
                fn to_sql<'bytes>(
                    &'bytes self,
                    out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
                ) -> diesel::serialize::Result {
                    diesel::serialize::ToSql::<diesel::sql_types::Binary, diesel::pg::Pg>::to_sql(
                        self.0.as_slice(),
                        &mut out.reborrow(),
                    )
                }
            }

            impl diesel::deserialize::FromSql<$sql, diesel::pg::Pg> for SealedBytea<$class> {
                fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
                    let bytes: Vec<u8> = diesel::deserialize::FromSql::<
                        diesel::sql_types::Binary,
                        diesel::pg::Pg,
                    >::from_sql(bytes)?;
                    Self::try_from(bytes)
                        .map_err(|error| format!(concat!("a ", $domain, " that {}"), error).into())
                }
            }
        )+
    };
}

sealed_columns! {
    seal::Sensitive: crate::schema::sql_types::SealedSensitive, "sealed_sensitive";
    seal::Regular: crate::schema::sql_types::SealedRegular, "sealed_regular";
    seal::Totp: crate::schema::sql_types::SealedTotp, "sealed_totp";
    seal::AdminLog: crate::schema::sql_types::SealedAdminLog, "sealed_admin_log";
}

#[derive(
    Debug, Clone, PartialEq, diesel::expression::AsExpression, diesel::deserialize::FromSqlRow,
)]
#[diesel(sql_type = crate::schema::sql_types::BlindIndex)]
pub struct BlindIndex([u8; blind_index::TAG_BYTES]);

impl std::ops::Deref for BlindIndex {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[derive(Debug, PartialEq)]
pub struct BlindIndexError(pub usize);

impl std::fmt::Display for BlindIndexError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self(bytes) = self;
        write!(formatter, "is {bytes} bytes, where a tag is {}", blind_index::TAG_BYTES)
    }
}

impl std::error::Error for BlindIndexError {}

impl TryFrom<Vec<u8>> for BlindIndex {
    type Error = BlindIndexError;

    fn try_from(bytes: Vec<u8>) -> Result<Self, Self::Error> {
        let tag = <[u8; blind_index::TAG_BYTES]>::try_from(bytes.as_slice());
        tag.map(Self).map_err(|_| BlindIndexError(bytes.len()))
    }
}

impl<T: blind_index::Tag> From<&T> for BlindIndex {
    fn from(tag: &T) -> Self {
        Self(*tag.as_bytes())
    }
}

impl diesel::serialize::ToSql<crate::schema::sql_types::BlindIndex, diesel::pg::Pg> for BlindIndex {
    fn to_sql<'bytes>(
        &'bytes self,
        out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
    ) -> diesel::serialize::Result {
        diesel::serialize::ToSql::<diesel::sql_types::Binary, diesel::pg::Pg>::to_sql(
            self.0.as_slice(),
            &mut out.reborrow(),
        )
    }
}

impl diesel::deserialize::FromSql<crate::schema::sql_types::BlindIndex, diesel::pg::Pg>
    for BlindIndex
{
    fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
        let bytes: Vec<u8> = diesel::deserialize::FromSql::<
            diesel::sql_types::Binary,
            diesel::pg::Pg,
        >::from_sql(bytes)?;
        Self::try_from(bytes).map_err(|error| format!("a blind_index that {error}").into())
    }
}

#[cfg(test)]
mod tests {
    use blind_index::Tag as _;
    use seal::Open as _;
    use seal::Seal as _;
    #[test]
    fn takes_any_bytes_but_none() {
        for bytes in [&[0][..], &[1], &[0, 0], &[0xff, 0, 0x7f]] {
            let taken = crate::types::bytea::NonEmptyBytea::try_from(bytes.to_vec()).unwrap();

            assert_eq!(&*taken, bytes);
            assert_eq!(taken.into_vec(), bytes);
        }
        assert_eq!(
            crate::types::bytea::NonEmptyBytea::try_from(Vec::new()),
            Err(crate::types::bytea::NonEmptyByteaError)
        );
    }

    #[test]
    fn takes_more_than_an_id_a_nonce_and_a_tag_with_its_class_id_first() {
        type Sealed = crate::types::bytea::SealedBytea<seal::Sensitive>;

        let least = seal::OVERHEAD_BYTES + 1;
        let padded = |id: [u8; 2], length: usize| [&id[..], &vec![0xff; length - 2]].concat();
        for bytes in [padded([0, 1], least), padded([0, 1], least + 1)] {
            let taken = Sealed::try_from(bytes.clone()).unwrap();

            assert_eq!(&*taken, bytes.as_slice());
            assert_eq!(taken.into_vec(), bytes);
        }
        let short = Sealed::try_from(padded([0, 1], least - 1));
        assert_eq!(short, Err(crate::types::bytea::SealedByteaError::TooShort(least - 1)));
        assert_eq!(
            Sealed::try_from(Vec::new()),
            Err(crate::types::bytea::SealedByteaError::TooShort(0))
        );
        let text = Sealed::try_from(vec![b'1'; least]);
        assert_eq!(text, Err(crate::types::bytea::SealedByteaError::NoKeyId));
        for (id, found) in [([0, 2], 2), ([0, 0], 0), ([0, 0xff], 0xff)] {
            let refused = Sealed::try_from(padded(id, least));
            let other = crate::types::bytea::SealedByteaError::OtherClass {
                found,
                expected: seal::KeyId::Sensitive,
            };
            assert_eq!(refused, Err(other), "{id:?}");
        }
        let regular =
            crate::types::bytea::SealedBytea::<seal::Regular>::try_from(padded([0, 1], least))
                .unwrap_err();
        assert_eq!(
            regular,
            crate::types::bytea::SealedByteaError::OtherClass {
                found: 1,
                expected: seal::KeyId::Regular
            }
        );
        assert_eq!(regular.to_string(), "is of key id 1, where its class is Regular");
    }

    #[test]
    fn takes_a_ciphertext_of_each_class_as_it_is_and_opens_as_it() {
        let cipher = seal::testing::cipher();
        let (sensitive, regular): (
            seal::Ciphertext<seal::Sensitive>,
            seal::Ciphertext<seal::Regular>,
        ) = cipher.seal(&("a", "b")).unwrap();
        let stored = (
            crate::types::bytea::SealedBytea::from(&sensitive),
            crate::types::bytea::SealedBytea::from(&regular),
        );
        assert_eq!((&*stored.0, &*stored.1), (sensitive.as_bytes(), regular.as_bytes()));
        assert_eq!(stored.clone(), stored);
        let again: seal::Ciphertext<seal::Sensitive> = cipher.seal("a").unwrap();
        assert_ne!(crate::types::bytea::SealedBytea::from(&again), stored.0);
        let debugged = format!("SealedBytea(Sensitive, {:?})", sensitive.as_bytes());
        assert_eq!(format!("{:?}", stored.0), debugged);
        let opened: (String, String) = cipher.open(&stored).unwrap();
        assert_eq!(opened, ("a".to_owned(), "b".to_owned()));
    }

    #[test]
    fn takes_32_bytes_and_no_other_count() {
        for bytes in [vec![0; 32], (0..32).collect()] {
            assert_eq!(
                &*crate::types::bytea::BlindIndex::try_from(bytes.clone()).unwrap(),
                bytes.as_slice()
            );
        }
        for count in [0, 1, 31, 33, 64] {
            assert_eq!(
                crate::types::bytea::BlindIndex::try_from(vec![0; count]),
                Err(crate::types::bytea::BlindIndexError(count)),
                "{count}"
            );
        }
    }

    #[test]
    fn takes_a_tag_as_it_is() {
        let tag = blind_index::SampleSecretLowerBlindIndex::generate(
            &blind_index::testing::indexes(),
            "a",
        );
        assert_eq!(&*crate::types::bytea::BlindIndex::from(&tag), tag.as_bytes());
    }
}
