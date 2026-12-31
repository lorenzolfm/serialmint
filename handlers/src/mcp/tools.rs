mod answers;
mod members;

const TITLE_BYTES_MAX: usize = 64;

const DESCRIPTION_BYTES_MAX: usize = 1024;

pub const ANSWER_BYTES_MAX: usize = 1024 * 1024;

const _: () = {
    assert!(
        mcp::BODY_BYTES_MAX == crate::rest::BODY_MAX.get(),
        "a request's body is REST's at most"
    );
    assert!(
        mcp::ARGUMENTS_BYTES_MAX <= features::mcp_calls::ARGUMENTS_BYTES_MAX,
        "a call's arguments fit its log"
    );
    assert!(mcp::TOOL_NAME_BYTES_MAX == database::queries::mcp_calls::TOOL_BYTES_MAX);
};

#[must_use]
pub enum Called<A> {
    Answered(A),
    Refused(&'static str),
    Failed(&'static str),
}

pub(crate) fn check_outbox_addresses(addresses: &[features::outbox::Address]) {
    assert!(
        addresses.len() <= database::queries::outbox::ADDRESSES_MAX,
        "{} outbox addresses, past {}",
        addresses.len(),
        database::queries::outbox::ADDRESSES_MAX
    );
    for (index, address) in addresses.iter().enumerate() {
        assert!(
            !addresses[..index].contains(address),
            "duplicate outbox address: {}",
            address.get()
        );
    }
}

pub trait ToolInput: Sized + Send {
    fn schema(outbox_addresses: &[features::outbox::Address]) -> serde_json::Value;

    fn read(
        outbox_addresses: &[features::outbox::Address],
        arguments: mcp::Arguments,
    ) -> Result<Self, mcp::schema::Invalid>;
}

impl<T: mcp::schema::Input + Send> ToolInput for T {
    fn schema(_outbox_addresses: &[features::outbox::Address]) -> serde_json::Value {
        T::schema()
    }

    fn read(
        _outbox_addresses: &[features::outbox::Address],
        arguments: mcp::Arguments,
    ) -> Result<Self, mcp::schema::Invalid> {
        T::read(arguments)
    }
}

pub trait Tool: features::mcp_tools::Tool + Sized {
    type Input: ToolInput;
    type Output: mcp::schema::Output + Send;

    const TITLE: &'static str;
    const DESCRIPTION: &'static str;
    const TRANSACTIONS: u16;

    fn call(
        state: &crate::mcp::McpState,
        caller: features::mcp_calls::Caller<Self>,
        input: Self::Input,
    ) -> impl Future<Output = Called<Self::Output>> + Send;
}

#[derive(Clone, Copy)]
struct Described {
    name: database::queries::mcp_calls::Tool,
    title: &'static str,
    description: &'static str,
    transactions: u16,
}

const fn described<T: Tool>() -> Described {
    assert!(T::TITLE.len() <= TITLE_BYTES_MAX);
    assert!(T::DESCRIPTION.len() <= DESCRIPTION_BYTES_MAX);
    assert!(T::DESCRIPTION.len() > T::TITLE.len());
    Described {
        name: T::NAME,
        title: T::TITLE,
        description: T::DESCRIPTION,
        transactions: T::TRANSACTIONS,
    }
}

macro_rules! named {
    ($($tool:ident: $kind:ty,)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Named {
            $($tool,)+
        }

        impl Named {
            pub const ALL: [Self; [$(stringify!($tool)),+].len()] = [$(Self::$tool),+];

            const fn described(self) -> Described {
                match self {
                    $(Self::$tool => const { described::<$kind>() },)+
                }
            }

            fn schemas(
                self,
                outbox_addresses: &[features::outbox::Address],
            ) -> (serde_json::Value, serde_json::Value) {
                match self {
                    $(Self::$tool => schemas::<$kind>(outbox_addresses),)+
                }
            }

            pub(crate) fn may_be_called(self, live: &features::mcp_tokens::Live) -> bool {
                match self {
                    $(Self::$tool => live.may_call::<$kind>(),)+
                }
            }

            pub(crate) async fn run(
                self,
                state: &crate::mcp::McpState,
                token: &features::mcp_tokens::Token,
                arguments: mcp::Arguments,
            ) -> Ran {
                match self {
                    $(Self::$tool => {
                        run::<$kind>(state, token, arguments).await
                    },)+
                }
            }
        }
    };
}

named! {
    GetSolvency: features::mcp_tools::GetSolvency,
    GetActivity: features::mcp_tools::GetActivity,
    ListPendingMelts: features::mcp_tools::ListPendingMelts,
    ListKeysets: features::mcp_tools::ListKeysets,
    ListCrons: features::mcp_tools::ListCrons,
    ListDeadMessages: features::mcp_tools::ListDeadMessages,
    ListAdminLogs: features::mcp_tools::ListAdminLogs,
    GetControls: features::mcp_tools::GetControls,
}

const fn same(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut index = 0;
    while index < left.len() {
        if left[index] != right[index] {
            return false;
        }
        index += 1;
    }
    true
}

const fn distinct(names: &[&str]) -> bool {
    let mut index = 0;
    while index < names.len() {
        let mut earlier = 0;
        while earlier < index {
            if same(names[earlier], names[index]) {
                return false;
            }
            earlier += 1;
        }
        index += 1;
    }
    true
}

const NAMES: [&str; Named::ALL.len()] = {
    let mut names = [""; Named::ALL.len()];
    let mut index = 0;
    while index < names.len() {
        names[index] = Named::ALL[index].name();
        index += 1;
    }
    names
};

const _: () = assert!(distinct(&NAMES), "a tool's name is its alone");

impl Named {
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.described().name.name()
    }

    #[must_use]
    pub fn of_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    pub(crate) const fn budget(self) -> database::Budget {
        database::Budget::of(TRANSACTIONS_LOGGED + self.described().transactions)
    }

    #[must_use]
    pub fn listed(self, outbox_addresses: &[features::outbox::Address]) -> mcp::Listed {
        let (input, output) = self.schemas(outbox_addresses);
        let Described { name, title, description, transactions: _ } = self.described();
        mcp::Listed { name: name.name(), title, description, input, output, reads_only: true }
    }
}

fn schemas<T: Tool>(
    outbox_addresses: &[features::outbox::Address],
) -> (serde_json::Value, serde_json::Value) {
    (T::Input::schema(outbox_addresses), <T::Output as mcp::schema::Member>::schema())
}

const TRANSACTIONS_LOGGED: u16 = 2;

pub(crate) enum Ran {
    Logged(mcp::ToolAnswer, database::queries::mcp_calls::Outcome),
    NoToken,
    Internal(&'static str),
}

pub const FORBIDDEN: &str = "the admin who made the token doesn't hold the permission of this tool";

fn not_logged(error: &features::mcp_calls::Error) -> Ran {
    tracing::error!(%error, "an MCP call wasn't logged");
    Ran::Internal(match error {
        features::mcp_calls::Error::Database(error) => {
            crate::failure::DatabaseFailure::classify(error).message()
        },
        features::mcp_calls::Error::Seal(_) => crate::failure::INTERNAL,
    })
}

async fn run<T: Tool>(
    state: &crate::mcp::McpState,
    token: &features::mcp_tokens::Token,
    arguments: mcp::Arguments,
) -> Ran {
    let json = arguments.to_json();
    let call = features::mcp_calls::Call {
        token,
        arguments: json.as_bytes(),
        input: T::Input::read(state.outbox_addresses, arguments),
        commit: state.commit,
        trace_id: telemetry::trace_id().and_then(database::queries::admin_logs::TraceId::new),
    };
    let opened = features::mcp_calls::open::<T, _, _>(&state.database, &*state.cipher, call);
    let (opened, caller, input) = match opened.await {
        Ok(features::mcp_calls::OpenOutcome::Opened { opened, caller, input }) => {
            (opened, caller, input)
        },
        Ok(features::mcp_calls::OpenOutcome::Invalid(error)) => {
            return Ran::Logged(
                mcp::ToolAnswer::Erred(format!("invalid arguments: {error}")),
                database::queries::mcp_calls::Outcome::InvalidArguments,
            );
        },
        Ok(features::mcp_calls::OpenOutcome::Forbidden) => {
            return Ran::Logged(
                mcp::ToolAnswer::Erred(format!("{FORBIDDEN}: {}", T::PERMISSION.path())),
                database::queries::mcp_calls::Outcome::Forbidden,
            );
        },
        Ok(features::mcp_calls::OpenOutcome::NoToken) => return Ran::NoToken,
        Err(error) => return not_logged(&error),
    };
    let erred = |message: &str| mcp::ToolAnswer::Erred(message.to_owned());
    let (answer, outcome) = match T::call(state, caller, input).await {
        Called::Answered(output) => (
            mcp::ToolAnswer::Answered(mcp::schema::Member::write(output)),
            database::queries::mcp_calls::Outcome::Answered,
        ),
        Called::Refused(message) => {
            (erred(message), database::queries::mcp_calls::Outcome::Refused)
        },
        Called::Failed(message) => (erred(message), database::queries::mcp_calls::Outcome::Failed),
    };
    if let Err(error) = features::mcp_calls::answer(&state.database, opened, outcome).await {
        tracing::error!(%error, "an MCP call ran and its log has no outcome");
    }
    Ran::Logged(answer, outcome)
}

pub use crate::mcp::tools::answers::GetSolvencyInput;
pub use crate::mcp::tools::answers::SOLVENCY_BUSY;

#[cfg(test)]
mod tests {
    use crate::mcp::tools::ToolInput as _;
    use proptest::strategy::Strategy as _;

