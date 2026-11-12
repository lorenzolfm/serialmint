//! Bytes that the store limits.

use std::{fmt, marker::PhantomData, ops::Deref};

use diesel::{
    deserialize::{self, FromSql, FromSqlRow},
    expression::AsExpression,
    pg::{Pg, PgValue},
    serialize::{self, Output, ToSql},
    sql_types::Binary,
};

use crate::schema::sql_types;

/// Bytes, at least one, the `non_empty_bytea` domain. Any byte, NUL too, as a bytea holds every
/// byte, where [`super::NonEmptyText`] has to refuse a NUL.
///
/// The column takes this and no raw bytes:
///
/// ```compile_fail,E0277
/// use database::{prelude::*, schema::samples};
///
/// let _ = samples::non_empty_bytea.eq(vec![1_u8]);
/// ```
///
/// [`TryFrom`] is the only way to one, as the field is private:
///
/// ```compile_fail,E0423
/// let _ = database::types::NonEmptyBytea(Vec::new());
/// ```
#[derive(Debug, Clone, PartialEq, AsExpression, FromSqlRow)]
#[diesel(sql_type = sql_types::NonEmptyBytea)]
pub struct NonEmptyBytea(Vec<u8>);

impl Deref for NonEmptyBytea {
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

/// Why bytes aren't a [`NonEmptyBytea`]: there are none.
#[derive(Debug, PartialEq)]
pub struct NonEmptyByteaError;

impl fmt::Display for NonEmptyByteaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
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

impl ToSql<sql_types::NonEmptyBytea, Pg> for NonEmptyBytea {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Binary, Pg>::to_sql(self.0.as_slice(), &mut out.reborrow())
    }
}

/// A row that breaks the rule fails to decode, and is never a `NonEmptyBytea` that holds it.
impl FromSql<sql_types::NonEmptyBytea, Pg> for NonEmptyBytea {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        let bytes: Vec<u8> = FromSql::<Binary, Pg>::from_sql(bytes)?;
        Self::try_from(bytes).map_err(|error| format!("a non_empty_bytea that {error}").into())
    }
}

/// Bytes in the shape of a ciphertext of class `C`, the domain of that class: more than the
/// [`seal::OVERHEAD_BYTES`] of an id, a nonce and a tag, and `C`'s id first. Every id starts with a
/// NUL, and no text does, so a value written in the clear is refused, though bytes of that shape
/// that no key sealed aren't: only a `seal::Open` tells.
///
/// `C` is the class of the column, as its SQL type is: `sealed_sensitive` prints as
/// `SealedSensitive`, which only a `SealedBytea<Sensitive>` reads and writes. So a caller names no
/// class to open one, and a row of another class fails to be written, by the domain, and to
/// decode, by [`TryFrom`].
///
/// A column of sealed values is written from a [`seal::Ciphertext`] of its class, with [`From`],
/// and so holds what a cipher sealed. [`TryFrom`] is for what a row gives back, which can be
/// anything that the domain lets through.
///
/// The column takes this and no raw bytes:
///
/// ```compile_fail,E0277
/// use database::{prelude::*, schema::samples};
///
/// let _ = samples::secret.eq(vec![0_u8; 31]);
/// ```
///
/// nor one of another class, to write:
///
/// ```compile_fail,E0277
/// use database::{WriteConnection, prelude::*, schema::samples, types::SealedBytea};
///
/// async fn note(connection: &mut WriteConnection<'_>, sealed: SealedBytea<seal::Sensitive>) {
///     let set = samples::note.eq(sealed);
///     let _ = diesel::update(samples::table).set(set).execute_one(connection).await;
/// }
/// ```
///
/// or to read:
///
/// ```compile_fail,E0277
/// use database::{ReadConnection, prelude::*, schema::samples, types::SealedBytea};
///
/// async fn note(connection: &mut ReadConnection<'_>) {
///     let note = samples::table.select(samples::note);
///     let _ = note.load_one::<Option<SealedBytea<seal::Sensitive>>>(connection).await;
/// }
/// ```
///
/// where its own class does, so the errors above are about the class:
///
/// ```
/// use database::{
///     ReadConnection, WriteConnection, prelude::*, schema::samples, types::SealedBytea,
/// };
///
/// async fn write(connection: &mut WriteConnection<'_>, sealed: SealedBytea<seal::Regular>) {
///     let set = samples::note.eq(sealed);
///     let _ = diesel::update(samples::table).set(set).execute_one(connection).await;
/// }
///
/// async fn read(connection: &mut ReadConnection<'_>) {
///     let note = samples::table.select(samples::note);
///     let _ = note.load_one::<Option<SealedBytea<seal::Regular>>>(connection).await;
/// }
/// ```
///
/// and the fields are private:
///
/// ```compile_fail,E0423
/// let _ = database::types::SealedBytea::<seal::Sensitive>(Vec::new(), std::marker::PhantomData);
/// ```
///
/// Each class's domain is named in the derive below, which lets a value of any class stand in an
/// expression of either, so `samples::note.eq(sealed)` compiles whatever its class. Only
/// `sealed_columns!` gives a class its [`ToSql`] and [`FromSql`], of its own domain alone, so the
/// statement that writes or reads one of another class fails to compile, as above. The derive
/// can't take the SQL type from `C`: its impls for that type and for its `Nullable` would conflict.
#[derive(AsExpression, FromSqlRow)]
#[diesel(sql_type = sql_types::SealedSensitive)]
#[diesel(sql_type = sql_types::SealedRegular)]
pub struct SealedBytea<C: seal::Class>(Vec<u8>, PhantomData<fn() -> C>);

