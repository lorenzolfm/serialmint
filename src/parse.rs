use std::fmt;

use database::types::{
    NonEmptyBytea, NonEmptyText, NonNegativeBigint, NonNegativeInteger, NonNegativeSmallint,
    PositiveBigint, PositiveInteger, PositiveSmallint, Tautology, Uuidv7,
};
use scaffold::features::samples::PageSize;
use uuid::Uuid;

pub(crate) trait FromWire<W>: Sized {
    fn from_wire(wire: W) -> Result<Self, String>;
}

#[derive(Debug)]
pub(crate) struct FieldError {
    field: &'static str,
    error: String,
}

impl fmt::Display for FieldError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {}", self.field, self.error)
    }
}

pub(crate) fn parse_field<W, T: FromWire<W>>(
    field: &'static str,
    wire: W,
) -> Result<T, FieldError> {
    T::from_wire(wire).map_err(|error| FieldError { field, error })
}

macro_rules! parse {
    ($field:ident) => {
        $crate::parse::parse_field(stringify!($field), $field)
    };
}
pub(crate) use parse;

impl<W, T: FromWire<W>> FromWire<Option<W>> for Option<T> {
    fn from_wire(wire: Option<W>) -> Result<Self, String> {
        wire.map(T::from_wire).transpose()
    }
}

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

        let rank = Some(32768);
        let refused = refusal::<Option<PositiveSmallint>>(parse!(rank));
        assert_eq!(refused, "rank is out of a smallint's range");
    }
}
