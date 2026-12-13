use diesel::expression_methods::ExpressionMethods as _;

let _ = database::schema::outbox::pause_first_ms.eq(1_i32);