    const HANDLED_ADDRESSES: [features::outbox::Address; 2] = [
        features::outbox::Address::new("mint-invoice-requested"),
        features::outbox::Address::new("melt-pay-requested"),
    ];

    fn reads<T: crate::mcp::tools::Tool>(
        outbox_addresses: &[features::outbox::Address],
        arguments: &serde_json::Value,
    ) -> Result<(), String> {
        let arguments = mcp::testing::arguments(arguments.clone()).unwrap();
        T::Input::read(outbox_addresses, arguments).map(|_| ()).map_err(|error| error.to_string())
    }

    fn read_by(
        tool: crate::mcp::tools::Named,
        outbox_addresses: &[features::outbox::Address],
        arguments: &serde_json::Value,
    ) -> Result<(), String> {
        macro_rules! read_by {
            ($($tool:ident: $kind:ty,)+) => {
                match tool {
                    $(crate::mcp::tools::Named::$tool => {
                        reads::<$kind>(outbox_addresses, arguments)
                    },)+
                }
            };
        }
        read_by! {
            GetSolvency: features::mcp_tools::GetSolvency,
            GetActivity: features::mcp_tools::GetActivity,
            ListPendingMelts: features::mcp_tools::ListPendingMelts,
            ListKeysets: features::mcp_tools::ListKeysets,
            ListCrons: features::mcp_tools::ListCrons,
            ListDeadMessages: features::mcp_tools::ListDeadMessages,
            ListAdminLogs: features::mcp_tools::ListAdminLogs,
            GetControls: features::mcp_tools::GetControls,
        }
    }

