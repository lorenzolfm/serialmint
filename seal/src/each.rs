//! What [`crate::Seal::seal`] seals and [`crate::Open::open`] opens: one value, bytes or text, or
//! an `Option`, an array, a list or a tuple of them, nested as deep as a caller likes, in one call.
//! What comes back is of the same shape, so a caller destructures it as it destructures what went
//! in.
//!
//! Each value is a ciphertext of its own, under a nonce of its own and of a class of its own, and
//! never one ciphertext of the whole: so each is a `sealed_bytea` column of its own, a pair can
//! hold one `Sensitive` value beside one `Regular`, and no encoding of the pair becomes a format
//! that stored rows depend on. `None` seals to `None` and opens from it, so an optional column
//! holds `NULL` and no ciphertext, and never one of no bytes, which sealing refuses anyway.
//!
//! The first value that fails fails the whole call, with its own error, and seals or opens none
//! after it. What the values before it opened to is wiped, as the caller never gets it.
//!
//! The class of each value is a type: the [`Ciphertext`] that it seals to, and the ciphertext that
//! it opens from. So a value of one class doesn't compile where another's is taken:
//!
//! ```compile_fail,E0308
//! use seal::{Ciphertext, Regular, Seal, SealError, Sensitive};
//!
//! fn seal(cipher: &impl Seal) -> Result<(Ciphertext<Sensitive>, Ciphertext<Regular>), SealError> {
//!     let (secret, note): (Ciphertext<Sensitive>, Ciphertext<Regular>) =
//!         cipher.seal(&("a secret", "a note"))?;
//!     Ok((note, secret))
//! }
//! ```
//!
//! where each in its place does, so the error above is about the class:
//!
//! ```
//! use seal::{Ciphertext, Regular, Seal, SealError, Sensitive};
//!
//! fn seal(cipher: &impl Seal) -> Result<(Ciphertext<Sensitive>, Ciphertext<Regular>), SealError> {
//!     let (secret, note): (Ciphertext<Sensitive>, Ciphertext<Regular>) =
//!         cipher.seal(&("a secret", "a note"))?;
//!     Ok((secret, note))
//! }
//! ```
//!
//! Bytes that are a ciphertext name their class only in what they hold, so they open as the class
//! that the caller names, and are refused there, with [`OpenError::OtherClass`], where they hold
//! another's.

use zeroize::{Zeroize, Zeroizing};

use crate::{Ciphertext, Class, Inside, Open, OpenError, Seal, SealError, key::ID_BYTES};

/// What [`crate::Seal::seal`] seals: bytes or text, a reference to it, and an `Option`, an array,
/// a list or a tuple of it. `S` is what it seals to, of the same shape, with a [`Ciphertext`] for
/// each bytes or text, whose class is the key that seals that one: so `(&str, Option<&[u8]>)`
/// seals to `(Ciphertext<Sensitive>, Option<Ciphertext<Regular>>)`, where the column of each says
/// which class it takes. A list, a slice or a `Vec`, seals to a `Vec`, of any of these: so a
/// `Vec<Option<&str>>`, the rows of a nullable column, seals to a `Vec<Option<Ciphertext<C>>>`.
pub trait Seals<S> {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<S, SealError>;
}

/// What [`crate::Open::open`] opens: a ciphertext, or bytes that are one, a reference to it, and an
/// `Option`, an array, a `Vec` or a tuple of them. `Classes` is the class that each is opened as,
/// in the shape of the tuples: a class where the value is one ciphertext, an `Option`, an array or
/// a `Vec` of them, and a tuple of one for each element of a tuple. A [`Ciphertext`] gives its
/// own, and so does a column that holds one of a class, so a caller names `Classes` only for
/// bytes. `O` is what it opens to, of the value's shape, with `Vec<u8>` or `String` for each
/// ciphertext.
pub trait Opens<Classes, O> {
    fn open_with(&self, cipher: &(impl Open + ?Sized)) -> Result<O, OpenError>;
}

