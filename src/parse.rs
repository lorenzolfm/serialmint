//! The one way that a handler of either transport turns a wire's raw value into a type that holds
//! its rule: `parse!` on the field, which is [`parse_field`] with the field's own name. Its error,
//! a [`FieldError`], becomes each transport's refusal through `?`: `INVALID_ARGUMENT` in gRPC and
//! 422 in REST. The same call takes a field that is always there and one that the wire makes an
//! `Option`, such as an `optional` scalar in protobuf or a key that JSON may leave out, as
//! [`FromWire`] has an impl for `Option<T>` over each `T`'s:
//!
//! ```ignore
//! let proto::CreateSampleRequest { positive_integer, .. } = request;
//! let positive_integer: PositiveInteger = parse!(positive_integer)?; // an `int32`
//! let nickname: Option<NonEmptyText> = parse!(nickname)?; // an `optional string`
//! ```
//!
//! An absent field is `None`, and a present one is parsed as the field would be, so it is refused
//! just the same. A field that a rule needs present and the wire can't, such as a message, is
//! `parse!(field)?.ok_or_else(..)`, with what to say when it's absent.

use std::fmt;

use database::types::{
    NonEmptyBytea, NonEmptyText, NonNegativeBigint, NonNegativeInteger, NonNegativeSmallint,
    PositiveBigint, PositiveInteger, PositiveSmallint, Tautology, Uuidv7,
};
use scaffold::features::samples::PageSize;
use uuid::Uuid;

/// A type from the value that the wire sends it as, `W`. The error says what is wrong with the
/// value, and follows the field's name in the client's error: `positive_integer` `is not positive`.
pub(crate) trait FromWire<W>: Sized {
    fn from_wire(wire: W) -> Result<Self, String>;
}

/// A field whose value breaks its type's rule: its name, and what is wrong with the value.
#[derive(Debug)]
pub(crate) struct FieldError {
    field: &'static str,
    error: String,
}

/// What a client reads: the field's name, then what is wrong, as in `positive_integer is not
/// positive`.
impl fmt::Display for FieldError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {}", self.field, self.error)
    }
}

/// `field`'s value as `T`, or the error that names the field. `parse!` calls it with the field's
/// name, so the two can't differ.
pub(crate) fn parse_field<W, T: FromWire<W>>(
    field: &'static str,
    wire: W,
) -> Result<T, FieldError> {
    T::from_wire(wire).map_err(|error| FieldError { field, error })
}

/// [`parse_field`] on a binding that has the field's name, as destructuring the message makes one.
macro_rules! parse {
    ($field:ident) => {
        $crate::parse::parse_field(stringify!($field), $field)
    };
}
pub(crate) use parse;

/// Absent is `None`, and present is what the field would be.
impl<W, T: FromWire<W>> FromWire<Option<W>> for Option<T> {
    fn from_wire(wire: Option<W>) -> Result<Self, String> {
        wire.map(T::from_wire).transpose()
    }
}

/// A type whose `TryFrom` takes the wire's type as it is.
macro_rules! from_wire {
    ($($type:ty: $wire:ty),+ $(,)?) => {
        $(
            impl FromWire<$wire> for $type {
                fn from_wire(wire: $wire) -> Result<Self, String> {
                    Self::try_from(wire).map_err(|error| error.to_string())
                }
            }
        )+
    };
}

from_wire! {
    NonEmptyText: String,
    NonEmptyBytea: Vec<u8>,
    PositiveInteger: i32,
    PositiveBigint: i64,
    NonNegativeInteger: i32,
    NonNegativeBigint: i64,
    Tautology: bool,
    PageSize: u32,
}

/// A smallint's domain, from the 32-bit integer that the wire sends it as, as neither protobuf nor
/// JSON has a 16-bit one. What doesn't fit a smallint is refused first, as Postgres would refuse it
/// as out of range.
macro_rules! from_wire_smallint {
    ($($type:ty),+ $(,)?) => {
        $(
            impl FromWire<i32> for $type {
                fn from_wire(wire: i32) -> Result<Self, String> {
                    let value = i16::try_from(wire)
                        .map_err(|_| "is out of a smallint's range".to_owned())?;
                    Self::try_from(value).map_err(|error| error.to_string())
                }
            }
        )+
    };
}

from_wire_smallint!(PositiveSmallint, NonNegativeSmallint);

/// From the text that the wire sends a uuid as, as neither protobuf nor JSON has a uuid. Any form
/// that both the uuid crate and Postgres read: hyphenated, plain or braced, in either case.
impl FromWire<String> for Uuidv7 {
    fn from_wire(wire: String) -> Result<Self, String> {
        let uuid = Uuid::try_parse(&wire).map_err(|_| "is not a uuid".to_owned())?;
        Self::try_from(uuid).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use database::types::{NonEmptyText, PositiveInteger, PositiveSmallint};

    fn refusal<T: std::fmt::Debug>(parsed: Result<T, super::FieldError>) -> String {
        parsed.unwrap_err().to_string()
    }

    #[test]
    fn a_field_is_its_type_or_an_error_naming_it() {
        let positive_integer = 1;
        let parsed: PositiveInteger = parse!(positive_integer).unwrap();
        assert_eq!(*parsed, 1);

        let positive_integer = 0;
        assert_eq!(
            refusal::<PositiveInteger>(parse!(positive_integer)),
            "positive_integer is not positive"
        );
    }

    /// The same call, on the `Option` that the wire makes of a field that may be absent.
    #[test]
    fn an_optional_field_is_none_absent_and_parsed_as_the_field_present() {
        let nickname: Option<String> = None;
        let parsed: Option<NonEmptyText> = parse!(nickname).unwrap();
        assert_eq!(parsed, None);

        let nickname = Some("a".to_owned());
        let parsed: Option<NonEmptyText> = parse!(nickname).unwrap();
        assert_eq!(parsed.as_deref(), Some("a"));

        let nickname = Some(String::new());
        assert_eq!(refusal::<Option<NonEmptyText>>(parse!(nickname)), "nickname is empty");

        // Through the narrowing too: present and out of a smallint's range is refused.
        let rank = Some(32768);
        let refused = refusal::<Option<PositiveSmallint>>(parse!(rank));
        assert_eq!(refused, "rank is out of a smallint's range");
    }
}
