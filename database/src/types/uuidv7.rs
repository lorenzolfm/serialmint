//! Uuids that the store limits.

use std::{fmt, ops::Deref};

use diesel::{
    deserialize::{self, FromSql, FromSqlRow},
    expression::AsExpression,
    pg::{Pg, PgValue},
    serialize::{self, Output, ToSql},
    sql_types::Uuid as SqlUuid,
};
use uuid::{Timestamp, Uuid, Variant};

use crate::{TransactionAt, schema::sql_types};

/// A uuid of version 7, of the variant that RFC 9562 describes, the `uuidv7` domain. The version is
/// four bits that any uuid has, and only that variant gives them a meaning, so the version alone
/// isn't enough: Postgres's `uuid_extract_version` is NULL for any other variant, and so is this.
///
/// The column takes this and no raw uuid:
///
/// ```compile_fail,E0277
/// use database::{prelude::*, schema::samples};
///
/// let _ = samples::uuidv7.eq(uuid::Uuid::nil());
/// ```
///
/// [`TryFrom`] is the only way to one, as the field is private:
///
/// ```compile_fail,E0423
/// let _ = database::types::Uuidv7(uuid::Uuid::nil());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, AsExpression, FromSqlRow)]
#[diesel(sql_type = sql_types::Uuidv7)]
pub struct Uuidv7(Uuid);

impl Deref for Uuidv7 {
    type Target = Uuid;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Uuidv7 {
    /// A new one, for a row that a transaction writes at `at`: `at`'s milliseconds since 1970 in
    /// the first 48 bits, as RFC 9562 lays a version 7 out, and the system's random bits in the 74
    /// that the version and the variant leave. So a row written in a later millisecond sorts after,
    /// and two in the same millisecond are in no order.
    ///
    /// The time is the transaction's, `connection.now()`, and not the clock's, which `clippy.toml`
    /// keeps to `Database::build`. So a retry makes a new one, as it is a new attempt with a new
    /// time. A time of `time`'s, which ends in the year 9999, fits the 48 bits, which end in 10889.
    ///
    /// Panics for a time before 1970, which a version 7 can't hold.
    #[must_use]
    pub fn new(at: TransactionAt) -> Self {
        let at = at.get();
        #[expect(clippy::expect_used, reason = "the one time that a version 7 can't hold")]
        let seconds = u64::try_from(at.unix_timestamp()).expect("a time before 1970");
        // No counter, so that every bit after the time is random.
        let uuid = Uuid::new_v7(Timestamp::from_unix_time(seconds, at.nanosecond(), 0, 0));
        assert!(Self::try_from(uuid).is_ok(), "{uuid}");
        Self(uuid)
    }
}

/// Why a uuid isn't a [`Uuidv7`]: its version isn't 7, or its variant isn't RFC 9562's, which is
/// the one that gives the version a meaning.
#[derive(Debug, PartialEq)]
pub struct NotUuidv7;

impl fmt::Display for NotUuidv7 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("is not a version 7 uuid")
    }
}

impl std::error::Error for NotUuidv7 {}

impl TryFrom<Uuid> for Uuidv7 {
    type Error = NotUuidv7;

    fn try_from(uuid: Uuid) -> Result<Self, Self::Error> {
        // The uuid crate calls RFC 9562's variant by the name of the RFC before it.
        if uuid.get_variant() != Variant::RFC4122 {
            return Err(NotUuidv7);
        }
        if uuid.get_version_num() != 7 {
            return Err(NotUuidv7);
        }
        Ok(Self(uuid))
    }
}

impl ToSql<sql_types::Uuidv7, Pg> for Uuidv7 {
    fn to_sql<'bytes>(&'bytes self, out: &mut Output<'bytes, '_, Pg>) -> serialize::Result {
        ToSql::<SqlUuid, Pg>::to_sql(&self.0, &mut out.reborrow())
    }
}

/// A row that breaks the rule fails to decode, and is never a `Uuidv7` that holds it.
impl FromSql<sql_types::Uuidv7, Pg> for Uuidv7 {
    fn from_sql(bytes: PgValue<'_>) -> deserialize::Result<Self> {
        let uuid: Uuid = FromSql::<SqlUuid, Pg>::from_sql(bytes)?;
        Self::try_from(uuid).map_err(|error| format!("a uuidv7 that {error}").into())
    }
}

#[cfg(test)]
mod tests {
    use time::OffsetDateTime;

    use super::*;

    /// The version is the high four bits of byte 6, and the variant the high bits of byte 8.
    fn uuid(version: u8, variant: u8) -> Uuid {
        let mut bytes = [0x5a; 16];
        bytes[6] = (version << 4) | 0x0a;
        bytes[8] = variant | 0x05;
        Uuid::from_bytes(bytes)
    }

    #[test]
    fn takes_version_7_of_rfc_9562_s_variant() {
        let v7 = uuid(7, 0b1000_0000);
        assert_eq!(Uuidv7::try_from(v7).map(|value| *value), Ok(v7));
    }

    #[test]
    fn refuses_another_version_and_version_7_of_another_variant() {
        for version in (0..16).filter(|version| *version != 7) {
            assert_eq!(Uuidv7::try_from(uuid(version, 0b1000_0000)), Err(NotUuidv7), "{version}");
        }
        // NCS, Microsoft and the one reserved for later, each with the bits of version 7.
        for variant in [0b0000_0000, 0b1100_0000, 0b1110_0000] {
            assert_eq!(Uuidv7::try_from(uuid(7, variant)), Err(NotUuidv7), "{variant:#010b}");
        }
        assert_eq!(Uuidv7::try_from(Uuid::nil()), Err(NotUuidv7));
        assert_eq!(Uuidv7::try_from(Uuid::max()), Err(NotUuidv7));
    }

    /// The first, a time with microseconds, and the last that `time` holds.
    const NANOSECONDS_SINCE_1970: [i128; 3] =
        [0, 1_762_605_296_123_456_000, 253_402_300_799_999_999_000];

    #[test]
    fn new_makes_a_version_7_of_the_millisecond_of_its_time() {
        for nanoseconds in NANOSECONDS_SINCE_1970 {
            let at =
                TransactionAt::new(OffsetDateTime::from_unix_timestamp_nanos(nanoseconds).unwrap());

            let made = Uuidv7::new(at);

            assert_eq!(Uuidv7::try_from(*made), Ok(made));
            let (seconds, subsec) = made.get_timestamp().unwrap().to_unix();
            let milliseconds = i128::from(seconds) * 1_000 + i128::from(subsec / 1_000_000);
            assert_eq!(milliseconds, nanoseconds / 1_000_000, "{}", *made);
        }
    }

    /// Random past the time, so two at one time differ, but for one time in 2^74.
    #[test]
    fn new_makes_another_each_time_at_the_same_time() {
        let at = TransactionAt::new(
            OffsetDateTime::from_unix_timestamp_nanos(NANOSECONDS_SINCE_1970[1]).unwrap(),
        );

        assert_ne!(Uuidv7::new(at), Uuidv7::new(at));
    }

    #[test]
    #[should_panic = "a time before 1970"]
    fn new_refuses_a_time_before_1970() {
        let at = TransactionAt::new(OffsetDateTime::from_unix_timestamp_nanos(-1_000).unwrap());

        let _ = Uuidv7::new(at);
    }
}
