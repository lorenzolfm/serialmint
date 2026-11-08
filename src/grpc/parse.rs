//! The one way that a handler turns a wire's raw value into a type that holds its rule: `parse!`
//! on the field, which is [`parse_field`] with the field's own name. The same call takes a field
//! that is always there and a field that protobuf makes an `Option`, such as an `optional` scalar
//! or a message, as [`FromWire`] has an impl for `Option<T>` over each `T`'s:
//!
//! ```ignore
//! let proto::CreateSampleRequest { pos_int, .. } = request;
//! let pos_int: PosInt = parse!(pos_int)?; // an `int32`
//! let nickname: Option<NonEmptyText> = parse!(nickname)?; // an `optional string`
//! ```
//!
//! An absent field is `None`, and a present one is parsed as the field would be, so it is refused
//! just the same. A field that a rule needs present and protobuf can't, such as a message, is
//! `parse!(field)?.ok_or_else(..)`, with what to say when it's absent.

use db::types::{
    NonEmptyBytea, NonEmptyText, NonNegBigint, NonNegInt, NonNegSmallint, PosBigint, PosInt,
    PosSmallint, Tautology, Uuidv7,
};
use tonic::Status;
use uuid::Uuid;

/// A type from the value that the wire sends it as, `W`. The error says what is wrong with the
/// value, and follows the field's name in the client's error: `pos_int` `is not positive`.
pub(crate) trait FromWire<W>: Sized {
    fn from_wire(wire: W) -> Result<Self, String>;
}

/// `field`'s value as `T`, or `INVALID_ARGUMENT`, naming the field. `parse!` calls it with the
/// field's name, so the two can't differ.
pub(crate) fn parse_field<W, T: FromWire<W>>(field: &str, wire: W) -> Result<T, Status> {
    T::from_wire(wire).map_err(|error| Status::invalid_argument(format!("{field} {error}")))
}

/// [`parse_field`] on a binding that has the field's name, as destructuring the message makes one.
macro_rules! parse {
    ($field:ident) => {
        $crate::grpc::parse::parse_field(stringify!($field), $field)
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
    PosInt: i32,
    PosBigint: i64,
    NonNegInt: i32,
    NonNegBigint: i64,
    Tautology: bool,
}

/// A smallint's domain, from the `int32` that protobuf sends it as, as it has no 16-bit integer.
/// What doesn't fit a smallint is refused first, as Postgres would refuse it as out of range.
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

from_wire_smallint!(PosSmallint, NonNegSmallint);

/// From the text that protobuf sends a uuid as, as it has no uuid. Any form that both the uuid
/// crate and Postgres read: hyphenated, plain or braced, in either case.
impl FromWire<String> for Uuidv7 {
    fn from_wire(wire: String) -> Result<Self, String> {
        let uuid = Uuid::try_parse(&wire).map_err(|_| "is not a uuid".to_owned())?;
        Self::try_from(uuid).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use db::types::{NonEmptyText, PosInt, PosSmallint};
    use tonic::Code;

    fn refusal<T: std::fmt::Debug>(parsed: Result<T, tonic::Status>) -> (Code, String) {
        let status = parsed.unwrap_err();
        (status.code(), status.message().to_owned())
    }

    #[test]
    fn a_field_is_its_type_or_invalid_argument_naming_it() {
        let pos_int = 1;
        let parsed: PosInt = parse!(pos_int).unwrap();
        assert_eq!(*parsed, 1);

        let pos_int = 0;
        let refused = refusal::<PosInt>(parse!(pos_int));
        assert_eq!(refused, (Code::InvalidArgument, "pos_int is not positive".to_owned()));
    }

    /// The same call, on the `Option` that protobuf makes of an `optional` field.
    #[test]
    fn an_optional_field_is_none_absent_and_parsed_as_the_field_present() {
        let nickname: Option<String> = None;
        let parsed: Option<NonEmptyText> = parse!(nickname).unwrap();
        assert_eq!(parsed, None);

        let nickname = Some("a".to_owned());
        let parsed: Option<NonEmptyText> = parse!(nickname).unwrap();
        assert_eq!(parsed.as_deref(), Some("a"));

        let nickname = Some(String::new());
        let refused = refusal::<Option<NonEmptyText>>(parse!(nickname));
        assert_eq!(refused, (Code::InvalidArgument, "nickname is empty".to_owned()));

        // Through the narrowing too: present and out of a smallint's range is refused.
        let rank = Some(32768);
        let refused = refusal::<Option<PosSmallint>>(parse!(rank));
        let message = "rank is out of a smallint's range".to_owned();
        assert_eq!(refused, (Code::InvalidArgument, message));
    }
}
