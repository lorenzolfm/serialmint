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
    code_formatted_for_debugging: fails E0277,
    code_read: runs,
    recovery_code_built_by_hand: fails E0603,
    recovery_code_formatted_for_debugging: fails E0277,
    secret_built_by_hand: fails E0603,
    secret_formatted_for_debugging: fails E0277,
}