// `Debug`, `Clone` and `PartialEq` written out, as a derive would ask the same of `C`, which is a
// type and not a value.
impl<C: seal::Class> fmt::Debug for SealedBytea<C> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("SealedBytea").field(&C::ID).field(&self.0).finish()
    }
}

impl<C: seal::Class> Clone for SealedBytea<C> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), PhantomData)
    }
}

impl<C: seal::Class> PartialEq for SealedBytea<C> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<C: seal::Class> Deref for SealedBytea<C> {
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

    /// The domain's rule, `sealed_bytea`'s and then its class's: the length first, so that bytes
    /// of none have no first byte to read.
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

/// Why bytes aren't a [`SealedBytea`].
#[derive(Debug, PartialEq)]
pub enum SealedByteaError {
    /// This many bytes, no more than an id, a nonce and a tag, so with nothing sealed.
    TooShort(usize),
    /// A first byte that no key's id starts with, as text in the clear has.
    NoKeyId,
    /// An id that isn't the column's class's: a value under a key that isn't its own, or of no
    /// class at all.
    OtherClass { found: u16, expected: seal::KeyId },
}

impl fmt::Display for SealedByteaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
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
        Ok(Self(bytes, PhantomData))
    }
}

/// What a column of sealed values is written with, of the column's class.
impl<C: seal::Class> From<&seal::Ciphertext<C>> for SealedBytea<C> {
    fn from(ciphertext: &seal::Ciphertext<C>) -> Self {
        let bytes = ciphertext.as_bytes();
        // What `seal` makes holds the rule, which is what this relies on.
        assert_eq!(Self::rule(bytes), Ok(()), "{} bytes", bytes.len());
        Self(bytes.to_vec(), PhantomData)
    }
}

/// What a row gives back opens as its bytes do, as its class, in `seal::Open::open`'s one call:
/// so an `Option<SealedBytea<C>>`, a nullable column's, opens to an `Option` of what it sealed, and
/// a row's columns open together, as a tuple of them, with no class named. Its id is its class's,
/// as [`TryFrom`] holds it, so it is never refused as of another class.
impl<C: seal::Class, O> seal::Opens<C, O> for SealedBytea<C>
where
    [u8]: seal::Opens<C, O>,
{
    fn open_with(&self, cipher: &(impl seal::Open + ?Sized)) -> Result<O, seal::OpenError> {
        <[u8] as seal::Opens<C, O>>::open_with(&self.0, cipher)
    }
}

