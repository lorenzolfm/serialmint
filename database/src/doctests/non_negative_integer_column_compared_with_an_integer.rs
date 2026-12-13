use diesel::expression_methods::ExpressionMethods as _;

let _ = database::schema::outbox::revivals.eq(0_i32);
