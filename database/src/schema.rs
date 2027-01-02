// @generated automatically by Diesel CLI.

pub mod sql_types {
    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "admin_auth_kind"))]
    #[diesel(enum_type)]
    pub struct AdminAuthKind;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "admin_auth_method"))]
    #[diesel(enum_type)]
    pub struct AdminAuthMethod;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "admin_auth_outcome"))]
    #[diesel(enum_type)]
    pub struct AdminAuthOutcome;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "admin_method"))]
    pub struct AdminMethod;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "admin_passkey_ceremony"))]
    #[diesel(enum_type)]
    pub struct AdminPasskeyCeremony;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "admin_passkey_name"))]
    pub struct AdminPasskeyName;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "admin_password_source"))]
    #[diesel(enum_type)]
    pub struct AdminPasswordSource;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "admin_permission_method"))]
    pub struct AdminPermissionMethod;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "admin_session_end"))]
    #[diesel(enum_type)]
    pub struct AdminSessionEnd;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "admin_totp_enrolment_end"))]
    #[diesel(enum_type)]
    pub struct AdminTotpEnrolmentEnd;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "argon2id_hash"))]
    pub struct Argon2idHash;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "blind_index"))]
    pub struct BlindIndex;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "bolt11"))]
    pub struct Bolt11;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "cashu_denomination"))]
    pub struct CashuDenomination;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "cashu_keyset_id"))]
    pub struct CashuKeysetId;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "cashu_point"))]
    pub struct CashuPoint;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "cashu_proof_secret"))]
    pub struct CashuProofSecret;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "cashu_proof_witness"))]
    pub struct CashuProofWitness;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "cashu_scalar"))]
    pub struct CashuScalar;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "client_address"))]
    pub struct ClientAddress;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "cron_error"))]
    pub struct CronError;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "cron_key"))]
    pub struct CronKey;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "cron_outcome"))]
    #[diesel(enum_type)]
    pub struct CronOutcome;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "git_commit"))]
    pub struct GitCommit;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "grpc_code"))]
    pub struct GrpcCode;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "hostname"))]
    pub struct Hostname;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "keyset_derivation_index"))]
    pub struct KeysetDerivationIndex;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "keyset_input_fee_parts_per_thousand"))]
    pub struct KeysetInputFeePartsPerThousand;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "mcp_call_outcome"))]
    #[diesel(enum_type)]
    pub struct McpCallOutcome;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "mcp_token_name"))]
    pub struct McpTokenName;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "mcp_tool"))]
    pub struct McpTool;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "mint_unit"))]
    #[diesel(enum_type)]
    pub struct MintUnit;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "non_empty_text"))]
    pub struct NonEmptyText;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "non_negative_bigint"))]
    pub struct NonNegativeBigint;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "non_negative_integer"))]
    pub struct NonNegativeInteger;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "non_negative_smallint"))]
    pub struct NonNegativeSmallint;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "outbox_address"))]
    pub struct OutboxAddress;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "outbox_concurrency"))]
    #[diesel(enum_type)]
    pub struct OutboxConcurrency;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "outbox_error"))]
    pub struct OutboxError;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "outbox_kind"))]
    #[diesel(enum_type)]
    pub struct OutboxKind;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "payment_preimage"))]
    pub struct PaymentPreimage;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "positive_bigint"))]
    pub struct PositiveBigint;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "positive_integer"))]
    pub struct PositiveInteger;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "positive_smallint"))]
    pub struct PositiveSmallint;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "sealed_admin_log"))]
    pub struct SealedAdminLog;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "sealed_regular"))]
    pub struct SealedRegular;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "sealed_sensitive"))]
    pub struct SealedSensitive;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "sealed_totp"))]
    pub struct SealedTotp;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "sha256"))]
    pub struct Sha256;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "tautology"))]
    pub struct Tautology;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "trace_id"))]
    pub struct TraceId;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "uuidv7"))]
    pub struct Uuidv7;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "webauthn_challenge"))]
    pub struct WebauthnChallenge;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "webauthn_counter"))]
    pub struct WebauthnCounter;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "webauthn_credential_id"))]
    pub struct WebauthnCredentialId;

    #[derive(diesel::query_builder::QueryId, diesel::sql_types::SqlType)]
    #[diesel(postgres_type(name = "webauthn_public_key"))]
    pub struct WebauthnPublicKey;
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::GrpcCode;

    admin_log_answers (admin_log_id) {
        admin_log_id -> Int8,
        code -> GrpcCode,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::AdminMethod;
    use super::sql_types::SealedAdminLog;
    use super::sql_types::GitCommit;
    use super::sql_types::TraceId;

    admin_logs (id) {
        id -> Int8,
        admin_session_id -> Nullable<Int8>,
        method -> AdminMethod,
        body -> Nullable<SealedAdminLog>,
        commit -> Nullable<GitCommit>,
        trace_id -> Nullable<TraceId>,
        at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::WebauthnChallenge;
    use super::sql_types::AdminPasskeyCeremony;

    admin_passkey_challenges (challenge) {
        challenge -> WebauthnChallenge,
        admin_user_id -> Int4,
        ceremony -> AdminPasskeyCeremony,
        created_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Sha256;
    use super::sql_types::AdminSessionEnd;
    use super::sql_types::Tautology;

    admin_sessions (id) {
        id -> Int8,
        admin_user_id -> Int4,
        token_sha256 -> Nullable<Sha256>,
        created_at -> Timestamptz,
        last_seen_at -> Timestamptz,
        ended_at -> Nullable<Timestamptz>,
        ended_by -> Nullable<AdminSessionEnd>,
        sign_in_attempt_id -> Int8,
        open -> Nullable<Tautology>,
        sign_in_succeeded -> Tautology,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::BlindIndex;
    use super::sql_types::AdminAuthKind;
    use super::sql_types::AdminAuthMethod;
    use super::sql_types::AdminAuthOutcome;
    use super::sql_types::ClientAddress;
    use super::sql_types::WebauthnChallenge;
    use super::sql_types::Tautology;

    admin_user_auth_attempts (id) {
        id -> Int8,
        admin_user_id -> Nullable<Int4>,
        email_blind_index -> Nullable<BlindIndex>,
        kind -> AdminAuthKind,
        method -> AdminAuthMethod,
        outcome -> AdminAuthOutcome,
        client_address -> ClientAddress,
        at -> Timestamptz,
        passkey_challenge -> Nullable<WebauthnChallenge>,
        passkey_id -> Nullable<Int4>,
        succeeded_sign_in -> Nullable<Tautology>,
        succeeded_rotate_keyset -> Nullable<Tautology>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::AdminPasskeyName;
    use super::sql_types::WebauthnCredentialId;
    use super::sql_types::WebauthnPublicKey;
    use super::sql_types::WebauthnCounter;
    use super::sql_types::Hostname;

    admin_user_passkeys (id) {
        id -> Int4,
        admin_user_id -> Int4,
        name -> AdminPasskeyName,
        credential_id -> Nullable<WebauthnCredentialId>,
        public_key -> Nullable<WebauthnPublicKey>,
        counter -> WebauthnCounter,
        added_at -> Timestamptz,
        added_by_attempt_id -> Int8,
        removed_at -> Nullable<Timestamptz>,
        removed_by_attempt_id -> Nullable<Int8>,
        removed_on_host -> Nullable<Hostname>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::AdminPasswordSource;
    use super::sql_types::Argon2idHash;

    admin_user_passwords (admin_user_id) {
        admin_user_id -> Int4,
        source -> AdminPasswordSource,
        password_hash -> Argon2idHash,
        set_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::AdminPermissionMethod;

    admin_user_permissions (id) {
        id -> Int8,
        admin_user_id -> Int4,
        method -> AdminPermissionMethod,
        granted_at -> Timestamptz,
        granted_by_admin_user_id -> Nullable<Int4>,
        expires_at -> Nullable<Timestamptz>,
        revoked_at -> Nullable<Timestamptz>,
        revoked_by_admin_user_id -> Nullable<Int4>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::BlindIndex;

    admin_user_recovery_codes (admin_user_totp_id, slot) {
        admin_user_totp_id -> Int4,
        slot -> Int2,
        code_blind_index -> Nullable<BlindIndex>,
        used_by_attempt_id -> Nullable<Int8>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::SealedTotp;
    use super::sql_types::AdminTotpEnrolmentEnd;

    admin_user_totp_enrolments (id) {
        id -> Int8,
        admin_user_id -> Int4,
        secret -> Nullable<SealedTotp>,
        created_at -> Timestamptz,
        ended_at -> Nullable<Timestamptz>,
        ended_by -> Nullable<AdminTotpEnrolmentEnd>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::SealedTotp;
    use super::sql_types::NonNegativeBigint;

    admin_user_totps (id) {
        id -> Int4,
        admin_user_id -> Int4,
        enrolment_id -> Int8,
        secret -> Nullable<SealedTotp>,
        confirmed_at -> Timestamptz,
        last_step -> NonNegativeBigint,
        last_step_at -> Timestamptz,
        removed_at -> Nullable<Timestamptz>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Uuidv7;
    use super::sql_types::SealedSensitive;
    use super::sql_types::BlindIndex;
    use super::sql_types::Hostname;
    use super::sql_types::Tautology;

    admin_users (id) {
        id -> Int4,
        public_id -> Uuidv7,
        created_at -> Timestamptz,
        email -> SealedSensitive,
        email_blind_index -> BlindIndex,
        created_on_host -> Hostname,
        deactivated_at -> Nullable<Timestamptz>,
        active -> Nullable<Tautology>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::CashuPoint;
    use super::sql_types::CashuDenomination;
    use super::sql_types::CashuScalar;
    use super::sql_types::Sha256;

    blind_signatures (blinded_message) {
        blinded_message -> CashuPoint,
        keyset_id -> Int4,
        amount -> CashuDenomination,
        blinded_signature -> CashuPoint,
        dleq_challenge -> CashuScalar,
        dleq_response -> CashuScalar,
        created_at -> Timestamptz,
        mint_quote_id -> Nullable<Int8>,
        melt_quote_id -> Nullable<Int8>,
        request_digest -> Nullable<Sha256>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::CashuPoint;

    blinded_messages (blinded_message) {
        blinded_message -> CashuPoint,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::CronKey;
    use super::sql_types::PositiveInteger;
    use super::sql_types::CronOutcome;
    use super::sql_types::CronError;

    cron_runs (key, slot) {
        id -> Int8,
        key -> CronKey,
        interval_ms -> PositiveInteger,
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
    use super::sql_types::CronKey;

    crons (key) {
        key -> CronKey,
        enabled -> Bool,
        changed_at -> Timestamptz,
        changed_by_admin_user_id -> Int4,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Tautology;
    use super::sql_types::SealedSensitive;
    use super::sql_types::SealedRegular;
    use super::sql_types::BlindIndex;
    use super::sql_types::SealedTotp;
    use super::sql_types::SealedAdminLog;

    key_checks (id) {
        id -> Tautology,
        created_at -> Timestamptz,
        sensitive -> SealedSensitive,
        regular -> SealedRegular,
        blind_index -> BlindIndex,
        totp -> SealedTotp,
        admin_log -> SealedAdminLog,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::NonNegativeBigint;

    keyset_balance_deltas (id) {
        id -> Int8,
        keyset_id -> Int4,
        issued_satoshis -> NonNegativeBigint,
        spent_satoshis -> NonNegativeBigint,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::CashuKeysetId;
    use super::sql_types::MintUnit;
    use super::sql_types::KeysetDerivationIndex;
    use super::sql_types::KeysetInputFeePartsPerThousand;
    use super::sql_types::Tautology;

    keysets (id) {
        id -> Int4,
        keyset_id -> CashuKeysetId,
        unit -> MintUnit,
        derivation_index -> KeysetDerivationIndex,
        input_fee_parts_per_thousand -> KeysetInputFeePartsPerThousand,
        created_at -> Timestamptz,
        created_by_admin_user_id -> Nullable<Int4>,
        created_by_attempt_id -> Nullable<Int8>,
        deactivated_at -> Nullable<Timestamptz>,
        deactivated_by_admin_user_id -> Nullable<Int4>,
        deactivated_by_attempt_id -> Nullable<Int8>,
        active -> Nullable<Tautology>,
        created_succeeded -> Nullable<Tautology>,
        deactivated_succeeded -> Nullable<Tautology>,
        previous_derivation_index -> Nullable<KeysetDerivationIndex>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Tautology;
    use super::sql_types::PositiveBigint;

    lightning_cursor (id) {
        id -> Tautology,
        settle_index -> PositiveBigint,
        moved_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Tautology;
    use super::sql_types::CashuPoint;

    lightning_node (id) {
        id -> Tautology,
        identity_pubkey -> CashuPoint,
        bound_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Tautology;

    lightning_settlement_sync (id) {
        id -> Tautology,
        synced_at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::McpCallOutcome;

    mcp_call_answers (mcp_call_id) {
        mcp_call_id -> Int8,
        outcome -> McpCallOutcome,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::McpTool;
    use super::sql_types::SealedAdminLog;
    use super::sql_types::GitCommit;
    use super::sql_types::TraceId;

    mcp_calls (id) {
        id -> Int8,
        mcp_token_id -> Int4,
        tool -> McpTool,
        arguments -> SealedAdminLog,
        commit -> Nullable<GitCommit>,
        trace_id -> Nullable<TraceId>,
        at -> Timestamptz,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Uuidv7;
    use super::sql_types::McpTokenName;
    use super::sql_types::Sha256;

    mcp_tokens (id) {
        id -> Int4,
        public_id -> Uuidv7,
        name -> McpTokenName,
        token_sha256 -> Nullable<Sha256>,
        created_at -> Timestamptz,
        created_by_admin_user_id -> Int4,
        expires_at -> Timestamptz,
        revoked_at -> Nullable<Timestamptz>,
        revoked_by_admin_user_id -> Nullable<Int4>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::PositiveSmallint;
    use super::sql_types::CashuPoint;

    melt_change_outputs (melt_quote_id, slot) {
        melt_quote_id -> Int8,
        slot -> PositiveSmallint,
        blinded_message -> CashuPoint,
        keyset_id -> Int4,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Sha256;
    use super::sql_types::MintUnit;
    use super::sql_types::PositiveBigint;
    use super::sql_types::NonNegativeBigint;
    use super::sql_types::Bolt11;
    use super::sql_types::PaymentPreimage;
    use super::sql_types::NonNegativeInteger;

    melt_quotes (id) {
        id -> Int8,
        quote_sha256 -> Sha256,
        unit -> MintUnit,
        amount -> PositiveBigint,
        fee_reserve -> NonNegativeBigint,
        request -> Nullable<Bolt11>,
        payment_hash -> Sha256,
        created_at -> Timestamptz,
        expires_at -> Timestamptz,
        pending_at -> Nullable<Timestamptz>,
        pay_message_id -> Nullable<PositiveBigint>,
        paid_at -> Nullable<Timestamptz>,
        fee_paid -> Nullable<NonNegativeBigint>,
        preimage -> Nullable<PaymentPreimage>,
        state_version -> NonNegativeInteger,
        request_digest -> Nullable<Sha256>,
        amountless_amount_msat -> Nullable<PositiveBigint>,
        invoice_expires_at -> Nullable<Timestamptz>,
        payment_unavailable_version -> Nullable<NonNegativeInteger>,
        mpp_request -> Nullable<Bolt11>,
        mpp_amount_msat -> Nullable<PositiveBigint>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Sha256;
    use super::sql_types::MintUnit;
    use super::sql_types::PositiveBigint;
    use super::sql_types::NonEmptyText;
    use super::sql_types::Bolt11;
    use super::sql_types::NonNegativeBigint;
    use super::sql_types::CashuPoint;

    mint_quotes (id) {
        id -> Int8,
        quote_sha256 -> Sha256,
        unit -> MintUnit,
        amount -> PositiveBigint,
        description -> Nullable<NonEmptyText>,
        created_at -> Timestamptz,
        expires_at -> Timestamptz,
        updated_at -> Timestamptz,
        request -> Nullable<Bolt11>,
        payment_hash -> Nullable<Sha256>,
        amount_paid -> NonNegativeBigint,
        amount_issued -> NonNegativeBigint,
        paid_at -> Nullable<Timestamptz>,
        issued_at -> Nullable<Timestamptz>,
        pubkey -> Nullable<CashuPoint>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Tautology;
    use super::sql_types::NonEmptyText;
    use super::sql_types::PositiveBigint;

    operational_controls (id) {
        id -> Tautology,
        mint_disabled -> Bool,
        melt_disabled -> Bool,
        motd -> Nullable<NonEmptyText>,
        state_version -> PositiveBigint,
        changed_at -> Timestamptz,
        changed_by_admin_user_id -> Int4,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::OutboxAddress;
    use super::sql_types::NonNegativeSmallint;
    use super::sql_types::Uuidv7;
    use super::sql_types::OutboxError;
    use super::sql_types::PositiveSmallint;
    use super::sql_types::PositiveInteger;
    use super::sql_types::NonNegativeInteger;
    use super::sql_types::OutboxKind;
    use super::sql_types::OutboxConcurrency;

    outbox (id) {
        id -> Int8,
        address -> OutboxAddress,
        payload -> Jsonb,
        created_at -> Timestamptz,
        attempts -> NonNegativeSmallint,
        available_at -> Timestamptz,
        claim -> Nullable<Uuidv7>,
        last_error -> Nullable<OutboxError>,
        dead_at -> Nullable<Timestamptz>,
        expires_at -> Nullable<Timestamptz>,
        expired_at -> Nullable<Timestamptz>,
        tries_max -> PositiveSmallint,
        pause_first_ms -> PositiveInteger,
        pause_max_ms -> PositiveInteger,
        revivals -> NonNegativeInteger,
        kind -> OutboxKind,
        concurrency -> OutboxConcurrency,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::CashuPoint;
    use super::sql_types::PositiveBigint;

    proof_state_versions (hashed_secret) {
        hashed_secret -> CashuPoint,
        state_version -> PositiveBigint,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::CashuPoint;
    use super::sql_types::CashuDenomination;
    use super::sql_types::CashuProofSecret;
    use super::sql_types::CashuProofWitness;
    use super::sql_types::Sha256;

    proofs (hashed_secret) {
        hashed_secret -> CashuPoint,
        keyset_id -> Int4,
        amount -> CashuDenomination,
        secret -> CashuProofSecret,
        signature -> CashuPoint,
        witness -> Nullable<CashuProofWitness>,
        seen_at -> Timestamptz,
        spent_at -> Nullable<Timestamptz>,
        melt_quote_id -> Nullable<Int8>,
        request_digest -> Nullable<Sha256>,
    }
}

diesel::table! {
    use diesel::sql_types::*;
    use super::sql_types::Sha256;
    use super::sql_types::PositiveBigint;

    unmatched_settled_invoices (payment_hash) {
        payment_hash -> Sha256,
        amount_paid -> PositiveBigint,
        settle_index -> PositiveBigint,
        recorded_at -> Timestamptz,
    }
}

diesel::joinable!(admin_log_answers -> admin_logs (admin_log_id));
diesel::joinable!(admin_logs -> admin_sessions (admin_session_id));
diesel::joinable!(admin_passkey_challenges -> admin_users (admin_user_id));
diesel::joinable!(admin_user_auth_attempts -> admin_users (admin_user_id));
diesel::joinable!(admin_user_passkeys -> admin_users (admin_user_id));
diesel::joinable!(admin_user_passwords -> admin_users (admin_user_id));
diesel::joinable!(admin_user_recovery_codes -> admin_user_auth_attempts (used_by_attempt_id));
diesel::joinable!(admin_user_recovery_codes -> admin_user_totps (admin_user_totp_id));
diesel::joinable!(admin_user_totp_enrolments -> admin_users (admin_user_id));
diesel::joinable!(admin_user_totps -> admin_user_totp_enrolments (enrolment_id));
diesel::joinable!(admin_user_totps -> admin_users (admin_user_id));
diesel::joinable!(blind_signatures -> blinded_messages (blinded_message));
diesel::joinable!(blind_signatures -> keysets (keyset_id));
diesel::joinable!(blind_signatures -> melt_quotes (melt_quote_id));
diesel::joinable!(blind_signatures -> mint_quotes (mint_quote_id));
diesel::joinable!(crons -> admin_users (changed_by_admin_user_id));
diesel::joinable!(keyset_balance_deltas -> keysets (keyset_id));
diesel::joinable!(mcp_call_answers -> mcp_calls (mcp_call_id));
diesel::joinable!(mcp_calls -> mcp_tokens (mcp_token_id));
diesel::joinable!(melt_change_outputs -> blinded_messages (blinded_message));
diesel::joinable!(melt_change_outputs -> keysets (keyset_id));
diesel::joinable!(melt_change_outputs -> melt_quotes (melt_quote_id));
diesel::joinable!(operational_controls -> admin_users (changed_by_admin_user_id));
diesel::joinable!(proofs -> keysets (keyset_id));
diesel::joinable!(proofs -> melt_quotes (melt_quote_id));