impl<C: Class> Seals<Ciphertext<C>> for [u8] {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<Ciphertext<C>, SealError> {
        cipher.seal_bytes::<C>(self, Inside(()))
    }
}

/// A literal of bytes, `b"..."`, which is an array of them.
impl<C: Class, const N: usize> Seals<Ciphertext<C>> for [u8; N] {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<Ciphertext<C>, SealError> {
        cipher.seal_bytes::<C>(self, Inside(()))
    }
}

impl<C: Class> Seals<Ciphertext<C>> for Vec<u8> {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<Ciphertext<C>, SealError> {
        cipher.seal_bytes::<C>(self, Inside(()))
    }
}

impl<C: Class> Seals<Ciphertext<C>> for str {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<Ciphertext<C>, SealError> {
        cipher.seal_bytes::<C>(self.as_bytes(), Inside(()))
    }
}

impl<C: Class> Seals<Ciphertext<C>> for String {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<Ciphertext<C>, SealError> {
        cipher.seal_bytes::<C>(self.as_bytes(), Inside(()))
    }
}

impl<C: Class> Opens<C, Vec<u8>> for [u8] {
    fn open_with(&self, cipher: &(impl Open + ?Sized)) -> Result<Vec<u8>, OpenError> {
        cipher.open_bytes::<C>(self, Inside(()))
    }
}

/// Text, refused where it isn't UTF-8. The bytes that it refuses are wiped, as they are what was
/// sealed.
impl<C: Class> Opens<C, String> for [u8] {
    fn open_with(&self, cipher: &(impl Open + ?Sized)) -> Result<String, OpenError> {
        String::from_utf8(cipher.open_bytes::<C>(self, Inside(()))?).map_err(|error| {
            error.into_bytes().zeroize();
            OpenError::NotUtf8
        })
    }
}

/// As its own class, and no other. Only [`Seal::seal_bytes`] makes a `Ciphertext<C>`, under `C`'s
/// key, so one of another id is a bug here and not bytes from outside: it panics, where bytes of
/// another class are refused with [`OpenError::OtherClass`].
impl<C: Class, O> Opens<C, O> for Ciphertext<C>
where
    [u8]: Opens<C, O>,
{
    fn open_with(&self, cipher: &(impl Open + ?Sized)) -> Result<O, OpenError> {
        let bytes = self.as_bytes();
        assert_eq!(bytes[..ID_BYTES], C::ID.to_bytes(), "a Ciphertext<C> of another id than C's");
        <[u8] as Opens<C, O>>::open_with(bytes, cipher)
    }
}

impl<S, T: Seals<S> + ?Sized> Seals<S> for &T {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<S, SealError> {
        (**self).seal_with(cipher)
    }
}

impl<Classes, O, T: Opens<Classes, O> + ?Sized> Opens<Classes, O> for &T {
    fn open_with(&self, cipher: &(impl Open + ?Sized)) -> Result<O, OpenError> {
        (**self).open_with(cipher)
    }
}

/// `None` seals to `None`, with no ciphertext.
impl<S, T: Seals<S>> Seals<Option<S>> for Option<T> {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<Option<S>, SealError> {
        self.as_ref().map(|plaintext| plaintext.seal_with(cipher)).transpose()
    }
}

/// `None` opens to `None`.
impl<Classes, O, T: Opens<Classes, O>> Opens<Classes, Option<O>> for Option<T> {
    fn open_with(&self, cipher: &(impl Open + ?Sized)) -> Result<Option<O>, OpenError> {
        self.as_ref().map(|sealed| sealed.open_with(cipher)).transpose()
    }
}

/// Each element in turn, each under the one class, and each with a nonce of its own.
impl<S, T: Seals<S>> Seals<Vec<S>> for [T] {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<Vec<S>, SealError> {
        self.iter().map(|plaintext| plaintext.seal_with(cipher)).collect()
    }
}

