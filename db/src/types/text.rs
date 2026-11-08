//! Text that the store limits.

use std::{fmt, ops::Deref};

use diesel::{
    deserialize::{self, FromSql, FromSqlRow},
    expression::AsExpression,
    pg::{Pg, PgValue},
    serialize::{self, Output, ToSql},
    sql_types::Text,
};

use crate::schema::sql_types;

/// Text with at least one character and no NUL, the `non_empty_text` domain. Postgres can't store a
/// NUL in text, and a protobuf string can hold one.
///
/// The column takes this and no raw text:
///
/// ```compile_fail,E0277
/// use db::{prelude::*, schema::samples};
///
/// let _ = samples::non_empty_text.eq("raw");
/// ```
///
/// where this compiles, so the error above is about the value and not something else in the
/// example:
///
/// ```
/// use db::{prelude::*, schema::samples, types::NonEmptyText};
///
/// let text = NonEmptyText::try_from("typed".to_owned()).unwrap();
/// let _ = samples::non_empty_text.eq(text);
/// ```
///
/// [`TryFrom`] is the only way to one, as the field is private:
///
/// ```compile_fail,E0423
/// let _ = db::types::NonEmptyText(String::new());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, AsExpression, FromSqlRow)]
#[diesel(sql_type = sql_types::NonEmptyText)]
pub struct NonEmptyText(String);

impl Deref for NonEmptyText {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl NonEmptyText {
    #[must_use]
    pub fn into_string(self) -> String {
        self.0
    }
}

/// Why a text isn't a [`NonEmptyText`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NonEmptyTextError {
    Empty,
    HasNul,
}

impl fmt::Display for NonEmptyTextError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Empty => "is empty",
            Self::HasNul => "holds a NUL character",
        })
    }
}

impl std::error::Error for NonEmptyTextError {}

impl TryFrom<String> for NonEmptyText {
    type Error = NonEmptyTextError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        if text.is_empty() {
            return Err(NonEmptyTextError::Empty);
        }
        if text.contains('\0') {
            return Err(NonEmptyTextError::HasNul);
        }
        Ok(Self(text))
    }
}

impl ToSql<sql_types::NonEmptyText, Pg> for NonEmptyText {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<Text, Pg>::to_sql(self.0.as_str(), &mut out.reborrow())
    }
}

/// A row that breaks the rule fails to decode, and is never a `NonEmptyText` that holds it.
impl FromSql<sql_types::NonEmptyText, Pg> for NonEmptyText {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        let text: String = FromSql::<Text, Pg>::from_sql(bytes)?;
        Self::try_from(text).map_err(|error| format!("a non_empty_text that {error}").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_text_with_a_character_and_no_nul() {
        for text in ["a", " ", "\u{1}", "a note"] {
            let taken = NonEmptyText::try_from(text.to_owned()).unwrap();

            assert_eq!(&*taken, text);
            assert_eq!(taken.into_string(), text);
        }
    }

    #[test]
    fn refuses_empty_text_and_a_nul_anywhere() {
        let refused = |text: &str| NonEmptyText::try_from(text.to_owned()).unwrap_err();

        assert_eq!(refused(""), NonEmptyTextError::Empty);
        for text in ["\0", "\0a", "a\0", "a\0b"] {
            assert_eq!(refused(text), NonEmptyTextError::HasNul, "{text:?}");
        }
    }
}
