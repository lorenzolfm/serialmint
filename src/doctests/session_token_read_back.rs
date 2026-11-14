let text = "A".repeat(43);
let token = scaffold::features::admin_sessions::Token::from_text(&text).unwrap();
assert_eq!(token.to_text().as_str(), text);
