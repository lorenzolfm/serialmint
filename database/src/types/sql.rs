macro_rules! enum_to_sql {
    ($ty:ty as $sql:ty, { $($pat:pat => $label:expr),+ $(,)? } $(,)?) => {
        impl diesel::serialize::ToSql<$sql, diesel::pg::Pg> for $ty {
            fn to_sql<'bytes>(
                &'bytes self,
                out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
            ) -> diesel::serialize::Result {
                let label: &str = match self {
                    $($pat => $label,)+
                };
                std::io::Write::write_all(out, label.as_bytes())?;
                Ok(diesel::serialize::IsNull::No)
            }
        }
    };
    ($ty:ty as $sql:ty, $to_label:expr $(,)?) => {
        impl diesel::serialize::ToSql<$sql, diesel::pg::Pg> for $ty {
            fn to_sql<'bytes>(
                &'bytes self,
                out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
            ) -> diesel::serialize::Result {
                let to_label: fn(&Self) -> &str = $to_label;
                std::io::Write::write_all(out, to_label(self).as_bytes())?;
                Ok(diesel::serialize::IsNull::No)
            }
        }
    };
}

pub(crate) use enum_to_sql;

macro_rules! enum_from_sql {
    (
        $ty:ty as $sql:ty,
        [$($variant:path),+ $(,)?],
        $to_label:expr,
        $prefix:literal $(,)?
    ) => {
        impl diesel::deserialize::FromSql<$sql, diesel::pg::Pg> for $ty {
            fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
                let _: fn(&Self) = |value| match value {
                    $($variant => {})+
                };
                let to_label: fn(&Self) -> &str = $to_label;
                [$($variant),+]
                    .into_iter()
                    .find(|variant| to_label(variant).as_bytes() == bytes.as_bytes())
                    .ok_or_else(|| {
                        let text = String::from_utf8_lossy(bytes.as_bytes());
                        format!(concat!($prefix, " {:?}"), text).into()
                    })
            }
        }
    };
}

pub(crate) use enum_from_sql;

macro_rules! delegate_to_sql {
    ($ty:ty as $sql:ty => $base:ident, |$value:ident| $expr:expr $(,)?) => {
        impl diesel::serialize::ToSql<$sql, diesel::pg::Pg> for $ty {
            fn to_sql<'bytes>(
                &'bytes self,
                out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
            ) -> diesel::serialize::Result {
                let $value = self;
                diesel::serialize::ToSql::<diesel::sql_types::$base, diesel::pg::Pg>::to_sql(
                    $expr,
                    &mut out.reborrow(),
                )
            }
        }
    };
}

pub(crate) use delegate_to_sql;

macro_rules! delegate_from_sql {
    ($ty:ty as $sql:ty => $base:ident $(,)?) => {
        impl diesel::deserialize::FromSql<$sql, diesel::pg::Pg> for $ty {
            fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
                diesel::deserialize::FromSql::<diesel::sql_types::$base, diesel::pg::Pg>::from_sql(
                    bytes,
                )
                .map(Self)
            }
        }
    };
    ($ty:ty as $sql:ty => $base:ident($raw_ty:ty), try_from $prefix:literal $(,)?) => {
        impl diesel::deserialize::FromSql<$sql, diesel::pg::Pg> for $ty {
            fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
                let raw: $raw_ty = diesel::deserialize::FromSql::<
                    diesel::sql_types::$base,
                    diesel::pg::Pg,
                >::from_sql(bytes)?;
                Self::try_from(raw).map_err(|error| format!(concat!($prefix, " {}"), error).into())
            }
        }
    };
    ($ty:ty as $sql:ty => $base:ident($raw_ty:ty), |$raw:ident| $body:expr $(,)?) => {
        impl diesel::deserialize::FromSql<$sql, diesel::pg::Pg> for $ty {
            fn from_sql(bytes: diesel::pg::PgValue<'_>) -> diesel::deserialize::Result<Self> {
                let $raw: $raw_ty = diesel::deserialize::FromSql::<
                    diesel::sql_types::$base,
                    diesel::pg::Pg,
                >::from_sql(bytes)?;
                $body
            }
        }
    };
}

pub(crate) use delegate_from_sql;

