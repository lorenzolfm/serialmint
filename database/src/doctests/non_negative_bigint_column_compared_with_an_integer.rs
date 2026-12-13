use diesel::expression_methods::ExpressionMethods as _;

let _ = database::schema::mint_quotes::amount_paid.eq(0_i64);
