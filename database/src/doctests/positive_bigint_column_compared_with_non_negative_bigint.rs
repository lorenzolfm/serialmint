use diesel::expression_methods::ExpressionMethods as _;

let zero = database::types::NonNegativeBigint::try_from(0).unwrap();
let _ = database::schema::mint_quotes::amount.eq(zero);
