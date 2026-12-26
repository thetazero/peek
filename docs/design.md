# Design

A sane Grafana and Prometheus for small projects.

- **For a look.** A dashboard answers "is it okay right now, and if not, where?" Anything else gets a query on the database and a report, outside peek.
- **Constraints breed sanity.** Not everything should be doable. Something is added only when several dashboards need it and what's there can't express it.
- **Dashboards are files in git**, short enough to write by hand and review as a diff. Nothing is edited in the page. A chart is a title, what to show, and its type.
- **No SQL in them.** A chart asks for one of a few families: count, sum, average, percentile, maximum, distinct count, latest value, top N, or the ratio of two of those. Each by time, with a filter and a group.
- **No language either.** A query is plain TOML, with a fixed set of keys and values, and never text that has to be parsed.
- **Five types of chart:** line, stacked area, bar, table and single number. One range of time, whichever it is, and one set of filters for the whole page, both in its address. No second axis, custom colors, positions, or ranges of a single chart. Layout is automatic.
- **Whoever needs more** makes a page of their own, outside peek.
- **Events are the base,** each with any fields, kept in a database. Fields are columns or as good as: a new field, or one with many values, may never multiply the cost or take anything down.
- **Two ways in:** reading a program's `/metrics`, or a file written the same way, and events sent over HTTP with a token for each project.
- **SQLite first.** What a chart asks for doesn't depend on the database, so ClickHouse can come next to it, held to the same tests: the same events in, the same numbers out.
- **Light:** about 10 MB of memory.
- **The page only reads.** It's on the internet, next to things that aren't, so there's no login and nothing it can change.
- **Honest:** where there's no data, a chart shows a gap. A counter that starts over isn't a drop.
