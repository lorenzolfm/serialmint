use diesel::expression_methods::ExpressionMethods as _;

let _ = database::schema::outbox::attempts.eq(0_i16);
