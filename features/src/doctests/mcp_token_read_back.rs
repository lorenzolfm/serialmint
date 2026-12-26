let text = format!("{}{}", features::mcp_tokens::PREFIX, "A".repeat(43));
let token = features::mcp_tokens::Token::from_text(&text).unwrap();
assert_eq!(*token.to_text(), text);
