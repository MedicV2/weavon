use std::io::{ErrorKind, Read, Write, copy};

/// A write to the pipe fails with `BrokenPipe` when the child program exits
/// before it reads its input, for example after an option error.
pub(super) fn write(mut stdin: impl Write, mut input: impl Read) {
    if let Err(error) = copy(&mut input, &mut stdin) {
        assert_eq!(error.kind(), ErrorKind::BrokenPipe, "write stdin: {error}");
    }
}
