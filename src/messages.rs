//! The handler of each message that the process takes, each declared by the feature that sends the
//! message. A handler is an entry here, and nothing else: no macro, and no registry that a feature
//! adds itself to.

use crate::{features::samples, outbox::Handler};

/// Each handler, of an address of its own, which the boot holds them to.
pub static HANDLERS: &[Handler] = &[Handler::outside::<samples::Created>()];
