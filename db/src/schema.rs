// @generated automatically by Diesel CLI.

pub mod sql_types {
    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "bidx"))]
    pub struct Bidx;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "cron_error"))]
    pub struct CronError;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "cron_key"))]
    pub struct CronKey;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "cron_outcome"))]
    pub struct CronOutcome;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "non_empty_bytea"))]
    pub struct NonEmptyBytea;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "non_empty_text"))]
    pub struct NonEmptyText;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "non_neg_bigint"))]
    pub struct NonNegBigint;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "non_neg_int"))]
    pub struct NonNegInt;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "non_neg_smallint"))]
    pub struct NonNegSmallint;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "outbox_address"))]
    pub struct OutboxAddress;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "outbox_error"))]
    pub struct OutboxError;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "pos_bigint"))]
    pub struct PosBigint;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "pos_int"))]
    pub struct PosInt;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "pos_smallint"))]
    pub struct PosSmallint;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "sealed_regular"))]
    pub struct SealedRegular;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "sealed_sensitive"))]
    pub struct SealedSensitive;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "tautology"))]
    pub struct Tautology;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "uuidv7"))]
    pub struct Uuidv7;
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::CronKey;
    use super::sql_types::PosInt;
    use super::sql_types::CronOutcome;
    use super::sql_types::CronError;

    cron_runs (key, slot) {
        id -> Int8,
        key -> CronKey,
        interval_ms -> PosInt,
        slot -> Timestamptz,
        started_at -> Timestamptz,
        deadline -> Timestamptz,
        finished_at -> Nullable<Timestamptz>,
        outcome -> Nullable<CronOutcome>,
        error -> Nullable<CronError>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Tautology;
    use super::sql_types::SealedSensitive;
    use super::sql_types::SealedRegular;
    use super::sql_types::Bidx;

    key_checks (id) {
        id -> Tautology,
        created_at -> Timestamptz,
        sensitive -> SealedSensitive,
        regular -> SealedRegular,
        bidx -> Bidx,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Uuidv7;
    use super::sql_types::OutboxAddress;
    use super::sql_types::NonNegSmallint;
    use super::sql_types::OutboxError;

    outbox (id) {
        id -> Uuidv7,
        address -> OutboxAddress,
        payload -> Jsonb,
        created_at -> Timestamptz,
        attempts -> NonNegSmallint,
        available_at -> Timestamptz,
        claim -> Nullable<Uuidv7>,
        last_error -> Nullable<OutboxError>,
        dead_at -> Nullable<Timestamptz>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Uuidv7;
    use super::sql_types::SealedSensitive;
    use super::sql_types::Bidx;
    use super::sql_types::SealedRegular;
    use super::sql_types::NonEmptyText;
    use super::sql_types::NonEmptyBytea;
    use super::sql_types::PosSmallint;
    use super::sql_types::PosInt;
    use super::sql_types::PosBigint;
    use super::sql_types::NonNegSmallint;
    use super::sql_types::NonNegInt;
    use super::sql_types::NonNegBigint;
    use super::sql_types::Tautology;

    samples (id) {
        id -> Int4,
        public_id -> Uuidv7,
        created_at -> Timestamptz,
        archived_at -> Nullable<Timestamptz>,
        secret -> SealedSensitive,
        secret_bidx -> Bidx,
        note -> Nullable<SealedRegular>,
        non_empty_text -> NonEmptyText,
        non_empty_bytea -> NonEmptyBytea,
        pos_smallint -> PosSmallint,
        pos_int -> PosInt,
        pos_bigint -> PosBigint,
        non_neg_smallint -> NonNegSmallint,
        non_neg_int -> NonNegInt,
        non_neg_bigint -> NonNegBigint,
        tautology -> Tautology,
        uuidv7 -> Uuidv7,
    }
}
