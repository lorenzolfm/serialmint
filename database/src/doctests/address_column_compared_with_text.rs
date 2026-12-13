use diesel::expression_methods::ExpressionMethods as _;

let _ = database::schema::outbox::address.eq("quote-paid");
