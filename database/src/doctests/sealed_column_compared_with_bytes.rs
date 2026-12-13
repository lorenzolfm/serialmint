use diesel::expression_methods::ExpressionMethods as _;

let _ = database::schema::key_checks::sensitive.eq(vec![0_u8; 31]);
