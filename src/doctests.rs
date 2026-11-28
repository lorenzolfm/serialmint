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
            #[allow(non_camel_case_types)]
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
    concurrency_of_zero_slots: fails E0080,
    concurrency_past_slots_max: fails E0080,
    cron_scheduled_by_hand: fails E0603,
    grpc_from_the_library: fails E0433,
    handler_concurrency_within_bounds: runs,
    in_database_handler_of_two_slots: fails E0080,
    send_on_a_read_connection: fails E0308,
    send_on_a_write_connection: runs,
    session_token_built_by_hand: fails E0603,
    session_token_displayed: fails E0277,
    session_token_formatted_for_debugging: fails E0277,
    session_token_read_back: runs,
    slots_built_by_hand: fails E0603,
}
