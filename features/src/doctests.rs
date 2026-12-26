macro_rules! doctests {
    (@kind runs) => {
        ""
    };
    (@kind compiles) => {
        "no_run"
    };
    (@kind fails $code:ident) => {
        concat!("compile_fail,", stringify!($code))
    };
    ($($name:ident: $kind:ident $($code:ident)?,)+) => {
        $(
            #[expect(
                non_camel_case_types,
                reason = "doctest struct names match snake_case doctest filenames"
            )]
            #[doc = concat!(
                "```",
                doctests!(@kind $kind $($code)?),
                "\n",
                include_str!(concat!("doctests/", stringify!($name), ".rs")),
                "```",
            )]
            pub struct $name;
        )+
    };
}

doctests! {
    cron_scheduled_by_hand: fails E0451,
    derived_keyset_displayed: fails E0277,
    derived_keyset_formatted_for_debugging: fails E0277,
    mcp_call_with_another_tool_s_caller: fails E0308,
    mcp_call_with_the_tool_s_own_caller: compiles,
    mcp_caller_built_by_hand: fails E0451,
    mcp_token_displayed: fails E0277,
    mcp_token_formatted_for_debugging: fails E0277,
    mcp_token_read_back: runs,
    mint_keys_displayed: fails E0277,
    mint_keys_formatted_for_debugging: fails E0277,
    send_on_a_read_connection: fails E0308,
    send_on_a_write_connection: runs,
    session_token_built_by_hand: fails E0603,
    session_token_displayed: fails E0277,
    session_token_formatted_for_debugging: fails E0277,
    session_token_read_back: runs,
}
