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
    keypair_built_by_hand: fails E0451,
    keypair_displayed: fails E0277,
    keypair_formatted_for_debugging: fails E0277,
    keyset_id_built_by_hand: fails E0423,
    keyset_keys_built_by_hand: fails E0423,
    secret_key_built_by_hand: fails E0423,
    secret_key_displayed: fails E0277,
    secret_key_formatted_for_debugging: fails E0277,
    seed_built_by_hand: fails E0603,
    seed_displayed: fails E0277,
    seed_formatted_for_debugging: fails E0277,
    unit_built_by_hand: fails E0451,
}
