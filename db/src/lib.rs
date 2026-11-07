// diesel runs rustfmt only when it finds one, and neither `dev schema` nor the migrations check
// has one on its PATH, so both write the same bytes. Those aren't what rustfmt would leave, as it
// takes the last blank line off, so it stays out of this file.
#[rustfmt::skip]
#[allow(
    clippy::allow_attributes,
    clippy::wildcard_imports,
    reason = "diesel::table! writes a wildcard import for each table, and with no table an \
              `expect` would go unfulfilled"
)]
pub mod schema;

mod allows;

#[cfg(feature = "testing")]
pub mod testing;

// cargo warns of a dependency that nothing uses, and the schema uses diesel from its first table
// on. There is no table yet.
use diesel as _;
