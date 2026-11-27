# syntax=docker/dockerfile:1

# ---- build: static musl binary ----
FROM rust:1.99.1-alpine AS build
RUN apk add --no-cache musl-dev ca-certificates
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY migrations ./migrations
COPY static ./static
# Cache mounts keep the registry and target dir between builds without baking them into a layer.
RUN --mount=type=cache,id=rust-axum-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=rust-axum-target,target=/src/target \
    cargo build --release --locked --bin server && \
    install -D target/release/server /out/server

# Minimal passwd/group so the runtime user has a name.
RUN mkdir -p /out/etc && \
    echo 'nonroot:x:65532:65532:nonroot:/nonexistent:/sbin/nologin' > /out/etc/passwd && \
    echo 'nonroot:x:65532:' > /out/etc/group

# ---- runtime: scratch, non-root ----
FROM scratch
COPY --from=build /out/etc/passwd /out/etc/group /etc/
# CA roots for TLS connections to managed PostgreSQL.
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=build /out/server /server
ENV PORT=8080
EXPOSE 8080
USER 65532:65532
# No shell in scratch: the binary probes its own /health.
HEALTHCHECK --interval=10s --timeout=4s --start-period=10s --retries=3 CMD ["/server", "--healthcheck"]
CMD ["/server"]
