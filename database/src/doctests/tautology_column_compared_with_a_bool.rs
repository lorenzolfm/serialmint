use diesel::expression_methods::ExpressionMethods as _;

let _ = database::schema::key_checks::id.eq(true);
