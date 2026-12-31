use base64::Engine as _;

pub struct Written {
    pub protocol_version: Option<Vec<u8>>,
    pub method: Option<Vec<u8>>,
    pub name: Option<Vec<u8>>,
    pub body: Vec<u8>,
}

fn once(value: Option<&[u8]>) -> crate::Header<'_> {
    value.map_or(crate::Header::Absent, crate::Header::Once)
}

fn encoded_name(name: &str) -> String {
    let plain = name.bytes().all(|byte| byte.is_ascii_graphic());
    let sentinel = name.starts_with(crate::message::BASE64_OPENS)
        && name.ends_with(crate::message::BASE64_CLOSES);
    if plain && !sentinel && !name.is_empty() {
        name.to_owned()
    } else {
        let encoded = base64::engine::general_purpose::STANDARD.encode(name);
        [crate::message::BASE64_OPENS, &encoded, crate::message::BASE64_CLOSES].concat()
    }
}

impl Written {
    #[must_use]
    pub fn of(message: &crate::Message) -> Self {
        let revision = message.revision();
        let method = message.method().name();
        let (id, mut params) = match message {
            crate::Message::Discover(asked) => (Some(&asked.id), serde_json::Map::new()),
            crate::Message::Initialize(initialize) => {
                let params = serde_json::json!({
                    "protocolVersion": revision.name(),
                    "capabilities": {},
                    "clientInfo": { "name": "a client", "version": "1" },
                });
                let serde_json::Value::Object(params) = params else {
                    unreachable!("an object");
                };
                (Some(&initialize.id), params)
            },
            crate::Message::Ping(asked) => (Some(&asked.id), serde_json::Map::new()),
            crate::Message::ListTools(asking) => (Some(asking.id()), serde_json::Map::new()),
            crate::Message::CallTool(call) => {
                let mut params = serde_json::Map::new();
                let arguments = call.arguments.clone().into_members();
                params.extend([
                    ("name".to_owned(), serde_json::Value::from(call.name.as_str())),
                    ("arguments".to_owned(), serde_json::Value::Object(arguments)),
                ]);
                (Some(call.asking.id()), params)
            },
            crate::Message::Notification(_) => (None, serde_json::Map::new()),
        };
        let is_modern = matches!(revision, crate::Revision::Modern(_));
        if is_modern {
            let meta = serde_json::json!({
                "io.modelcontextprotocol/protocolVersion": revision.name(),
                "io.modelcontextprotocol/clientCapabilities": {},
            });
            params.extend([("_meta".to_owned(), meta)]);
        }
        let mut body = serde_json::Map::new();
        body.extend([
            ("jsonrpc".to_owned(), serde_json::Value::from("2.0")),
            ("method".to_owned(), serde_json::Value::from(method)),
            ("params".to_owned(), serde_json::Value::Object(params)),
        ]);
        body.extend(id.map(|id| ("id".to_owned(), id.write())));
        let names_revision = !matches!(message, crate::Message::Initialize(_));
        let name = match message {
            crate::Message::CallTool(call) if is_modern => {
                Some(encoded_name(call.name.as_str()).into_bytes())
            },
            _ => None,
        };
        Self {
            protocol_version: names_revision.then(|| revision.name().as_bytes().to_vec()),
            method: is_modern.then(|| method.as_bytes().to_vec()),
            name,
            body: serde_json::Value::Object(body).to_string().into_bytes(),
        }
    }

    pub fn parse(&self) -> Result<crate::Message, crate::Refusal> {
        let headers = crate::Headers {
            protocol_version: once(self.protocol_version.as_deref()),
            method: once(self.method.as_deref()),
            name: once(self.name.as_deref()),
        };
        crate::parse(&headers, &self.body)
    }
}

#[must_use]
pub fn arguments(value: serde_json::Value) -> Option<crate::Arguments> {
    match value {
        serde_json::Value::Object(members) => Some(crate::Arguments::of(members)),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_)
        | serde_json::Value::Array(_) => None,
    }
}

struct Piece {
    characters: Vec<char>,
    least: usize,
    most: usize,
}

struct Pattern(Vec<Piece>);

