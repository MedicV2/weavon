### Fixed

- A Gantt duration skips the days that `excludes` names, such as weekday
  names, `weekends`, dates and `DATE to DATE` ranges, and moves its end by one
  day for each skipped day.
- `weekend friday` makes Friday and Saturday the weekend that
  `excludes weekends` skips.
