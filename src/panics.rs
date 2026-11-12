//! What a panic says, for the crons' jobs and the outbox's handlers, each of which catches its own,
//! and records it as its run's or its message's error.

use std::any::Any;

/// What `panic!` was given, which is text, unless it was `panic_any` of something else.
pub(crate) fn panic_text(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        return (*text).to_owned();
    }
    if let Some(text) = payload.downcast_ref::<String>() {
        return text.clone();
    }
    "a value that isn't text".to_owned()
}

#[cfg(test)]
mod tests {
    use super::panic_text;

    #[test]
    fn a_panic_s_text_is_what_it_was_given() {
        assert_eq!(panic_text(&"a literal"), "a literal");
        assert_eq!(panic_text(&"formatted".to_owned()), "formatted");
        assert_eq!(panic_text(&7_u8), "a value that isn't text");
    }
}
