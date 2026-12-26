# peek alone: it needs nothing else. Dashboards are in /dashboards, and what it keeps is in /data.
FROM rust:1.96-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /peek
COPY Cargo.toml Cargo.lock ./
COPY src src
RUN cargo build --release --locked && mkdir data

FROM scratch
COPY --from=build /peek/target/release/peek /peek
COPY --from=build --chown=1000:1000 /peek/data /data
USER 1000:1000
EXPOSE 8090
ENTRYPOINT ["/peek"]
CMD ["/dashboards", "/data/peek.db"]