/// Each class's [`ToSql`] and [`FromSql`], of its own domain alone. A class added fails to compile
/// as a column until it is here, with a domain of its own.
macro_rules! sealed_columns {
    ($($class:ty: $sql:ty, $domain:literal;)+) => {
        $(
            impl ToSql<$sql, Pg> for SealedBytea<$class> {
                fn to_sql<'bytes>(
                    &'bytes self,
                    out: &mut Output<'bytes, '_, Pg>,
                ) -> serialize::Result {
                    ToSql::<Binary, Pg>::to_sql(self.0.as_slice(), &mut out.reborrow())
                }
            }

            /// A row that breaks the rule, its class's id too, fails to decode, and is never a
            /// `SealedBytea` that holds it.
            impl FromSql<$sql, Pg> for SealedBytea<$class> {
                fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
                    let bytes: Vec<u8> = FromSql::<Binary, Pg>::from_sql(bytes)?;
                    Self::try_from(bytes)
                        .map_err(|error| format!(concat!("a ", $domain, " that {}"), error).into())
                }
            }
        )+
    };
}

sealed_columns! {
    seal::Sensitive: sql_types::SealedSensitive, "sealed_sensitive";
    seal::Regular: sql_types::SealedRegular, "sealed_regular";
}

/// A blind index's tag, the `blind_index` domain: exactly the [`blind_index::TAG_BYTES`] of an
/// HMAC-SHA256, so a short one is refused, and so is a ciphertext, which is always longer. Bytes of
/// that length that no key made aren't, as only the key tells.
///
/// A column of tags is written from a [`blind_index::Tag`], with [`From`], and so holds what an
/// index made. [`TryFrom`] is for what a row gives back, which can be anything that the domain lets
/// through. Each column's own query takes the tag type of its index, so a tag of another index
/// doesn't compile there.
///
/// The column takes this and no raw bytes:
///
/// ```compile_fail,E0277
/// use database::{prelude::*, schema::samples};
///
/// let _ = samples::secret_blind_index.eq([0_u8; 32]);
/// ```
///
/// and the field is private:
///
/// ```compile_fail,E0423
/// let _ = database::types::BlindIndex([0; 32]);
/// ```
#[derive(Debug, Clone, PartialEq, AsExpression, FromSqlRow)]
#[diesel(sql_type = sql_types::BlindIndex)]
pub struct BlindIndex([u8; blind_index::TAG_BYTES]);

impl Deref for BlindIndex {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Why bytes aren't a [`BlindIndex`]: there are this many, which isn't 32.
#[derive(Debug, PartialEq)]
pub struct BlindIndexError(pub usize);

impl fmt::Display for BlindIndexError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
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

/// What a column of tags is written with, of any index: the column's own query says which it
/// takes.
impl<T: blind_index::Tag> From<&T> for BlindIndex {
    fn from(tag: &T) -> Self {
        Self(*tag.as_bytes())
    }
}

impl ToSql<sql_types::BlindIndex, Pg> for BlindIndex {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Binary, Pg>::to_sql(self.0.as_slice(), &mut out.reborrow())
    }
}

