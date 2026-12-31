# Build: one static program (glibc), with the templates in it.
FROM rust:1.101.0-slim-trixie AS build
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev
WORKDIR /app
COPY rust-toolchain.toml Cargo.toml Cargo.lock schema.sql ./
COPY src src
COPY templates templates
RUN RUSTFLAGS="-C target-feature=+crt-static" \
    cargo build --release --locked --target x86_64-unknown-linux-gnu \
 && mkdir /data && cp target/x86_64-unknown-linux-gnu/release/chirper-pure /chirper-pure

# Run: no operating system, only the program and its static files. Start it with `docker run --init`,
# so that `docker stop` ends it at once.
FROM scratch
COPY --from=build /chirper-pure /app/chirper-pure
COPY --from=build --chown=65532:65532 /data /data
COPY static /app/static
WORKDIR /app
USER 65532:65532
ENV BIND_ADDR=0.0.0.0:8080 DATABASE_PATH=/data/database.sqlite
EXPOSE 8080
ENTRYPOINT ["/app/chirper-pure"]