impl Pattern {
    fn read(pattern: &str) -> Self {
        let anchored = pattern.strip_prefix('^').and_then(|rest| rest.strip_suffix('$'));
        let mut rest = anchored.unwrap_or_else(|| unreachable!("{pattern}: anchored at both ends"));
        let mut pieces = Vec::new();
        while let Some(first) = rest.chars().next() {
            let characters;
            if first == '[' {
                let (class, after) = rest[1..]
                    .split_once(']')
                    .unwrap_or_else(|| unreachable!("{pattern}: a class that isn't closed"));
                characters = class_of(class);
                rest = after;
            } else if let Some(escaped) = rest.strip_prefix('\\') {
                let literal = escaped
                    .chars()
                    .next()
                    .unwrap_or_else(|| unreachable!("{pattern}: a trailing escape"));
                assert_eq!(literal, '.', "{pattern}: '\\{literal}' isn't read here");
                characters = vec![literal];
                rest = &escaped[1..];
            } else {
                assert!(
                    first.is_ascii_alphanumeric() || matches!(first, '-' | '_' | ':' | '/'),
                    "{pattern}: '{first}' isn't read here"
                );
                characters = vec![first];
                rest = &rest[1..];
            }
            let (least, most) = if let Some(after) = rest.strip_prefix('?') {
                rest = after;
                (0, 1)
            } else if let Some(after) = rest.strip_prefix('{') {
                let (times, after) = after
                    .split_once('}')
                    .unwrap_or_else(|| unreachable!("{pattern}: a count that isn't closed"));
                rest = after;
                let (least, most) = times.split_once(',').unwrap_or((times, times));
                let count = |text: &str| {
                    text.parse::<usize>().unwrap_or_else(|error| unreachable!("{pattern}: {error}"))
                };
                (count(least), count(most))
            } else {
                (1, 1)
            };
            pieces.push(Piece { characters, least, most });
        }
        Self(pieces)
    }

    fn matches(&self, text: &str) -> bool {
        let text: Vec<char> = text.chars().collect();
        let mut ends = std::collections::BTreeSet::from([0]);
        for piece in &self.0 {
            let mut next = std::collections::BTreeSet::new();
            for start in ends {
                let taken = text[start..]
                    .iter()
                    .take(piece.most)
                    .take_while(|character| piece.characters.contains(character))
                    .count();
                next.extend((piece.least..=taken).map(|count| start + count));
            }
            ends = next;
        }
        ends.contains(&text.len())
    }

    fn generate(&self, pick: &mut dyn FnMut(usize) -> usize) -> String {
        let mut text = String::new();
        for piece in &self.0 {
            for _ in 0..piece.least + pick(piece.most - piece.least + 1) {
                text.push(piece.characters[pick(piece.characters.len())]);
            }
        }
        text
    }
}

fn class_of(class: &str) -> Vec<char> {
    let class: Vec<char> = class.chars().collect();
    let mut characters = Vec::new();
    let mut rest = class.as_slice();
    while let [first, after @ ..] = rest {
        if let ['-', last, after @ ..] = after {
            characters.extend(*first..=*last);
            rest = after;
        } else {
            characters.push(*first);
            rest = after;
        }
    }
    characters
}

fn days_in_month(year: u16, month: u8) -> Option<u8> {
    if year == 0 {
        return None;
    }
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(if leap { 29 } else { 28 }),
        _ => None,
    }
}

fn parse_offset_minutes(text: &str) -> Option<i32> {
    let [sign, h1, h2, b':', m1, m2] = text.as_bytes() else {
        return None;
    };
    let positive = match sign {
        b'+' => true,
        b'-' => false,
        _ => return None,
    };
    if ![h1, h2, m1, m2].into_iter().all(u8::is_ascii_digit) {
        return None;
    }
    let hours = i32::from(h1 - b'0') * 10 + i32::from(h2 - b'0');
    let minutes = i32::from(m1 - b'0') * 10 + i32::from(m2 - b'0');
    if hours > 23 || minutes > 59 {
        return None;
    }
    let total = hours * 60 + minutes;
    Some(if positive { total } else { -total })
}

