# rust:1.100.1-alpine3.25
# It has to stay an image with musl, such as Alpine. Hashing a password takes 19 MB
# for a moment, and with glibc's memory allocator the program keeps much of that, so
# that many sign-ins at once go past the 256 MB in compose.yaml and get it killed.
FROM docker.io/library/rust@sha256:1906bb6dd3d6de828a5b0707f06fb35c1f1de4e79c3bceb0193df54e7caa6d32 AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked && mkdir /data

# The program is all there is: no shell and no other tools.
FROM scratch
COPY --from=build /build/target/release/star-map-server /star-map-server
# 568 is the user "apps" on TrueNAS.
COPY --from=build --chown=568:568 /data /data
COPY THIRD-PARTY-NOTICES.txt /
USER 568:568
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=6s --start-period=10s --retries=3 CMD ["/star-map-server", "healthcheck"]
ENTRYPOINT ["/star-map-server"]
