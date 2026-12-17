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
