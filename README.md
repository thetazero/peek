# peek

Metrics and dashboards for small projects: one small program, one SQLite file, and a folder of small files that say what to read and what to show.

A dashboard answers "is it okay right now, and if not, where?" Anything else is a question: ask the database, and make a report.

![A made-up shop's dashboard](docs/shop.png)

## Run it

    cargo run --release examples

Then open http://localhost:8090. Or as a container, with dashboards in `/dashboards` and what it keeps in `/data`:

    docker run -p 8090:8090 -v ./dashboards:/dashboards:ro -v peek:/data ghcr.io/thetazero/peek

A page shows the last hour, day and so on, or any range: pick days in a calendar, or type times like `9:28 PM`, `Dec 24 21:30` or `now-90m`. Drag across a chart to zoom in, and go back to undo it. The range and filters are in the address, so they can be sent to someone.

Click a label of a chart to see only that line, and again to see all. Ctrl-click (Cmd on a Mac) adds a line or takes it away.

Files are read when it starts. `peek check FOLDER` says what's wrong with them, for CI.

There's no login, and nothing on the page can be changed. Whoever can open it sees every dashboard.

## A dashboard is a file

`dashboards/shop.toml` is at `/shop`:

```toml
title = "Shop"
home = true                    # it's what peek opens on; if none is, that's the first by name
keep = 90                      # days; 30 if not said
token_env = "SHOP_TOKEN"       # the variable with the token that events are sent with
filters = ["os", "country"]    # the whole page can be narrowed down by these

[[read]]
name = "server"
url = "http://localhost:9000/metrics"   # or file:///..., written the same way, again and again
every = 5                               # seconds

[[chart]]
title = "Requests"
type = "area"
value = { agg = "count" }
by = "path"
top = 5

[[chart]]
title = "Latency"
type = "line"
unit = "seconds"
scale = "log"
limit = 1
values = [
  { name = "p50", agg = "p50", field = "took" },
  { name = "p99", agg = "p99", field = "took" },
]

[[chart]]
title = "Errors"
type = "line"
unit = "percent"
value = { agg = "count", where = { status = { gt = 499 } } }
per = { agg = "count" }
```

It's all plain TOML: there's no language for queries, so any program can read or write one.

A chart has:

| | |
|---|---|
| `type` | `line`, `area` (stacked), `bar`, `table` or `number` |
| `value` or `values` | one thing to show, or several, each with a `name` |
| `per` | what each value is divided by |
| `by` | a field: one line or row for each of its values |
| `top` | the largest so many of those, up to 50 (if not said, 7 in a line or area, else 20); a line or area adds up the others |
| `where` | what all of the chart is narrowed down to |
| `unit` | `plain`, `seconds`, `bytes` or `percent`; in a table or number, each of the `values` can have its own |
| `scale` | `linear` or `log`, of a line |
| `limit` | a number to draw a dashed line at |

A value, or a `per`, has:

| | |
|---|---|
| `agg` | `count`, `sum`, `average`, `max`, `latest`, `distinct`, `p50`, `p90`, `p95`, `p99` or `p99.9` |
| `field` | what it's of; `count` without one is how many events there were |
| `where` | what only this one is narrowed down to |

A `where` is `{ os = "mac" }`, `{ os = { not = "mac" } }`, or `{ took = { gt = 1, lt = 5 } }`, and has to hold in full. Percentiles are right to about 2%, and `distinct` to about 6%.

More: [examples](examples).

## What goes in

**A program's `/metrics`**, as Prometheus reads it. Labels are fields. Of a counter, what's kept is what was added since the last time, so the `sum` of `requests_total` is how many there were. Of a histogram, it's how many were of each size, so the `p99` of `request_seconds` works.

**Events**, one or an array of them:

    curl localhost:8090/shop/events -H "Authorization: Bearer $SHOP_TOKEN" \
      -d '{"path": "/cart", "os": "android", "user": "u81", "took": 0.031, "status": 200}'

Every field is kept on its own, by time. A new field, or one with a million values, makes no chart slower that doesn't ask for it.

## How large

It's built for one machine and a few million events. A month of a server's 25 numbers every 5 seconds is about 290 MB, and a dashboard of all of it takes 1.5 seconds; an hour of it takes 10 ms. It uses 5 to 20 MB of memory.

SQLite is behind [a small interface](src/store.rs), with a test that any other database has to pass too: the same events in, the same numbers out.

Why it is as it is: [docs/design.md](docs/design.md).
