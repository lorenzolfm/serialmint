fn name(text: &str) -> Result<String, database::queries::mcp_tokens::NotAName> {
    database::queries::mcp_tokens::Name::try_from(text.to_owned()).map(|name| (*name).to_owned())
}

#[test]
fn a_name_is_1_to_64_plain_characters() {
    let longest = "a".repeat(database::queries::mcp_tokens::NAME_BYTES_MAX);
    for text in ["a", "9", "Claude Code on my_laptop-2.0", &longest] {
        assert_eq!(name(text).as_deref(), Ok(text));
    }
    let too_long = format!("{longest}a");
    for text in ["", " a", "-a", "a\n", "a\0", "é", "a\"", "a/b", &too_long] {
        assert_eq!(name(text), Err(database::queries::mcp_tokens::NotAName), "{text:?}");
    }
    assert_eq!(
        database::queries::mcp_tokens::NotAName.to_string(),
        "an MCP token's name is an ASCII letter or digit and up to 63 more ASCII letters, digits, \
         spaces, '.', '_' and '-'"
    );
}

#[test]
fn a_tool_is_1_to_64_lowercase_characters() {
    let longest: &'static str = "a_123456789_123456789_123456789_123456789_123456789_123456789_12";
    assert_eq!(longest.len(), database::queries::mcp_calls::TOOL_BYTES_MAX);
    for text in ["a", "get_solvency", "z9_", longest] {
        let tool = database::queries::mcp_calls::Tool::new(text);
        assert_eq!(tool.map(database::queries::mcp_calls::Tool::name), Ok(text));
    }
    let too_long: &'static str =
        "a_123456789_123456789_123456789_123456789_123456789_123456789_123";
    for text in ["", "_a", "9a", "A", "aB", "a-b", "a b", "é", too_long] {
        let refused = Err(database::queries::mcp_calls::NotATool);
        assert_eq!(database::queries::mcp_calls::Tool::new(text), refused, "{text:?}");
    }
    assert_eq!(
        database::queries::mcp_calls::NotATool.to_string(),
        "a tool's name is a lowercase ASCII letter and up to 63 more lowercase ASCII letters, \
         digits and '_'"
    );
}

#[test]
fn an_expiry_says_why_it_is_none() {
    assert_eq!(
        database::queries::mcp_tokens::NotAnExpiry::NotAfterNow.to_string(),
        "an MCP token expires after it is made"
    );
    assert_eq!(
        database::queries::mcp_tokens::NotAnExpiry::PastTheMax.to_string(),
        "an MCP token expires at most 30 days after it is made"
    );
}

#[test]
fn a_digest_is_never_formatted() {
    let token = [7; database::queries::mcp_tokens::TOKEN_BYTES];
    let digest = database::queries::mcp_tokens::TokenDigest::digest(&token);
    assert_eq!(format!("{digest:?}"), "TokenDigest(..)");
}
