FROM rust:1.86-alpine AS builder
RUN apk add --no-cache musl-dev
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM alpine:3.21
RUN adduser -D -H finedesk
USER finedesk
COPY --from=builder /app/target/release/finedesk-relay-server /usr/local/bin/finedesk-relay-server
EXPOSE 8787
ENV FINEDESK_RELAY_BIND=0.0.0.0:8787
ENTRYPOINT ["/usr/local/bin/finedesk-relay-server"]
