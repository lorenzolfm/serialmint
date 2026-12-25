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
    assert_eq!(
        read(unknown),
        Err("an argument the tool's input schema doesn't name was given".to_owned())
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
        (serde_json::json!({ "at": "2026-12-22T01:02:03.45Z" }), true),
        (serde_json::json!({ "at": "2026-12-22T01:02:03.Z" }), false),
        (serde_json::json!({ "at": "2026-12-22T01:02:03" }), false),
        (serde_json::json!({ "at": "2026-12-22 01:02:03Z" }), false),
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
}
