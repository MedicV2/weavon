//! Hot streaming layout sink and Unicode display-width helpers for `weavon-layout`.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

pub mod sink;
mod stop;
#[macro_use]
pub mod width;
#[doc(hidden)]
pub mod tables;

pub use sink::{DeferredCr, FastLine, FastLineCheckpoint, Mark, Sink, Tape, TapeEvent};
pub use stop::Stop;
pub use width::{
    char_width, chars_length, is_emoji_variation, is_skin_tone_modifier, is_space, is_zwj,
    real_length, real_length_narrow_context, real_length_narrow_context_no_shortcut, str_length,
};
