# Build from the server directory: see compose.yaml.
FROM rust:1-bookworm AS build
# The server reads its reaction pictures from the directory it was built in.
WORKDIR /srv/kuddu
COPY . .
RUN cargo build --release --locked

FROM debian:bookworm-slim
WORKDIR /srv/kuddu
COPY --from=build /srv/kuddu/target/release/kuddu-server /usr/local/bin/
COPY --from=build /srv/kuddu/reactions ./reactions
USER nobody
CMD ["kuddu-server"]
