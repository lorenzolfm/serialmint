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
    legacy_request_answered_as_modern: fails E0308,
    legacy_request_answered_in_its_shape: runs,
    message_parsed_from_a_body: runs,
    tool_answer_with_a_forgotten_schema: fails E0277,
}
