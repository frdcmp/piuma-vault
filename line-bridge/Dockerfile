# pigeon-line: one static binary (pure Go, no cgo) on distroless, as non-root (65532).
FROM golang:1.27 AS build
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY *.go ./
COPY session ./session
RUN CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o /pigeon-line . && mkdir /data

FROM gcr.io/distroless/static-debian12:nonroot
COPY --from=build /pigeon-line /pigeon-line
# the sessions' directory, the non-root user's (a fresh Docker volume takes its owner from here)
COPY --from=build --chown=65532:65532 /data /data
ENV LINE_DATA=/data LINE_BIND=:8080
VOLUME /data
EXPOSE 8080
ENTRYPOINT ["/pigeon-line"]