macro_rules! format_to_sql {
    ($ty:ty as $sql:ty $(,)?) => {
        impl diesel::serialize::ToSql<$sql, diesel::pg::Pg> for $ty {
            fn to_sql<'bytes>(
                &'bytes self,
                out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
            ) -> diesel::serialize::Result {
                std::io::Write::write_fmt(out, format_args!("{self}"))?;
                Ok(diesel::serialize::IsNull::No)
            }
        }
    };
    ($ty:ty as $sql:ty, |$value:ident| $($arg:tt)+) => {
        impl diesel::serialize::ToSql<$sql, diesel::pg::Pg> for $ty {
            fn to_sql<'bytes>(
                &'bytes self,
                out: &mut diesel::serialize::Output<'bytes, '_, diesel::pg::Pg>,
            ) -> diesel::serialize::Result {
                let $value = self;
                std::io::Write::write_fmt(out, format_args!($($arg)+))?;
                Ok(diesel::serialize::IsNull::No)
            }
        }
    };
}

pub(crate) use format_to_sql;

macro_rules! sql_digest_32 {
    (
        $name:ident as $sql:path,
        label: $label:literal,
        sql_name: $sql_name:literal,
        debug: $debug:ident
        $(, accessors: $accessors:ident)?
        $(, hex: $hex_error:ident)?
        $(,)?
    ) => {
        #[derive(
            Clone,
            Copy,
            PartialEq,
            Eq,
            Hash,
            diesel::expression::AsExpression,
            diesel::deserialize::FromSqlRow,
        )]
        #[diesel(sql_type = $sql)]
        pub struct $name([u8; 32]);

        crate::types::sql::sql_digest_32!(@debug $debug, $name);
        $(crate::types::sql::sql_digest_32!(@accessors $accessors, $name);)?
        $(crate::types::sql::sql_digest_32!(@hex $name, $hex_error);)?

        crate::types::sql::delegate_to_sql!(
            $name as $sql => Binary,
            |value| value.0.as_slice(),
        );

        crate::types::sql::delegate_from_sql!(
            $name as $sql => Binary(Vec<u8>),
            |raw| {
                let array: [u8; 32] = raw.try_into().map_err(|raw: Vec<u8>| {
                    format!(
                        concat!("a ", $label, " of {} bytes, where ", $sql_name, " is 32"),
                        raw.len(),
                    )
                })?;
                Ok(Self(array))
            },
        );
    };
    (@debug redacted, $name:ident) => {
        impl std::fmt::Debug for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(concat!(stringify!($name), "(..)"))
            }
        }
    };
    (@debug hex, $name:ident) => {
        impl std::fmt::Debug for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(
                    formatter,
                    concat!(stringify!($name), "({})"),
                    cashu::hex::encode_lowercase(&self.0),
                )
            }
        }
    };
    (@accessors bytes, $name:ident) => {
        impl $name {
            #[must_use]
            pub const fn new(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }

            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; 32] {
                &self.0
            }
        }
    };
    (@hex $name:ident, $hex_error:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct $hex_error;

        impl std::fmt::Display for $hex_error {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("is not 64 lowercase hexadecimal characters")
            }
        }

        impl std::error::Error for $hex_error {}

        impl $name {
            #[must_use]
            pub fn to_hex(self) -> String {
                cashu::hex::encode_lowercase(&self.0)
            }

            pub fn from_hex(text: &str) -> Result<Self, $hex_error> {
                cashu::hex::decode_lowercase_array::<32>(text)
                    .map(Self)
                    .map_err(|_| $hex_error)
            }
        }
    };
}

pub(crate) use sql_digest_32;

macro_rules! sql_token_digest {
    () => {
        pub const TOKEN_BYTES: usize = 32;

        pub const DIGEST_BYTES: usize = 32;

        const _: () = assert!(size_of::<sha2::digest::Output<sha2::Sha256>>() == DIGEST_BYTES);

        #[derive(diesel::expression::AsExpression)]
        #[diesel(sql_type = crate::schema::sql_types::Sha256)]
        pub struct TokenDigest([u8; DIGEST_BYTES]);

        impl std::fmt::Debug for TokenDigest {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("TokenDigest(..)")
            }
        }

        impl TokenDigest {
            #[must_use]
            pub fn digest(token: &[u8; TOKEN_BYTES]) -> Self {
                Self(<sha2::Sha256 as sha2::Digest>::digest(token).into())
            }
        }

        crate::types::sql::delegate_to_sql!(
            TokenDigest as crate::schema::sql_types::Sha256 => Binary,
            |value| value.0.as_slice(),
        );
    };
}

pub(crate) use sql_token_digest;
