# https://thoptera.coim.uk: the website and the mirror of the release files.
# Build it from the root of the repository:
#   docker build -f website/Dockerfile -t thoptera-website .
# The application is not built here. The release files come from GitHub at run time.

FROM golang:1.24-alpine AS server
WORKDIR /src
COPY website/server/ ./
RUN go vet ./... && go test ./... && CGO_ENABLED=0 go build -trimpath -ldflags="-s -w" -o /out/thoptera-website .
RUN mkdir /out/downloads

FROM node:24-alpine AS site
WORKDIR /app/website
COPY website/package.json website/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY website/ ./
COPY brand/ /app/brand/
COPY assets/icons/database/ /app/assets/icons/database/
# The converted screenshots are kept between builds; the server has other work to do.
RUN --mount=type=cache,target=/app/website/node_modules/.astro npm run build

FROM gcr.io/distroless/static-debian13:nonroot
LABEL org.opencontainers.image.source="https://github.com/coimstark/thoptera"
COPY --from=server /out/thoptera-website /thoptera-website
COPY --from=site /app/website/dist /srv/www
# A new volume takes over the owner of this folder.
COPY --from=server --chown=65532:65532 /out/downloads /srv/downloads
VOLUME /srv/downloads
EXPOSE 8080
ENTRYPOINT ["/thoptera-website"]
