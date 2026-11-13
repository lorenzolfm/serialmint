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
    #[must_use]
    pub fn new(at: TransactionAt) -> Self {
        let at = at.get();
        #[expect(clippy::expect_used, reason = "the one time that a version 7 can't hold")]
        let seconds = u64::try_from(at.unix_timestamp()).expect("a time before 1970");
        let uuid = Uuid::new_v7(Timestamp::from_unix_time(seconds, at.nanosecond(), 0, 0));
        assert!(Self::try_from(uuid).is_ok(), "{uuid}");
        Self(uuid)
    }
}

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
        for variant in [0b0000_0000, 0b1100_0000, 0b1110_0000] {
            assert_eq!(Uuidv7::try_from(uuid(7, variant)), Err(NotUuidv7), "{variant:#010b}");
        }
        assert_eq!(Uuidv7::try_from(Uuid::nil()), Err(NotUuidv7));
        assert_eq!(Uuidv7::try_from(Uuid::max()), Err(NotUuidv7));
    }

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