fn is_date_time(text: &str) -> bool {
    let Some((seconds, rest)) = text.split_at_checked(19) else {
        return false;
    };
    let bytes = seconds.as_bytes();
    if bytes.len() != 19
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return false;
    }
    let digit_ranges = [0..4, 5..7, 8..10, 11..13, 14..16, 17..19];
    if !digit_ranges.into_iter().all(|range| bytes[range].iter().all(u8::is_ascii_digit)) {
        return false;
    }
    let Some((fraction, offset_minutes)) = rest.strip_suffix(['Z', 'z']).map_or_else(
        || {
            let offset_start = rest.len().checked_sub(6)?;
            let (fraction, offset_text) = rest.split_at_checked(offset_start)?;
            Some((fraction, parse_offset_minutes(offset_text)?))
        },
        |fraction| Some((fraction, 0)),
    ) else {
        return false;
    };
    let fraction_is_digits = |fraction: &str| {
        fraction.strip_prefix('.').map_or(fraction.is_empty(), |digits| {
            (1..=9).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
    };
    if !fraction_is_digits(fraction) {
        return false;
    }
    let Ok(year) = seconds[0..4].parse::<u16>() else {
        return false;
    };
    let Ok(month) = seconds[5..7].parse::<u8>() else {
        return false;
    };
    let Ok(day) = seconds[8..10].parse::<u8>() else {
        return false;
    };
    let Ok(hour) = seconds[11..13].parse::<u8>() else {
        return false;
    };
    let Ok(minute) = seconds[14..16].parse::<u8>() else {
        return false;
    };
    let Ok(second) = seconds[17..19].parse::<u8>() else {
        return false;
    };
    let Some(max_day) = days_in_month(year, month) else {
        return false;
    };
    if !((1..=max_day).contains(&day) && hour <= 23 && minute <= 59 && second <= 59) {
        return false;
    }
    let local_minutes = i32::from(hour) * 60 + i32::from(minute);
    if year == 1 && month == 1 && day == 1 && local_minutes < offset_minutes {
        return false;
    }
    if year == 9999 && month == 12 && day == 31 && local_minutes - offset_minutes >= 24 * 60 {
        return false;
    }
    true
}

fn generate_date_time(pick: &mut dyn FnMut(usize) -> usize) -> String {
    let year = u16::try_from(1 + pick(9999))
        .unwrap_or_else(|_| unreachable!("1 + pick(9999) fits in u16"));
    let month =
        u8::try_from(1 + pick(12)).unwrap_or_else(|_| unreachable!("1 + pick(12) fits in u8"));
    let max_day = days_in_month(year, month)
        .unwrap_or_else(|| unreachable!("{year}-{month}: a valid year and month"));
    let day = 1 + pick(usize::from(max_day));
    let hour = pick(24);
    let minute = pick(60);
    let second = pick(60);
    let mut text = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}");
    if pick(2) == 1 {
        text.push('.');
        let digits = 1 + pick(9);
        for _ in 0..digits {
            let picked = pick(10);
            assert!(picked < 10);
            let digit =
                b'0' + u8::try_from(picked).unwrap_or_else(|_| unreachable!("pick(10) < 10"));
            text.push(char::from(digit));
        }
    }
    text.push('Z');
    assert!(is_date_time(&text), "{text}");
    text
}

fn members(schema: &serde_json::Value) -> &serde_json::Map<String, serde_json::Value> {
    schema.as_object().unwrap_or_else(|| unreachable!("{schema}: a schema is an object"))
}

fn count(value: &serde_json::Value) -> usize {
    value
        .as_u64()
        .and_then(|count| usize::try_from(count).ok())
        .unwrap_or_else(|| unreachable!("{value}: a count"))
}

fn text_of(value: &serde_json::Value) -> &str {
    value.as_str().unwrap_or_else(|| unreachable!("{value}: text"))
}

fn is_of_type(value: &serde_json::Value, kind: &str) -> bool {
    match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "integer" => value.as_f64().is_some_and(|number| number.fract() == 0.0),
        other => unreachable!("{other}: a type this checker doesn't know"),
    }
}