    fn tool() -> impl proptest::strategy::Strategy<Value = crate::mcp::tools::Named> {
        proptest::sample::select(crate::mcp::tools::Named::ALL.to_vec())
    }

    fn handled_sets()
    -> impl proptest::strategy::Strategy<Value = &'static [features::outbox::Address]> {
        proptest::sample::select(vec![&HANDLED_ADDRESSES[..], &[][..]])
    }

    #[test]
    fn the_tools_are_listed_once_each_in_their_order_and_none_writes() {
        let listed: Vec<_> = crate::mcp::tools::Named::ALL
            .into_iter()
            .map(|tool| {
                let listed = tool.listed(&HANDLED_ADDRESSES);
                (listed.name, listed.reads_only)
            })
            .collect();
        let expected = [
            "get_solvency",
            "get_activity",
            "list_pending_melts",
            "list_keysets",
            "list_crons",
            "list_dead_messages",
            "list_admin_logs",
            "get_controls",
        ];
        assert_eq!(listed, expected.map(|name| (name, true)));
        for tool in crate::mcp::tools::Named::ALL {
            assert_eq!(crate::mcp::tools::Named::of_name(tool.name()), Some(tool));
            let mcp::Listed { input, output, .. } = tool.listed(&HANDLED_ADDRESSES);
            assert_eq!((&input["type"], &output["type"]), (&"object".into(), &"object".into()));
            assert_eq!(input["additionalProperties"], false);
        }
        assert_eq!(crate::mcp::tools::Named::of_name("another"), None);
    }

