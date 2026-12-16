### Added

- `weavon_layout::Stop` ends a layout when its check returns `true`. `Doc::render_limited_with_stop`, `Doc::render_ansi_limited_with_stop`, `Stream::with_stop`, `Sink::with_stop`, and `Tape::render_limited_with_stop` take a stop, and `Context::layout_stop` gives the stop of the cancel token and the deadline of a conversion.

### Fixed

- Stop the layout of a template, of the HTML writers, and of the ANSI writer soon after a cancel. Before, the layout checked only the deadline. The ANSI writer now reports a cancel or a timeout and not an output limit when its layout stops.
- Write a DOCX file with many different images in less time. Before, each image searched the list of all earlier images, so the time grew with the square of the number of images. The output bytes do not change.
- Highlight Perl, PHP, Verilog, and SystemVerilog code as Pandoc does. Before, some tokens had a different class, for example a Perl `use` line, a PHP open tag after HTML text, and a Verilog directive.
