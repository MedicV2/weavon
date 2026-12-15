### Fixed

- The AsciiDoc writers write nested spans and citations in time that grows
  with the depth. Before, each level found both edges of the level below it,
  so the time doubled with each level and a short input could hang.