    #[test]
    fn outbox_addresses_bound_accepts_maximum_distinct_addresses() {
        let addresses = [
            "a-00", "a-01", "a-02", "a-03", "a-04", "a-05", "a-06", "a-07", "a-08", "a-09", "a-10",
            "a-11", "a-12", "a-13", "a-14", "a-15", "a-16", "a-17", "a-18", "a-19", "a-20", "a-21",
            "a-22", "a-23", "a-24", "a-25", "a-26", "a-27", "a-28", "a-29", "a-30", "a-31", "a-32",
            "a-33", "a-34", "a-35", "a-36", "a-37", "a-38", "a-39", "a-40", "a-41", "a-42", "a-43",
            "a-44", "a-45", "a-46", "a-47", "a-48", "a-49", "a-50", "a-51", "a-52", "a-53", "a-54",
            "a-55", "a-56", "a-57", "a-58", "a-59", "a-60", "a-61", "a-62", "a-63",
        ]
        .map(features::outbox::Address::new);
        assert_eq!(addresses.len(), database::queries::outbox::ADDRESSES_MAX);
        crate::mcp::tools::check_outbox_addresses(&addresses);
    }

    #[test]
    #[should_panic(expected = "outbox addresses, past")]
    fn outbox_addresses_bound_rejects_past_maximum() {
        let addresses =
            vec![features::outbox::Address::new("a"); database::queries::outbox::ADDRESSES_MAX + 1];
        crate::mcp::tools::check_outbox_addresses(&addresses);
    }

    #[test]
    #[should_panic(expected = "duplicate outbox address")]
    fn outbox_addresses_bound_rejects_duplicates() {
        let addresses = [
            features::outbox::Address::new("melt-pay-requested"),
            features::outbox::Address::new("melt-pay-requested"),
        ];
        crate::mcp::tools::check_outbox_addresses(&addresses);
    }

    #[test]
    fn a_name_given_twice_is_seen_wherever_it_stands() {
        for names in [&[][..], &["a"], &["a", "b", "ab", ""], &["ab", "ac", "bb"]] {
            assert!(crate::mcp::tools::distinct(names), "{names:?}");
        }
        for names in [&["a", "a"][..], &["a", "b", "b"], &["ab", "b", "ab"], &["", ""]] {
            assert!(!crate::mcp::tools::distinct(names), "{names:?}");
        }
    }

