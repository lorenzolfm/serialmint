use zeroize::{Zeroize, Zeroizing};

use crate::{Ciphertext, Class, Inside, Open, OpenError, Seal, SealError, key::ID_BYTES};

pub trait Seals<S> {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<S, SealError>;
}

pub trait Opens<Classes, O> {
    fn open_with(&self, cipher: &(impl Open + ?Sized)) -> Result<O, OpenError>;
}

impl<C: Class> Seals<Ciphertext<C>> for [u8] {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<Ciphertext<C>, SealError> {
        cipher.seal_bytes::<C>(self, Inside(()))
    }
}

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

impl<C: Class> Opens<C, String> for [u8] {
    fn open_with(&self, cipher: &(impl Open + ?Sized)) -> Result<String, OpenError> {
        String::from_utf8(cipher.open_bytes::<C>(self, Inside(()))?).map_err(|error| {
            error.into_bytes().zeroize();
            OpenError::NotUtf8
        })
    }
}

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

impl<S, T: Seals<S>> Seals<Option<S>> for Option<T> {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<Option<S>, SealError> {
        self.as_ref().map(|plaintext| plaintext.seal_with(cipher)).transpose()
    }
}

impl<Classes, O, T: Opens<Classes, O>> Opens<Classes, Option<O>> for Option<T> {
    fn open_with(&self, cipher: &(impl Open + ?Sized)) -> Result<Option<O>, OpenError> {
        self.as_ref().map(|sealed| sealed.open_with(cipher)).transpose()
    }
}

impl<S, T: Seals<S>> Seals<Vec<S>> for [T] {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<Vec<S>, SealError> {
        self.iter().map(|plaintext| plaintext.seal_with(cipher)).collect()
    }
}

impl<S, T: Seals<S>> Seals<Vec<S>> for Vec<T> {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<Vec<S>, SealError> {
        self.as_slice().seal_with(cipher)
    }
}

impl<S, T: Seals<S>, const N: usize> Seals<[S; N]> for [T; N] {
    fn seal_with(&self, cipher: &(impl Seal + ?Sized)) -> Result<[S; N], SealError> {
        self.as_slice().seal_with(cipher).map(array)
    }
}

impl<Classes, O: Zeroize, T: Opens<Classes, O>> Opens<Classes, Vec<O>> for Vec<T> {
    fn open_with(&self, cipher: &(impl Open + ?Sized)) -> Result<Vec<O>, OpenError> {
        opened(self, cipher)
    }
}

impl<Classes, O: Zeroize, T: Opens<Classes, O>, const N: usize> Opens<Classes, [O; N]> for [T; N] {
    fn open_with(&self, cipher: &(impl Open + ?Sized)) -> Result<[O; N], OpenError> {
        opened(self, cipher).map(array)
    }
}

fn opened<Classes, O: Zeroize, T: Opens<Classes, O>>(
    sealed: &[T],
    cipher: &(impl Open + ?Sized),
) -> Result<Vec<O>, OpenError> {
    let mut elements = Zeroizing::new(Vec::with_capacity(sealed.len()));
    for element in sealed {
        elements.push(element.open_with(cipher)?);
    }
    Ok(std::mem::take(&mut *elements))
}

fn array<T, const N: usize>(elements: Vec<T>) -> [T; N] {
    let length = elements.len();
    elements.try_into().unwrap_or_else(|_| unreachable!("{length} elements, where {N} were made"))
}

fn take_opened<O: Zeroize>(opened: &mut Zeroizing<Option<O>>) -> O {
    opened.take().unwrap_or_else(|| unreachable!("each element is taken once"))
}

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
