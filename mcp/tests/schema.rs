use mcp::schema::Input as _;
use mcp::schema::Member as _;

mcp::input! {
    struct Asked {
        size: mcp::schema::Whole<2, 9> = "How many",
        most: Option<mcp::schema::Whole<0, 4_294_967_295>> = "At most",
    }
}

mcp::input! {
    struct Nothing {}
}

mcp::input! {
    struct Switched {
        on: bool = "Whether it is on",
        whole: Option<bool> = "Whether it is whole",
    }
}

mcp::input! {
    struct Listed {
        flags: mcp::schema::Page<bool, 2> = "The flags",
    }
}

mcp::output! {
    struct Answered {
        texts: mcp::schema::Page<mcp::schema::Excerpt<3>, 2> = "The texts",
        count: i32 = "How many",
        last: Option<bool> = "Whether it is the last",
    }
}

#[cfg(test)]
fn read(arguments: serde_json::Value) -> Result<Asked, String> {
    let arguments = mcp::testing::arguments(arguments).unwrap();
    Asked::read(arguments).map_err(|error| error.to_string())
}

#[test]
fn an_input_schema_names_each_argument() {
    let expected = serde_json::json!({
        "type": "object",
        "properties": {
            "size": { "type": "integer", "minimum": 2, "maximum": 9, "description": "How many" },
            "most": {
                "type": "integer",
                "minimum": 0,
                "maximum": 4_294_967_295_u32,
                "description": "At most",
            },
        },
        "required": ["size"],
        "additionalProperties": false,
    });
    assert_eq!(Asked::schema(), expected);
    let nothing = serde_json::json!({
        "type": "object", "properties": {}, "required": [], "additionalProperties": false,
    });
    assert_eq!(Nothing::schema(), nothing);
    let given = mcp::testing::arguments(serde_json::json!({})).unwrap();
    assert_eq!(Nothing::read(given), Ok(Nothing {}));
}

