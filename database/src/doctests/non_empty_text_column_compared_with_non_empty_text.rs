use diesel::expression_methods::ExpressionMethods as _;

let text = database::types::NonEmptyText::try_from("typed".to_owned()).unwrap();
let _ = database::schema::mint_quotes::description.eq(text);
