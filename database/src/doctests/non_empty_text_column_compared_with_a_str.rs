use diesel::expression_methods::ExpressionMethods as _;

let _ = database::schema::mint_quotes::description.eq("raw");