#[test]
fn arguments_are_read_as_their_schema_says() {
    let asked = read(serde_json::json!({ "size": 2 })).unwrap();
    assert_eq!((asked.size.get(), asked.most), (2, None));
    let asked = read(serde_json::json!({ "size": 9.0, "most": u32::MAX })).unwrap();
    assert_eq!(asked.size.get(), 9);
    assert_eq!(asked.most.map(mcp::schema::Whole::get), Some(u32::MAX));
    let asked = read(serde_json::json!({ "size": 9, "most": 4_294_967_295.0 })).unwrap();
    assert_eq!(asked.most.map(mcp::schema::Whole::get), Some(u32::MAX));
    let out_of_bounds = "size is not an integer from 2 to 9";
    for size in [
        serde_json::json!(1),
        serde_json::json!(10),
        serde_json::json!(-2),
        serde_json::json!(2.5),
        serde_json::json!(4_294_967_298_u64),
        serde_json::json!(4_294_967_298.0),
        serde_json::json!("2"),
        serde_json::json!(null),
    ] {
        let given = serde_json::json!({ "size": size });
        assert_eq!(read(given.clone()), Err(out_of_bounds.to_owned()), "{given}");
        assert!(mcp::testing::conforms(&Asked::schema(), &given).is_err(), "{given}");
    }
    assert_eq!(read(serde_json::json!({})), Err("size is required".to_owned()));
    let null = serde_json::json!({ "size": 2, "most": null });
    assert_eq!(
        read(null),
        Err("most is not an integer from 0 to 4294967295".to_owned()),
        "an argument left out isn't null"
    );
    let unknown = serde_json::json!({ "size": 2, "siize": 3 });
    assert_eq!(read(unknown), Err(r#"unknown argument "siize""#.to_owned()));
}

#[test]
fn unknown_arguments_are_sorted_quoted_and_bounded() {
    let multiple = serde_json::json!({ "size": 2, "zeta": 1, "alpha": 2, "beta": 3 });
    assert_eq!(read(multiple), Err(r#"unknown arguments "alpha", "beta", "zeta""#.to_owned()));

    let empty = serde_json::json!({ "size": 2, "": 1 });
    assert_eq!(read(empty), Err(r#"unknown argument """#.to_owned()));

    let special = serde_json::json!({ "size": 2, " ": 1, "a\nb": 2, "c\"d": 3, "\t": 4 });
    assert_eq!(read(special), Err(r#"unknown arguments "\t", " ", "a\nb", "c\"d""#.to_owned()));

    let exact_len = "a".repeat(64);
    let exact = serde_json::json!({ "size": 2, exact_len.clone(): 1 });
    assert_eq!(read(exact), Err(format!("unknown argument \"{exact_len}\"")));

    let long_ascii = "a".repeat(65);
    let truncated_ascii = serde_json::json!({ "size": 2, long_ascii: 1 });
    assert_eq!(read(truncated_ascii), Err(format!("unknown argument \"{exact_len}\"...")));

    let exact_utf8 = "é".repeat(64);
    let exact_utf8_given = serde_json::json!({ "size": 2, exact_utf8.clone(): 1 });
    assert_eq!(read(exact_utf8_given), Err(format!("unknown argument \"{exact_utf8}\"")));

    let long_utf8 = "é".repeat(65);
    let truncated_utf8 = serde_json::json!({ "size": 2, long_utf8: 1 });
    assert_eq!(read(truncated_utf8), Err(format!("unknown argument \"{exact_utf8}\"...")));

    let max_escaped_prefix = "\u{10ffff}".repeat(64);
    let max_escaped_long = "\u{10ffff}".repeat(65);
    let truncated_escaped = serde_json::json!({ "size": 2, max_escaped_long: 1 });
    assert_eq!(read(truncated_escaped), Err(format!("unknown argument {max_escaped_prefix:?}...")));

    let at_cap = serde_json::json!({
        "size": 2,
        "e": 5,
        "b": 2,
        "d": 4,
        "a": 1,
        "c": 3,
    });
    assert_eq!(read(at_cap), Err(r#"unknown arguments "a", "b", "c", "d", "e""#.to_owned()));

    let one_over_cap = serde_json::json!({
        "size": 2,
        "f": 6,
        "e": 5,
        "b": 2,
        "d": 4,
        "a": 1,
        "c": 3,
    });
    assert_eq!(
        read(one_over_cap),
        Err(r#"unknown arguments "a", "b", "c", "d", "e" and 1 more"#.to_owned())
    );

    let two_over_cap = serde_json::json!({
        "size": 2,
        "g": 7,
        "f": 6,
        "e": 5,
        "b": 2,
        "d": 4,
        "a": 1,
        "c": 3,
    });
    assert_eq!(
        read(two_over_cap),
        Err(r#"unknown arguments "a", "b", "c", "d", "e" and 2 more"#.to_owned())
    );
}

#[test]
fn a_switch_is_true_or_false_and_nothing_else() {
    let read = |arguments: serde_json::Value| {
        let arguments = mcp::testing::arguments(arguments).unwrap();
        Switched::read(arguments).map_err(|error| error.to_string())
    };
    let on = Switched { on: true, whole: Some(false) };
    assert_eq!(read(serde_json::json!({ "on": true, "whole": false })), Ok(on));
    assert_eq!(read(serde_json::json!({ "on": false })), Ok(Switched { on: false, whole: None }));
    for given in [serde_json::json!(1), serde_json::json!("true"), serde_json::json!(null)] {
        let given = serde_json::json!({ "on": given });
        assert_eq!(read(given.clone()), Err("on is not a boolean".to_owned()), "{given}");
        assert!(mcp::testing::conforms(&Switched::schema(), &given).is_err(), "{given}");
    }
    assert_eq!(read(serde_json::json!({})), Err("on is required".to_owned()));
}

#[test]
fn a_page_argument_is_bounded_and_returns_its_items() {
    let expected = serde_json::json!({
        "type": "object",
        "properties": {
            "flags": {
                "type": "array",
                "items": { "type": "boolean" },
                "maxItems": 2,
                "description": "The flags",
            },
        },
        "required": ["flags"],
        "additionalProperties": false,
    });
    assert_eq!(Listed::schema(), expected);
    let read = |arguments: serde_json::Value| {
        let arguments = mcp::testing::arguments(arguments).unwrap();
        Listed::read(arguments).map(|listed| listed.flags.into_vec()).map_err(|e| e.to_string())
    };
    assert_eq!(read(serde_json::json!({ "flags": [] })), Ok(vec![]));
    assert_eq!(read(serde_json::json!({ "flags": [true, false] })), Ok(vec![true, false]));
    assert_eq!(
        read(serde_json::json!({ "flags": [true, false, true] })),
        Err("flags has more than 2 items".to_owned())
    );
    assert_eq!(read(serde_json::json!({ "flags": true })), Err("flags is not an array".to_owned()));
    assert_eq!(
        read(serde_json::json!({ "flags": [1] })),
        Err("flags item 0 is not a boolean".to_owned())
    );
}

#[test]
fn an_answer_is_written_as_its_schema_says() {
    let excerpt = mcp::schema::Excerpt::of;
    let texts = mcp::schema::Page::new(vec![excerpt("abcd"), excerpt("é")]).unwrap();
    let answered = Answered { texts, count: i32::MIN, last: None };
    let expected = serde_json::json!({ "texts": ["abc", "é"], "count": i32::MIN, "last": null });
    let written = answered.write();
    assert_eq!(written, expected);
    assert_eq!(mcp::testing::conforms(&Answered::schema(), &written), Ok(()));
    let texts = mcp::schema::Page::new(Vec::new()).unwrap();
    let written = Answered { texts, count: i32::MAX, last: Some(true) }.write();
    assert_eq!(written["last"], true);
    assert_eq!(mcp::testing::conforms(&Answered::schema(), &written), Ok(()));
    assert_eq!(Answered::schema()["properties"]["last"]["description"], "Whether it is the last");
    let too_many = vec![excerpt("a"), excerpt("b"), excerpt("c")];
    assert_eq!(mcp::schema::Page::<_, 2>::new(too_many), None);
}

#[test]
fn an_excerpt_says_whether_it_is_the_whole_text() {
    for (text, whole) in [("", true), ("abc", true), ("éèê", true), ("abcd", false)] {
        assert_eq!(mcp::schema::Excerpt::<3>::of(text).is_whole(text), whole, "{text}");
    }
}

#[test]
fn the_checker_refuses_what_a_schema_does() {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "at": { "type": "string", "format": "date-time" },
            "id": { "type": "string", "pattern": "^a-?[0-9a-c]{2}x{1,3}$" },
            "text": { "type": "string", "maxLength": 2 },
            "list": { "type": "array", "items": { "type": "boolean" }, "maxItems": 1 },
            "either": { "anyOf": [{ "type": "null" }, { "type": "integer", "minimum": 3 }] },
            "choice": { "type": "string", "enum": ["one", "two"] },
            "cursor": { "type": "string", "pattern": "^[0-9]{1,2}:[1-9]$" },
        },
        "required": [],
        "additionalProperties": false,
    });
    for (value, conforms) in [
        (serde_json::json!({}), true),
        (serde_json::json!([]), false),
        (serde_json::json!({ "other": 1 }), false),
        (serde_json::json!({ "at": "2026-12-22T01:02:03Z" }), true),
        (serde_json::json!({ "at": "2026-12-22t01:02:03z" }), true),
        (serde_json::json!({ "at": "2026-12-22T01:02:03+00:00" }), true),
        (serde_json::json!({ "at": "2026-12-22T01:02:03-00:00" }), true),
        (serde_json::json!({ "at": "2026-12-22T01:02:03+23:59" }), true),
        (serde_json::json!({ "at": "2026-12-22T01:02:03-23:59" }), true),
        (serde_json::json!({ "at": "2026-12-22t01:02:03.45+05:30" }), true),
        (serde_json::json!({ "at": "2026-12-22T01:02:03.45Z" }), true),
        (serde_json::json!({ "at": "0001-01-01T00:00:00Z" }), true),
        (serde_json::json!({ "at": "0001-01-01T00:00:00+00:00" }), true),
        (serde_json::json!({ "at": "0001-01-01T00:01:00+00:01" }), true),
        (serde_json::json!({ "at": "0001-01-01T00:00:00+02:00" }), false),
        (serde_json::json!({ "at": "0001-01-01T00:00:59+00:01" }), false),
        (serde_json::json!({ "at": "0001-01-01T00:01:59+00:02" }), false),
        (serde_json::json!({ "at": "9999-12-31T23:58:59-00:01" }), true),
        (serde_json::json!({ "at": "9999-12-31T23:59:59-02:00" }), false),
        (serde_json::json!({ "at": "9999-12-31T23:59:00-00:01" }), false),
        (serde_json::json!({ "at": "0000-01-01T00:00:00Z" }), false),
        (serde_json::json!({ "at": "2026-12-22T01:02:03+24:00" }), false),
        (serde_json::json!({ "at": "2026-12-22T01:02:03-00:60" }), false),
        (serde_json::json!({ "at": "2026-12-22T01:02:03+0200" }), false),
        (serde_json::json!({ "at": "2000-02-29T00:00:00Z" }), true),
        (serde_json::json!({ "at": "2024-02-29T00:00:00Z" }), true),
        (serde_json::json!({ "at": "2100-02-29T00:00:00Z" }), false),
        (serde_json::json!({ "at": "2026-02-28T00:00:00Z" }), true),
        (serde_json::json!({ "at": "2026-02-29T00:00:00Z" }), false),
        (serde_json::json!({ "at": "2026-04-30T00:00:00Z" }), true),
        (serde_json::json!({ "at": "2026-04-31T00:00:00Z" }), false),
        (serde_json::json!({ "at": "2026-01-00T00:00:00Z" }), false),
        (serde_json::json!({ "at": "2026-00-01T00:00:00Z" }), false),
        (serde_json::json!({ "at": "2026-13-01T00:00:00Z" }), false),
        (serde_json::json!({ "at": "2026-01-01T23:59:59.123456789Z" }), true),
        (serde_json::json!({ "at": "2026-01-01T24:00:00Z" }), false),
        (serde_json::json!({ "at": "2026-01-01T00:60:00Z" }), false),
        (serde_json::json!({ "at": "2026-01-01T00:00:60Z" }), false),
        (serde_json::json!({ "at": "2026-01-01T00:00:00.1234567890Z" }), false),
        (serde_json::json!({ "at": "2026-12-22T01:02:03.Z" }), false),
        (serde_json::json!({ "at": "2026-12-22T01:02:03" }), false),
        (serde_json::json!({ "at": "2026/12-22T01:02:03Z" }), false),
        (serde_json::json!({ "at": "2026-12/22T01:02:03Z" }), false),
        (serde_json::json!({ "at": "2026-12-22 01:02:03Z" }), false),
        (serde_json::json!({ "at": "2026-12-22T01-02:03Z" }), false),
        (serde_json::json!({ "at": "2026-12-22T01:02-03Z" }), false),
        (serde_json::json!({ "id": "a-9cx" }), true),
        (serde_json::json!({ "id": "a00xxx" }), true),
        (serde_json::json!({ "id": "a00xxxx" }), false),
        (serde_json::json!({ "id": "a0dx" }), false),
        (serde_json::json!({ "id": "a00" }), false),
        (serde_json::json!({ "text": "éé" }), true),
        (serde_json::json!({ "text": "abc" }), false),
        (serde_json::json!({ "list": [true] }), true),
        (serde_json::json!({ "list": [true, true] }), false),
        (serde_json::json!({ "list": [1] }), false),
        (serde_json::json!({ "either": null }), true),
        (serde_json::json!({ "choice": "two" }), true),
        (serde_json::json!({ "choice": "three" }), false),
        (serde_json::json!({ "cursor": "10:9" }), true),
        (serde_json::json!({ "cursor": "10-9" }), false),
        (serde_json::json!({ "either": 3 }), true),
        (serde_json::json!({ "either": 2 }), false),
    ] {
        let checked = mcp::testing::conforms(&schema, &value);
        assert_eq!(checked.is_ok(), conforms, "{value}: {checked:?}");
    }
}

#[test]
fn the_generator_reaches_each_end_of_what_a_schema_allows() {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "text": { "type": "string", "pattern": "^x{2,4}y?$" },
            "whole": { "type": "integer", "minimum": 2, "maximum": 5 },
            "sure": { "type": "boolean" },
        },
        "required": ["text"],
        "additionalProperties": false,
    });
    let least = mcp::testing::generate(&schema, &mut |_| 0);
    assert_eq!(least, serde_json::json!({ "text": "xx", "whole": 2.0, "sure": true }));
    let most = mcp::testing::generate(&schema["properties"]["whole"], &mut |below| below - 1);
    assert_eq!(most, serde_json::json!(5));
    let most = mcp::testing::generate(&schema["properties"]["sure"], &mut |below| below - 1);
    assert_eq!(most, serde_json::json!(false));
    let most = mcp::testing::generate(&schema, &mut |below| below - 1);
    assert_eq!(most, serde_json::json!({ "text": "xxxxy" }));
    let at = serde_json::json!({ "type": "string", "format": "date-time" });
    assert_eq!(mcp::testing::generate(&at, &mut |_| 0), serde_json::json!("0001-01-01T00:00:00Z"));
    let mut lower_z = [0, 0, 0, 0, 0, 0, 0, 0, 1].into_iter();
    assert_eq!(
        mcp::testing::generate(&at, &mut |_| lower_z.next().unwrap()),
        serde_json::json!("0001-01-01T00:00:00z")
    );
    assert_eq!(lower_z.next(), None);
    assert_eq!(
        mcp::testing::generate(&at, &mut |below| below - 1),
        serde_json::json!("9999-12-31t23:59:59.999999999+23:59")
    );
    let mut picks = [0, 0, 0, 0, 0, 0, 0, 0, 2, 1, 0, 1].into_iter();
    assert_eq!(
        mcp::testing::generate(&at, &mut |_| picks.next().unwrap()),
        serde_json::json!("0001-01-01T00:00:00Z"),
        "an offset that leaves UTC years 1 to 9999 gives way to Z"
    );
    assert_eq!(picks.next(), None);
    let list =
        serde_json::json!({ "type": "array", "items": { "type": "boolean" }, "maxItems": 2 });
    assert_eq!(mcp::testing::generate(&list, &mut |_| 0), serde_json::json!([]));
    assert_eq!(
        mcp::testing::generate(&list, &mut |below| below - 1),
        serde_json::json!([false, false])
    );
    let choice = serde_json::json!({ "type": "string", "enum": ["one", "two"] });
    assert_eq!(mcp::testing::generate(&choice, &mut |_| 0), serde_json::json!("one"));
    assert_eq!(mcp::testing::generate(&choice, &mut |below| below - 1), serde_json::json!("two"));
    let either = serde_json::json!({
        "anyOf": [{ "type": "string", "enum": ["a"] }, { "type": "string", "enum": ["b"] }],
    });
    assert_eq!(mcp::testing::generate(&either, &mut |_| 0), serde_json::json!("a"));
    assert_eq!(mcp::testing::generate(&either, &mut |below| below - 1), serde_json::json!("b"));
}

#[test]
fn optional_choice_builds_an_optional_enum_schema_and_take_optional_reads_it() {
    let schema = mcp::schema::object(vec![mcp::schema::Property::optional_choice(
        "address",
        "Which handler",
        &["alpha", "beta"],
    )]);
    assert_eq!(
        schema,
        serde_json::json!({
            "type": "object",
            "properties": {
                "address": {
                    "type": "string",
                    "enum": ["alpha", "beta"],
                    "description": "Which handler",
                },
            },
            "required": [],
            "additionalProperties": false,
        })
    );
    let read = |value: serde_json::Value| {
        let mut given = mcp::testing::arguments(value).unwrap().given();
        let taken = given.take_optional("address", |raw| match raw.as_str() {
            Some("alpha") => Ok(1_u8),
            Some("beta") => Ok(2_u8),
            _ => Err(mcp::schema::Invalid::new("is unknown")),
        })?;
        given.finish()?;
        Ok::<_, mcp::schema::Invalid>(taken)
    };
    assert_eq!(read(serde_json::json!({})), Ok(None));
    assert_eq!(read(serde_json::json!({ "address": "beta" })), Ok(Some(2)));
    assert_eq!(
        read(serde_json::json!({ "address": "gamma" })).unwrap_err().to_string(),
        "address is unknown"
    );
}

#[test]
#[should_panic(expected = "an enum schema has at least one choice")]
fn optional_choice_rejects_empty_choices() {
    drop(mcp::schema::Property::optional_choice("address", "Which handler", &[]));
}

#[test]
#[should_panic(expected = "duplicate choice")]
fn optional_choice_rejects_duplicate_choices() {
    drop(mcp::schema::Property::optional_choice("address", "Which handler", &["alpha", "alpha"]));
}
