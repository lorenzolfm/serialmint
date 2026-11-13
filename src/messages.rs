pub static HANDLERS: &[crate::outbox::Handler] =
    &[crate::outbox::Handler::outside::<crate::features::samples::Created>()];