pub fn conforms(schema: &serde_json::Value, value: &serde_json::Value) -> Result<(), String> {
    let schema_members = members(schema);
    let must = |held: bool, keyword: &str| {
        if held { Ok(()) } else { Err(format!("{value}: {keyword} of {schema}")) }
    };
    for (keyword, rule) in schema_members {
        match keyword.as_str() {
            "description" => must(rule.is_string(), keyword)?,
            "type" => must(is_of_type(value, text_of(rule)), keyword)?,
            "enum" => {
                let labels = rule.as_array().unwrap_or_else(|| unreachable!("{rule}: labels"));
                must(labels.contains(value), keyword)?;
            },
            "minimum" => {
                must(value.as_f64().is_none_or(|number| Some(number) >= rule.as_f64()), keyword)?;
            },
            "maximum" => {
                must(value.as_f64().is_none_or(|number| Some(number) <= rule.as_f64()), keyword)?;
            },
            "maxLength" => {
                let length = value.as_str().map_or(0, |text| text.chars().count());
                must(length <= count(rule), keyword)?;
            },
            "pattern" => {
                let pattern = Pattern::read(text_of(rule));
                must(value.as_str().is_none_or(|text| pattern.matches(text)), keyword)?;
            },
            "format" => {
                assert_eq!(rule, "date-time", "the one format this checker knows");
                must(value.as_str().is_none_or(is_date_time), keyword)?;
            },
            "maxItems" => {
                must(value.as_array().is_none_or(|items| items.len() <= count(rule)), keyword)?;
            },
            "items" => {
                for item in value.as_array().into_iter().flatten() {
                    conforms(rule, item)?;
                }
            },
            "anyOf" => {
                let any = rule.as_array().unwrap_or_else(|| unreachable!("{rule}: schemas"));
                must(any.iter().any(|schema| conforms(schema, value).is_ok()), keyword)?;
            },
            "required" => {
                for name in rule.as_array().unwrap_or_else(|| unreachable!("{rule}: names")) {
                    let given =
                        value.as_object().is_none_or(|members| members.contains_key(text_of(name)));
                    must(given, keyword)?;
                }
            },
            "properties" => {
                for (name, member) in value.as_object().into_iter().flatten() {
                    if let Some(schema) = members(rule).get(name) {
                        conforms(schema, member)?;
                    }
                }
            },
            "additionalProperties" => {
                assert_eq!(rule, false, "the one rule this checker knows");
                let named = schema_members.get("properties").map(members);
                for name in value.as_object().into_iter().flat_map(serde_json::Map::keys) {
                    let named = named.is_some_and(|named| named.contains_key(name));
                    must(named, keyword)?;
                }
            },
            other => unreachable!("{other}: a keyword this checker doesn't know"),
        }
    }
    Ok(())
}

pub fn generate(
    schema: &serde_json::Value,
    pick: &mut dyn FnMut(usize) -> usize,
) -> serde_json::Value {
    let schema_members = members(schema);
    if let Some(any) = schema_members.get("anyOf") {
        let schemas = any.as_array().unwrap_or_else(|| unreachable!("{any}: schemas"));
        return generate(&schemas[pick(schemas.len())], pick);
    }
    if let Some(labels) = schema_members.get("enum") {
        let labels = labels.as_array().unwrap_or_else(|| unreachable!("{labels}: labels"));
        return labels[pick(labels.len())].clone();
    }
    let rule = |keyword: &str| {
        schema_members.get(keyword).unwrap_or_else(|| unreachable!("{schema}: {keyword} is given"))
    };
    match text_of(rule("type")) {
        "integer" => {
            let (least, most) = (count(rule("minimum")), count(rule("maximum")));
            let whole = least + pick(most - least + 1);
            if pick(4) == 0 {
                let text = format!("{whole}.0");
                serde_json::from_str(&text).unwrap_or_else(|error| unreachable!("{text}: {error}"))
            } else {
                serde_json::Value::from(whole)
            }
        },
        "boolean" => serde_json::Value::Bool(pick(2) == 0),
        "string" => {
            if let Some(format) = schema_members.get("format") {
                assert_eq!(format, "date-time", "the one format this generator knows");
                serde_json::Value::from(generate_date_time(pick))
            } else {
                serde_json::Value::from(Pattern::read(text_of(rule("pattern"))).generate(pick))
            }
        },
        "array" => {
            let most = count(rule("maxItems"));
            let item_schema = rule("items");
            let length = pick(most + 1);
            serde_json::Value::Array((0..length).map(|_| generate(item_schema, pick)).collect())
        },
        "object" => {
            let required = rule("required").as_array().unwrap_or_else(|| unreachable!("names"));
            let mut generated = serde_json::Map::new();
            for (name, schema) in members(rule("properties")) {
                if required.iter().any(|required| required == name) || pick(2) == 0 {
                    generated.extend([(name.clone(), generate(schema, pick))]);
                }
            }
            serde_json::Value::Object(generated)
        },
        other => unreachable!("{other}: a type an argument isn't of"),
    }
}
