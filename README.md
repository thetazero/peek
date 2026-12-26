# peek

Metrics and dashboards for small projects: one small program, one SQLite file, and a folder of small files that say what to read and what to show.

A dashboard answers "is it okay right now, and if not, where?" Anything else is a question: ask the database, and make a report.

![A made-up shop's dashboard](docs/shop.png)

## Run it

    cargo run --release examples

Then open http://localhost:8090. Or as a container, with dashboards in `/dashboards` and what it keeps in `/data`:

    docker run -p 8090:8090 -v ./dashboards:/dashboards:ro -v peek:/data ghcr.io/thetazero/peek

A page shows the last hour, day and so on, or any range: from one time to another, or to now. Drag across a chart to zoom in, and go back to undo it. What's shown is in the address, so it can be sent to someone.

Files are read when it starts. `peek check FOLDER` says what's wrong with them, for CI.

There's no login, and nothing on the page can be changed. Whoever can open it sees every dashboard.

## A dashboard is a file

`dashboards/shop.toml` is at `/shop`:

```toml
title = "Shop"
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
show = "top 5 count by path"

[[chart]]
title = "How long they take"
type = "line"
unit = "seconds"
log = true
limit = { "Too long" = 1 }
show = { "Half are under" = "p50 took", "99% are under" = "p99 took" }
```

- **`type`** is `line`, `area` (stacked), `bar`, `table` or `number`. The page lays them out itself.
- **`unit`** is `plain`, `seconds`, `bytes` or `percent`. Tables and numbers can have one for each thing: `unit = { "Slowest 1%" = "seconds" }`.
- **`show`** is one thing, or up to 8 with a name each.

What to show is one of these, of a field:

| | |
|---|---|
| `count` | how many events there were |
| `sum took`, `average took`, `max took` | |
| `p99 took` | what 99% are under, to about 2% |
| `latest players` | the last value |
| `distinct user` | how many different ones, about |
| `count where status > 499 / count` | one divided by another |

After it can come `by path`, for one line or row for each, and `where os = mac and took > 1`. `top 5` before it keeps the largest five, and adds up the others.

More: [examples](examples).

## What goes in

**A program's `/metrics`**, as Prometheus reads it. Labels are fields. Of a counter, what's kept is what was added since the last time, so `sum requests_total` is how many there were. Of a histogram, it's how many were of each size, so `p99 request_seconds` works.

**Events**, one or an array of them:

    curl localhost:8090/shop/events -H "Authorization: Bearer $SHOP_TOKEN" \
      -d '{"path": "/cart", "os": "android", "user": "u81", "took": 0.031, "status": 200}'

Every field is kept on its own, by time. A new field, or one with a million values, makes no chart slower that doesn't ask for it.

## How large

It's built for one machine and a few million events. A month of a server's 25 numbers every 5 seconds is about 290 MB, and a dashboard of all of it takes 1.5 seconds; an hour of it takes 10 ms. It uses 5 to 20 MB of memory.

SQLite is behind [a small interface](src/store.rs), with a test that any other database has to pass too: the same events in, the same numbers out.

Why it is as it is: [docs/design.md](docs/design.md).