/// As a slice of them.
impl<S, T: Seals<S>> Seals<Vec<S>> for Vec<T> {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<Vec<S>, SealError> {
        self.as_slice().seal_with(cipher)
    }
}

/// As a slice of them, into an array of as many.
impl<S, T: Seals<S>, const N: usize> Seals<[S; N]> for [T; N] {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<[S; N], SealError> {
        self.as_slice().seal_with(cipher).map(array)
    }
}

/// Each element in turn, as the one class. Those that opened are wiped where a later one fails.
/// Of a `Vec` and not of a slice, as a slice of bytes is one ciphertext.
impl<Classes, O: Zeroize, T: Opens<Classes, O>> Opens<Classes, Vec<O>> for Vec<T> {
    fn open_with(&self, cipher: &(impl Open + ?Sized)) -> Result<Vec<O>, OpenError> {
        opened(self, cipher)
    }
}

/// As a `Vec` of them opens, into an array of as many.
impl<Classes, O: Zeroize, T: Opens<Classes, O>, const N: usize> Opens<Classes, [O; N]> for [T; N] {
    fn open_with(&self, cipher: &(impl Open + ?Sized)) -> Result<[O; N], OpenError> {
        opened(self, cipher).map(array)
    }
}

/// What each of `sealed` opens to, in turn, as the one class, wiped where a later one fails.
fn opened<Classes, O: Zeroize, T: Opens<Classes, O>>(
    sealed: &[T],
    cipher: &(impl Open + ?Sized),
) -> Result<Vec<O>, OpenError> {
    let mut elements = Zeroizing::new(Vec::with_capacity(sealed.len()));
    for element in sealed {
        elements.push(element.open_with(cipher)?);
    }
    // Out of the wipe, with what each holds: what is left behind is the empty one.
    Ok(std::mem::take(&mut *elements))
}

/// `elements` as the array that they were made from, one for each element of it.
fn array<T, const N: usize>(elements: Vec<T>) -> [T; N] {
    let length = elements.len();
    elements.try_into().unwrap_or_else(|_| unreachable!("{length} elements, where {N} were made"))
}

/// What one element opened to, out of the wipe that holds it until each after it has opened too.
fn take_opened<O: Zeroize>(opened: &mut Zeroizing<Option<O>>) -> O {
    opened.take().unwrap_or_else(|| unreachable!("each element is taken once"))
}

/// A tuple of each arity from 2 to 4, element by element, each of its own class, in the order of
/// the tuple. A macro, as no one impl takes a tuple of any arity. Each element that opens is held
/// in a wipe of its own until the last has opened, so that a later one that fails wipes it.
macro_rules! tuples {
    ($(($($element:ident $out:ident $class:ident $opened:ident $index:tt),+))+) => {
        $(
            impl<$($element: Seals<$out>, $out),+> Seals<($($out,)+)> for ($($element,)+) {
                fn seal_with(
                    &self,
                    cipher: &(impl Seal + ?Sized),
                ) -> Result<($($out,)+), SealError> {
                    Ok(($(self.$index.seal_with(cipher)?,)+))
                }
            }

            impl<$($element: Opens<$class, $out>, $class, $out: Zeroize),+>
                Opens<($($class,)+), ($($out,)+)> for ($($element,)+)
            {
                fn open_with(
                    &self,
                    cipher: &(impl Open + ?Sized),
                ) -> Result<($($out,)+), OpenError> {
                    $(let mut $opened = Zeroizing::new(Some(self.$index.open_with(cipher)?));)+
                    Ok(($(take_opened(&mut $opened),)+))
                }
            }
        )+
    };
}

tuples! {
    (A OA ClassA a 0, B OB ClassB b 1)
    (A OA ClassA a 0, B OB ClassB b 1, C OC ClassC c 2)
    (A OA ClassA a 0, B OB ClassB b 1, C OC ClassC c 2, D OD ClassD d 3)
}