    #[test]
    fn an_argument_out_of_its_bounds_is_named() {
        let logs = crate::mcp::tools::Named::ListAdminLogs;
        for page_size in [0, 101] {
            let refused =
                read_by(logs, &HANDLED_ADDRESSES, &serde_json::json!({ "page_size": page_size }));
            assert_eq!(refused, Err("page_size is not an integer from 1 to 100".to_owned()));
        }
        assert_eq!(
            read_by(logs, &HANDLED_ADDRESSES, &serde_json::json!({ "page_size": 100 })),
            Ok(())
        );
        assert_eq!(
            read_by(
                logs,
                &HANDLED_ADDRESSES,
                &serde_json::json!({
                    "methods": [
                        "DismissMessage",
                        "/serialmint.admin.v1.AdminService/ListAdminLogs",
                        "/cashu_mint.admin.v1.AdminService/GetControls",
                    ],
                    "admin_public_id": "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
                    "response_codes": ["OK", "FAILED_PRECONDITION"],
                    "from": "2024-02-29T00:00:00Z",
                    "to": "2026-12-29T12:34:56.123456789Z",
                })
            ),
            Ok(())
        );
        let too_many_methods: Vec<_> = (0..65).map(|_| "GetControls").collect();
        assert_eq!(
            read_by(logs, &HANDLED_ADDRESSES, &serde_json::json!({ "methods": too_many_methods })),
            Err("methods has more than 64 items".to_owned())
        );
        let too_many_codes: Vec<_> = (0..18).map(|_| "OK").collect();
        assert_eq!(
            read_by(
                logs,
                &HANDLED_ADDRESSES,
                &serde_json::json!({ "response_codes": too_many_codes })
            ),
            Err("response_codes has more than 17 items".to_owned())
        );
        for bad_method in [
            "",
            "getControls",
            "Get_Controls",
            "/serialmint.admin.v1.AdminService/",
            &format!("A{}", "a".repeat(64)),
        ] {
            assert_eq!(
                read_by(logs, &HANDLED_ADDRESSES, &serde_json::json!({ "methods": [bad_method] })),
                Err("methods item 0 is not a method name: an ASCII capital and up to 63 more \
                     ASCII letters and digits"
                    .to_owned()),
                "{bad_method}"
            );
        }
        assert_eq!(
            read_by(
                logs,
                &HANDLED_ADDRESSES,
                &serde_json::json!({ "methods": ["/other.service/GetControls"] })
            ),
            Err("methods item 0 is not a method of serialmint.admin.v1.AdminService or \
                 cashu_mint.admin.v1.AdminService"
                .to_owned())
        );
        for retired_method in [
            "ResolvePendingMelt",
            "/serialmint.admin.v1.AdminService/ResolvePendingMelt",
            "/cashu_mint.admin.v1.AdminService/ResolvePendingMelt",
        ] {
            assert_eq!(
                read_by(
                    logs,
                    &HANDLED_ADDRESSES,
                    &serde_json::json!({ "methods": [retired_method] })
                ),
                Ok(()),
                "{retired_method}"
            );
        }
        for unknown_method in [
            "GetSolvenc",
            "/serialmint.admin.v1.AdminService/GetSolvenc",
            "/cashu_mint.admin.v1.AdminService/GetSolvenc",
        ] {
            assert_eq!(
                read_by(
                    logs,
                    &HANDLED_ADDRESSES,
                    &serde_json::json!({ "methods": [unknown_method] })
                ),
                Err("methods item 0 is not a known admin RPC: GetSolvenc".to_owned()),
                "{unknown_method}"
            );
        }
        assert_eq!(
            read_by(logs, &HANDLED_ADDRESSES, &serde_json::json!({ "methods": [123] })),
            Err("methods item 0 is not an admin RPC method name or full service path".to_owned())
        );
        let method_variants =
            logs.listed(&HANDLED_ADDRESSES).input["properties"]["methods"]["items"]["anyOf"]
                .as_array()
                .unwrap()
                .clone();
        assert_eq!(method_variants.len(), 3);
        let names = features::admin_permissions::Rpc::ALL
            .into_iter()
            .map(features::admin_permissions::Rpc::name)
            .chain(["ResolvePendingMelt"]);
        for (variant, prefix) in method_variants.iter().zip([
            "",
            "/serialmint.admin.v1.AdminService/",
            "/cashu_mint.admin.v1.AdminService/",
        ]) {
            let labels: Vec<_> = names.clone().map(|name| format!("{prefix}{name}")).collect();
            assert_eq!(*variant, serde_json::json!({ "type": "string", "enum": labels }));
        }
        for bad_id in [
            "0190A1B2-C3D4-7E5F-8A6B-7C8D9E0F1A2B",
            "0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b",
            "0190a1b2c3d47e5f8a6b7c8d9e0f1a2b",
            "not-a-uuid",
        ] {
            assert_eq!(
                read_by(
                    logs,
                    &HANDLED_ADDRESSES,
                    &serde_json::json!({ "admin_public_id": bad_id })
                ),
                Err("admin_public_id is not a lowercase version 7 uuid".to_owned()),
                "{bad_id}"
            );
        }
        for bad_code in ["ok", "UNKNOWN_CODE", "0", ""] {
            assert_eq!(
                read_by(
                    logs,
                    &HANDLED_ADDRESSES,
                    &serde_json::json!({ "response_codes": [bad_code] })
                ),
                Err("response_codes item 0 is not a gRPC status code".to_owned()),
                "{bad_code}"
            );
        }
        for good_time in [
            "0001-01-01T00:00:00Z",
            "0001-01-01T02:00:00+02:00",
            "9999-12-31T21:59:59-02:00",
            "2026-01-01T00:00:00+00:00",
            "2026-01-01T00:00:00-00:00",
            "2026-01-01T00:00:00+23:59",
            "2026-01-01T00:00:00-23:59",
            "2026-01-01t00:00:00z",
            "2026-01-01t12:34:56.789+05:30",
        ] {
            for field in ["from", "to"] {
                assert_eq!(
                    read_by(logs, &HANDLED_ADDRESSES, &serde_json::json!({ field: good_time })),
                    Ok(()),
                    "{field}={good_time}"
                );
            }
        }
        assert_eq!(
            read_by(
                logs,
                &HANDLED_ADDRESSES,
                &serde_json::json!({
                    "from": "2026-01-01T02:00:00+02:00",
                    "to": "2026-01-01T00:00:00Z",
                })
            ),
            Ok(())
        );
        assert_eq!(
            read_by(
                logs,
                &HANDLED_ADDRESSES,
                &serde_json::json!({
                    "from": "2026-01-01T02:00:01+02:00",
                    "to": "2026-01-01T00:00:00Z",
                })
            ),
            Err("from must not be after to".to_owned())
        );
        for bad_time in [
            "0000-01-01T00:00:00Z",
            "0001-01-01T00:00:00+02:00",
            "0001-01-01T00:00:59+00:01",
            "9999-12-31T23:59:59-02:00",
            "9999-12-31T23:59:00-00:01",
            "2026/01-01T00:00:00Z",
            "2026-01/01T00:00:00Z",
            "2026-01-01 00:00:00Z",
            "2026-01-01T00-00:00Z",
            "2026-01-01T00:00-00Z",
            "2026-02-29T00:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-01-01T24:00:00Z",
            "2026-01-01T00:00:00+24:00",
            "2026-01-01T00:00:00-00:60",
            "2026-01-01T00:00:00+0200",
            "2026-01-01T00:00:00.Z",
            "2026-01-01T00:00:00.1234567890Z",
        ] {
            for field in ["from", "to"] {
                let expected = format!(
                    "{field} is not an RFC 3339 timestamp (e.g. 2026-01-01T00:00:00Z) in UTC \
                     years 1 to 9999"
                );
                assert_eq!(
                    read_by(logs, &HANDLED_ADDRESSES, &serde_json::json!({ field: bad_time })),
                    Err(expected),
                    "{field}={bad_time}"
                );
            }
        }
        assert_eq!(
            read_by(
                logs,
                &HANDLED_ADDRESSES,
                &serde_json::json!({
                    "from": "2026-01-02T00:00:00Z",
                    "to": "2026-01-01T00:00:00Z",
                })
            ),
            Err("from must not be after to".to_owned())
        );
        let dead = crate::mcp::tools::Named::ListDeadMessages;
        let longest = "9".repeat(18);
        assert_eq!(
            read_by(dead, &HANDLED_ADDRESSES, &serde_json::json!({ "after": longest })),
            Ok(())
        );
        for address in ["mint-invoice-requested", "melt-pay-requested"] {
            assert_eq!(
                read_by(dead, &HANDLED_ADDRESSES, &serde_json::json!({ "address": address })),
                Ok(())
            );
        }
        let expected_handled = "address is not a handled outbox address; this server handles: \
             mint-invoice-requested, melt-pay-requested";
        for address in [
            serde_json::json!(""),
            serde_json::json!("-"),
            serde_json::json!("--"),
            serde_json::json!("-melt"),
            serde_json::json!("melt-"),
            serde_json::json!("melt--pay"),
            serde_json::json!("unknown-handler"),
            serde_json::json!("Melt"),
            serde_json::json!("a_b"),
            serde_json::json!("a b"),
            serde_json::json!("a".repeat(65)),
            serde_json::json!(1),
            serde_json::json!(null),
        ] {
            let refused =
                read_by(dead, &HANDLED_ADDRESSES, &serde_json::json!({ "address": address }));
            assert_eq!(refused, Err(expected_handled.to_owned()), "{address}");
        }
        assert_eq!(read_by(dead, &[], &serde_json::json!({ "after": longest })), Ok(()));
        assert_eq!(
            read_by(dead, &[], &serde_json::json!({ "address": "melt-pay-requested" })),
            Err("address is not a handled outbox address; this server handles no outbox addresses"
                .to_owned())
        );
        assert!(dead.listed(&[]).input["properties"].get("address").is_none());
        assert_eq!(
            dead.listed(&HANDLED_ADDRESSES).input["properties"]["address"]["enum"],
            serde_json::json!(["mint-invoice-requested", "melt-pay-requested"])
        );
        let melts = crate::mcp::tools::Named::ListPendingMelts;
        let cursor = format!("{}:{longest}", "9".repeat(16));
        assert_eq!(
            read_by(melts, &HANDLED_ADDRESSES, &serde_json::json!({ "after": cursor })),
            Ok(())
        );
        for id in ["0", "01", "-1", "+1", " 1", "1.0", "", &"9".repeat(19)] {
            let refused = read_by(dead, &HANDLED_ADDRESSES, &serde_json::json!({ "after": id }));
            let expected = "after is not an id, in 1 to 18 decimal digits without a leading 0";
            assert_eq!(refused, Err(expected.to_owned()), "{id}");
            for cursor in [format!("1:{id}"), id.to_owned(), format!("{id}:"), format!(":{id}")] {
                let refused =
                    read_by(melts, &HANDLED_ADDRESSES, &serde_json::json!({ "after": cursor }));
                let expected = "after is not the next_after of a page before";
                assert_eq!(refused, Err(expected.to_owned()), "{cursor}");
            }
        }
    }

