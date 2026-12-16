### Changed

- A Gantt `dateFormat` reads `YYYY`, `MM` and `DD` in any order with `-`, `/`
  or `.` separators and an optional `HH:mm` or `HH:mm:ss` time, and an
  unsupported format is an error instead of a guessed field order.
- A Gantt `axisFormat` expands the d3 date specifiers, such as `%A`, `%e`,
  `%j`, `%U` and `%W`. An `axisFormat` has the 512-character label limit.

### Fixed

- A Gantt task ID such as `1.2.3` or `1-2-3` stays a task ID, because a task
  date needs a four-digit year.
