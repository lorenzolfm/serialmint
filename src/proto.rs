//! The generated code.

#[expect(
    clippy::pedantic,
    clippy::allow_attributes,
    clippy::allow_attributes_without_reason,
    clippy::as_conversions,
    reason = "it is generated, so there is nothing here to change"
)]
mod generated {
    tonic::include_proto!("scaffold.v1");
}

pub use generated::*;

pub const FILE_DESCRIPTOR_SET: &[u8] = tonic::include_file_descriptor_set!("scaffold.v1");
