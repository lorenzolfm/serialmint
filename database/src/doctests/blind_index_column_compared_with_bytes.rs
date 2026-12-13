use diesel::expression_methods::ExpressionMethods as _;

let _ = database::schema::admin_users::email_blind_index.eq([0_u8; 32]);