/// A row that breaks the rule fails to decode, and is never a `BlindIndex` that holds it.
impl FromSql<sql_types::BlindIndex, Pg> for BlindIndex {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        let bytes: Vec<u8> = FromSql::<Binary, Pg>::from_sql(bytes)?;
        Self::try_from(bytes).map_err(|error| format!("a blind_index that {error}").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_any_bytes_but_none() {
        for bytes in [&[0][..], &[1], &[0, 0], &[0xff, 0, 0x7f]] {
            let taken = NonEmptyBytea::try_from(bytes.to_vec()).unwrap();

            assert_eq!(&*taken, bytes);
            assert_eq!(taken.into_vec(), bytes);
        }
        assert_eq!(NonEmptyBytea::try_from(Vec::new()), Err(NonEmptyByteaError));
    }

    /// The fewest bytes that hold something sealed, its class's id first, and the edges either
    /// side: one fewer, a first byte that no id has, and the id of each other class, or of none.
    #[test]
    fn takes_more_than_an_id_a_nonce_and_a_tag_with_its_class_id_first() {
        type Sealed = SealedBytea<seal::Sensitive>;

        let least = seal::OVERHEAD_BYTES + 1;
        let of = |id: [u8; 2], length: usize| [&id[..], &vec![0xff; length - 2]].concat();
        for bytes in [of([0, 1], least), of([0, 1], least + 1)] {
            let taken = Sealed::try_from(bytes.clone()).unwrap();

            assert_eq!(&*taken, bytes.as_slice());
            assert_eq!(taken.into_vec(), bytes);
        }
        let short = Sealed::try_from(of([0, 1], least - 1));
        assert_eq!(short, Err(SealedByteaError::TooShort(least - 1)));
        assert_eq!(Sealed::try_from(Vec::new()), Err(SealedByteaError::TooShort(0)));
        let text = Sealed::try_from(vec![b'1'; least]);
        assert_eq!(text, Err(SealedByteaError::NoKeyId));
        for (id, found) in [([0, 2], 2), ([0, 0], 0), ([0, 0xff], 0xff)] {
            let refused = Sealed::try_from(of(id, least));
            let other = SealedByteaError::OtherClass { found, expected: seal::KeyId::Sensitive };
            assert_eq!(refused, Err(other), "{id:?}");
        }
        let regular = SealedBytea::<seal::Regular>::try_from(of([0, 1], least)).unwrap_err();
        assert_eq!(
            regular,
            SealedByteaError::OtherClass { found: 1, expected: seal::KeyId::Regular }
        );
        assert_eq!(regular.to_string(), "is of key id 1, where its class is Regular");
    }

    /// A ciphertext of each class as it is, which opens as that class, with none named, and
    /// debugs as it beside its bytes. Two of one value differ, as their nonces do.
    #[test]
    fn takes_a_ciphertext_of_each_class_as_it_is_and_opens_as_it() {
        use seal::{Ciphertext, Open, Regular, Seal, Sensitive};

        let cipher = seal::testing::cipher();
        let (sensitive, regular): (Ciphertext<Sensitive>, Ciphertext<Regular>) =
            cipher.seal(&("a", "b")).unwrap();
        let stored = (SealedBytea::from(&sensitive), SealedBytea::from(&regular));
        assert_eq!((&*stored.0, &*stored.1), (sensitive.as_bytes(), regular.as_bytes()));
        assert_eq!(stored.clone(), stored);
        let again: Ciphertext<Sensitive> = cipher.seal("a").unwrap();
        assert_ne!(SealedBytea::from(&again), stored.0);
        let debugged = format!("SealedBytea(Sensitive, {:?})", sensitive.as_bytes());
        assert_eq!(format!("{:?}", stored.0), debugged);
        let opened: (String, String) = cipher.open(&stored).unwrap();
        assert_eq!(opened, ("a".to_owned(), "b".to_owned()));
    }

    /// Exactly 32 bytes, of any value, and the edges either side.
    #[test]
    fn takes_32_bytes_and_no_other_count() {
        for bytes in [vec![0; 32], (0..32).collect()] {
            assert_eq!(&*BlindIndex::try_from(bytes.clone()).unwrap(), bytes.as_slice());
        }
        for count in [0, 1, 31, 33, 64] {
            assert_eq!(
                BlindIndex::try_from(vec![0; count]),
                Err(BlindIndexError(count)),
                "{count}"
            );
        }
    }

    #[test]
    fn takes_a_tag_as_it_is() {
        use blind_index::{SampleSecretLowerBlindIndex, Tag};

        let tag = SampleSecretLowerBlindIndex::generate(&blind_index::testing::indexes(), "a");
        assert_eq!(&*BlindIndex::from(&tag), tag.as_bytes());
    }
}
