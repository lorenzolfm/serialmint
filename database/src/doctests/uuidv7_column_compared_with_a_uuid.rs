use diesel::expression_methods::ExpressionMethods as _;

let _ = database::schema::admin_users::public_id.eq(uuid::Uuid::nil());
