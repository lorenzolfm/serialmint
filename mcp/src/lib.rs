mod answer;
mod era;
mod id;
mod json;
mod message;
pub mod schema;
#[cfg(feature = "testing")]
pub mod testing;

#[cfg(doctest)]
mod doctests;

pub use crate::answer::Listed;
pub use crate::answer::Reply;
pub use crate::answer::Server;
pub use crate::answer::Status;
pub use crate::answer::ToolAnswer;
pub use crate::era::Asked;
pub use crate::era::Asking;
pub use crate::era::Era;
pub use crate::era::Legacy;
pub use crate::era::Modern;
pub use crate::era::Revision;
#[cfg(feature = "testing")]
pub use crate::id::Id;
pub use crate::message::Arguments;
pub use crate::message::Header;
pub use crate::message::Headers;
pub use crate::message::Initialize;
pub use crate::message::Message;
pub use crate::message::Method;
pub use crate::message::Notification;
pub use crate::message::Refusal;
pub use crate::message::Refused;
pub use crate::message::StandardHeader;
pub use crate::message::ToolCall;
pub use crate::message::ToolName;
pub use crate::message::parse;

pub const BODY_BYTES_MAX: usize = 64 * 1024;

pub const ARGUMENTS_BYTES_MAX: usize = 32 * 1024;

pub const ID_BYTES_MAX: usize = 256;

pub const TOOL_NAME_BYTES_MAX: usize = 64;

pub const REVISION_BYTES_MAX: usize = 32;

pub const ENVELOPE_BYTES_MAX: usize = 4 * 1024;

pub const JSON_BYTES_PER_BYTE_MAX: usize = 6;

const _: () = {
    assert!(
        ARGUMENTS_BYTES_MAX + ENVELOPE_BYTES_MAX <= BODY_BYTES_MAX,
        "a call of the largest arguments fits a body"
    );
    assert!(
        (ID_BYTES_MAX + TOOL_NAME_BYTES_MAX + REVISION_BYTES_MAX) * JSON_BYTES_PER_BYTE_MAX
            <= ENVELOPE_BYTES_MAX,
        "an envelope holds the longest id, tool name and revision, each byte escaped"
    );
};
