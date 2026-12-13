use diesel::expression_methods::ExpressionMethods as _;

let _ = database::schema::outbox::tries_max.eq(1_i16);