    #[test]
    fn a_cursor_reads_back_and_takes_no_sign_and_no_more_than_16_digits_of_time() {
        let parse = crate::mcp::tools::members::MeltCursor::parse;
        for text in ["0:1", "1:1", "1798237292123456:42", &format!("{}:7", "9".repeat(16))] {
            let cursor = parse(text).unwrap();
            assert_eq!(mcp::schema::Member::write(cursor), text);
        }
        for text in ["-1:1", "+1:1", " 1:1", ":1", &format!("{}:1", "1".repeat(17))] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_timestamp_argument_preserves_fractional_nanoseconds() {
        let value = serde_json::json!("2026-12-29T12:34:56.123456789Z");
        let parsed =
            <crate::mcp::tools::members::Timestamp as mcp::schema::Argument>::read(&value).unwrap();
        assert_eq!(parsed.at().nanosecond(), 123_456_789);
    }

    fn inverted_time_range(tool: crate::mcp::tools::Named, arguments: &serde_json::Value) -> bool {
        use mcp::schema::Argument as _;

        if tool != crate::mcp::tools::Named::ListAdminLogs {
            return false;
        }
        let Some(from) = arguments
            .get("from")
            .and_then(|value| crate::mcp::tools::members::Timestamp::read(value).ok())
        else {
            return false;
        };
        let Some(to) = arguments
            .get("to")
            .and_then(|value| crate::mcp::tools::members::Timestamp::read(value).ok())
        else {
            return false;
        };
        from > to
    }

    proptest::proptest! {
        #[test]
        fn arguments_that_the_input_schema_allows_are_read(
            tool in tool(),
            handled in handled_sets(),
            entropy in proptest::collection::vec(proptest::arbitrary::any::<usize>(), 64),
        ) {
            let schema = tool.listed(handled).input;
            let mut entropy = entropy.into_iter().cycle();
            let arguments =
                mcp::testing::generate(&schema, &mut |below| entropy.next().unwrap() % below);
            proptest::prop_assert_eq!(mcp::testing::conforms(&schema, &arguments), Ok(()));
            let expected = if inverted_time_range(tool, &arguments) {
                Err("from must not be after to".to_owned())
            } else {
                Ok(())
            };
            let read = read_by(tool, handled, &arguments);
            proptest::prop_assert_eq!(read, expected, "{}", arguments);
        }

        #[test]
        fn arguments_are_read_exactly_where_the_input_schema_allows_them(
            tool in tool(),
            handled in handled_sets(),
            members in proptest::collection::btree_map(
                proptest::sample::select(vec![
                    "page_size",
                    "after",
                    "before",
                    "mutations_only",
                    "methods",
                    "admin_public_id",
                    "response_codes",
                    "from",
                    "to",
                    "address",
                    "other",
                ]),
                proptest::prop_oneof![
                    (-3_i64..110).prop_map(serde_json::Value::from),
                    (-3.0_f64..110.0).prop_map(serde_json::Value::from),
                    "[0-9]{0,20}".prop_map(serde_json::Value::from),
                    "[0-9]{0,18}:[0-9]{0,20}".prop_map(serde_json::Value::from),
                    proptest::sample::select(vec![
                        "mint-invoice-requested",
                        "melt-pay-requested",
                        "unknown-handler",
                        "-",
                        "melt--pay",
                    ])
                    .prop_map(serde_json::Value::from),
                    proptest::sample::select(vec![
                        "0190a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
                        "0190A1B2-C3D4-7E5F-8A6B-7C8D9E0F1A2B",
                        "0190a1b2-c3d4-4e5f-8a6b-7c8d9e0f1a2b",
                        "2026-01-02T03:04:05Z",
                        "2024-02-29T23:59:59.123456Z",
                        "2026-02-29T00:00:00Z",
                        "0000-01-01T00:00:00Z",
                        "2026-01-02T03:04:05+00:00",
                        "2026-01-02t03:04:05z",
                        "2026-01-02T03:04:05-05:30",
                        "2026-01-02T03:04:05-00:30",
                        "0001-01-01T00:00:00+02:00",
                        "9999-12-31T23:59:59-02:00",
                    ])
                    .prop_map(serde_json::Value::from),
                    proptest::collection::vec(
                        proptest::sample::select(vec![
                            "GetControls",
                            "GetSolvenc",
                            "ResolvePendingMelt",
                            "/serialmint.admin.v1.AdminService/DismissMessage",
                            "/serialmint.admin.v1.AdminService/GetSolvenc",
                            "/cashu_mint.admin.v1.AdminService/ListAdminLogs",
                            "/other.service/GetControls",
                            "bad_method",
                            "OK",
                            "FAILED_PRECONDITION",
                            "UNKNOWN_CODE",
                        ])
                        .prop_map(serde_json::Value::from),
                        0..4,
                    )
                    .prop_map(serde_json::Value::Array),
                    "[a-zA-Z0-9_-]{0,70}".prop_map(serde_json::Value::from),
                    proptest::arbitrary::any::<bool>().prop_map(serde_json::Value::from),
                    proptest::strategy::Just(serde_json::Value::Null),
                ],
                0..3,
            ),
        ) {
            let members = members.into_iter().map(|(name, value)| (name.to_owned(), value));
            let arguments = serde_json::Value::Object(members.collect());
            let conforms = mcp::testing::conforms(&tool.listed(handled).input, &arguments);
            let read = read_by(tool, handled, &arguments);
            if conforms.is_ok() && inverted_time_range(tool, &arguments) {
                proptest::prop_assert_eq!(
                    read,
                    Err("from must not be after to".to_owned()),
                    "{}",
                    arguments
                );
            } else {
                proptest::prop_assert_eq!(read.is_ok(), conforms.is_ok(), "{}", arguments);
            }
        }
    }
}
