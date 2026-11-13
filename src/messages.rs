use crate::{features::samples, outbox::Handler};

pub static HANDLERS: &[Handler] = &[Handler::outside::<samples::Created>()];
