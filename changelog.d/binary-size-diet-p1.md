### Changed

- The `weavon` program for macOS on Apple silicon is smaller. The release build signs the program again with the page size of Apple silicon, `weavon-font` reads the bidi class of each character from a compact table, and the sort calls on cold paths share one copy of the sort code. The conversion output does not change.
