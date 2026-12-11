# Amtrak GTFS-RT

[![CI](https://github.com/TracksideTransport/Amtrak-GTFS-RT/actions/workflows/ci.yml/badge.svg)](https://github.com/TracksideTransport/Amtrak-GTFS-RT/actions/workflows/ci.yml)
[![Validate feeds](https://github.com/TracksideTransport/Amtrak-GTFS-RT/actions/workflows/validate-feeds.yml/badge.svg)](https://github.com/TracksideTransport/Amtrak-GTFS-RT/actions/workflows/validate-feeds.yml)

A small Rust service that produces **live GTFS-Realtime feeds for Amtrak** — TripUpdates,
VehiclePositions, and Alerts — plus the static GTFS they bind to, for use in third-party
transit apps (Transit, Transitland, OpenTripPlanner).

It loads Amtrak's official static `GTFS.zip`, then on an interval delegates the
decrypt → parse → match → encode work to the
[`catenarytransit/amtrak-gtfs-rt`](https://github.com/catenarytransit/amtrak-gtfs-rt) crate, which
fetches and decrypts Amtrak's `getTrainsData`, matches each train to a GTFS trip, and returns
ready-made protobuf feeds. Complete static and realtime generations are persisted immutably and
served by a small `axum` HTTP server. A neutral `RtSource` trait wraps the data source, and a
[fallback position source](#fallback-position-source) takes over when the Amtrak source fails or
returns nothing.

Two optional features add data Amtrak's feed does not carry. Both are on by default, each has an
on/off flag, and both fail open, so a missing browser worker or a board outage never stops trip
updates or vehicle positions from publishing:

- **[Service Alerts & Notices](#service-alerts--notices)** (`AMTRAK_ADVISORIES`, on by default): station and
  passenger advisories in `alerts.pb`.
- **[Platform and track assignments](#platform-and-track-assignments)** (`AMTRAK_TRACKS`, on by
  default): the live track a train will use, and the boarding gate where Amtrak posts one, from
  Amtrak, NJ Transit, and the Hartford Line.

```mermaid
flowchart LR
  subgraph amtrak["Amtrak"]
    gtfs["content.amtrak.com GTFS.zip"]
    maps["maps.amtrak.com getTrainsData"]
    www["www.amtrak.com notices and train status"]
  end
  subgraph optional["Optional browser worker and boards"]
    worker["browser worker (one Chromium)"]
    njt["NJ Transit RailData"]
    hart["Hartford Line board"]
  end
  gtfs --> validator["MobilityData static validator"]
  validator --> orch["Orchestrator"]
  maps --> crate["catenary amtrak-gtfs-rt crate"]
  crate --> orch
  www --> worker
  worker -->|"AMTRAK_ADVISORIES"| orch
  worker -->|"AMTRAK_TRACKS"| orch
  njt --> orch
  hart --> orch
  orch --> store["Immutable generations in /data"]
  store --> http["axum HTTP server"]
  http --> apps["Transit apps and consumers"]
```

## System requirements

The image runs the service, one headless Chromium for the browser sources, and a Java validator
in one container. Memory is what decides the size of the host.

| | Minimum | Recommended |
| --- | --- | --- |
| CPU | 2 cores, 64-bit (`x86-64` or `ARMv8`) | 4 cores |
| Memory for the container | 1.5 GiB (the Compose `mem_limit`) | 2 GiB (set `mem_limit: 2g`) |
| Host RAM | 2 GiB | 4 GiB |
| Free disk | 2 GiB | 5 GiB |
| OS | 64-bit Linux, macOS, or Windows with Docker Engine and the Compose v2 plugin, or Docker Desktop | The same |
| Network | Outbound HTTPS to the hosts listed below | The same |

**Memory.** These figures were measured on `v0.8.0` with every source on and the Compose
defaults, sampled from `docker stats` and per-process RSS:

| Process | Typical | Notes |
| --- | --- | --- |
| Service (Rust) | 55–85 MiB | Flat over 24 hours |
| Java validator | about 265 MiB | Only while it checks a new static ZIP: at startup, when Amtrak publishes a new `GTFS.zip`, and when newly observed tracks rebuild `static.zip` |
| Browser worker (Python) | 60–250 MiB | Grew with uptime in `v0.8.0` (#118) |
| Playwright driver (Node.js) | about 160 MiB | |
| Chromium headless shell | 350–700 MiB | Grows with the status page's age; the page is recycled every `BROWSER_MAX_AGE_SECS` |

The container uses about 400–550 MiB right after it starts. On `v0.8.0` it climbs to about
1 GiB over several hours, with short peaks near the 1.5 GiB limit. Issue #118 tracks that growth
and its fix. The Compose `tmpfs` mounts (`/tmp` and `/home/amtrak`, 256 MiB each) and
`shm_size: 64mb` count toward the same limit, so do not lower `mem_limit` below 1.5 GiB with
the browser sources on. On a Raspberry Pi the limit applies only once the kernel's memory cgroup
is enabled; see [Raspberry Pi](#raspberry-pi-linuxarm64). With both browser sources off (`AMTRAK_TRACKS_AMTRAK=off` and
`AMTRAK_ADVISORIES=off`), no Python or Chromium process runs. From the figures above, the service and the
validator together should peak at about 350 MiB (not measured in that mode), so a 1 GiB limit
leaves room.

**CPU.** CPU use has not been measured yet, so the CPU row is sizing guidance. Chromium page
loads and validator runs are the busy moments; between them the service mostly waits
on its next poll. A 64-bit OS is required: there is no `linux/arm/v7` image, so a Raspberry Pi
needs a 64-bit OS (see [Raspberry Pi](#raspberry-pi-linuxarm64)).

**Disk.** The image is about 1.1 GB. The `amtrak-data` volume holds the immutable generations,
capped at 256 MiB of unique bytes by `AMTRAK_GENERATION_BUDGET_BYTES` (see
[Volume retention and rollback](#volume-retention-and-rollback)); it held about 42 MB after a
few hours. Leave room to pull the next image beside the current one.

**Network.** The service needs outbound HTTPS to `content.amtrak.com` (`GTFS.zip`, about 18.5 MB,
downloaded only when Amtrak publishes a new one), `maps.amtrak.com` (the train poll each cycle), and
`asm-backend.transitdocs.com` (the fallback). The browser worker needs `www.amtrak.com` for
notices and track documents. Track sources also call `hartfordline.com` and, with credentials,
`raildata.njtransit.com`. Nothing needs to reach the host from outside: the feed is published on
`127.0.0.1:8090`.

**Tested on** Docker Engine 29.10 with Compose v5.8 (Debian 13, amd64), Docker Desktop on macOS
(Apple silicon), and Podman 4.9 (Ubuntu 24.04, `--network=host`).

## Install with Docker

Everything (the service, its browser worker with one headless Chromium, and the GTFS validator)
ships as one public image for `linux/amd64` and `linux/arm64`. No registry login, Rust toolchain,
Java, or checkout is needed. With Docker Engine and the Compose plugin:

```bash
mkdir amtrak-gtfs-rt && cd amtrak-gtfs-rt
curl -fsSLO https://github.com/TracksideTransport/Amtrak-GTFS-RT/releases/download/v0.12.1/docker-compose.yml
docker compose pull
docker compose up -d
curl -fsS http://127.0.0.1:8090/v1/feed-set.json   # once the first generation is published
```

The Compose file adds the hardening defaults (read-only root filesystem, no capabilities, memory
and process limits) and keeps data in the `amtrak-data` volume. NJ Transit tracks need
`NJT_RAILDATA_USERNAME` and `NJT_RAILDATA_PASSWORD` in a `.env` file beside it; every other source
works without credentials. Without Compose, the image alone does the same with no hardening:

```bash
docker run -d --name amtrak-gtfs-rt --restart unless-stopped \
  -p 127.0.0.1:8090:8080 -v amtrak-data:/data \
  ghcr.io/tracksidetransport/amtrak-gtfs-rt:0.12.1
```

The first generation appears once the static feed has downloaded and passed validation; until
then `feed-set.json` answers `503`. The feed stays on host loopback (`127.0.0.1:8090`); see [Container](#container)
for exposing it, the image contract, and the settings, and [Compose stack](#compose-stack) for
turning sources off. To upgrade, download the newer release's `docker-compose.yml` and run
`docker compose pull && docker compose up -d` again.

## Release and deployment status

- **Source:** `main` contains the Rust service, the one browser worker (Amtrak's track numbers
  and boarding gates, and advisory detail text in `alerts.pb`), the `amtrak-status` station and
  train CLI, root-level Compose and Bake packaging for the one image, and live track and platform
  assignments (on by default; `AMTRAK_TRACKS=off` turns them off). Changes merged after a release are
  listed under **Unreleased** in [CHANGELOG.md](CHANGELOG.md).
- **Releases:** `v0.12.1` (2026-12-03) is the current release; `v0.8.0` was the first release of
  the one image. A release is complete when its GitHub Release carries `image-release.txt` with
  the tag, revisions, manifest digest, and both platform digests; until a newer release completes,
  `v0.12.1` stays the stable image. `v0.11.0` never finished publishing; use `v0.11.1` or later. `v0.7.0` and
  `v0.7.1` also published `amtrak-gtfs-rt-track-fetcher` and `amtrak-gtfs-rt-advisory-fetcher`.
  Those two are deprecated and get no further releases: from `v0.8.0` the release publishes only
  `amtrak-gtfs-rt`, which contains the browser worker. Pull the version tag, and pin the manifest
  digest from that release's `image-release.txt`:

  ```bash
  docker pull ghcr.io/tracksidetransport/amtrak-gtfs-rt:0.12.1
  docker pull ghcr.io/tracksidetransport/amtrak-gtfs-rt@sha256:<release-manifest-digest>
  ```

> [!CAUTION]
> Do not deploy `v0.3.0`, `v0.6.0`, or `v0.6.1`, or their partial images. Those tags exist, but
> their publication never completed and they have no GitHub Release. `v0.3.0` ships in `v0.4.0`
> and later; `v0.6.0` and `v0.6.1` ship in `v0.6.2`.

> [!IMPORTANT]
> This repository does not record or authorize a running production deployment, anonymous public
> feed exposure, reverse-proxy trust, or orchestration. Publishing the image does not change the
> loopback-only default.

## Endpoints

| Path | Access | Content-Type | Description |
|------|--------|--------------|-------------|
| `/livez` | public | `application/json` | Process liveness, independent of feed readiness |
| `/readyz` | controlled | `application/json` | `200` only while the current generation is less than 300 seconds old |
| `/v1/feed-set.json` | controlled | `application/json` | Current generation ID, timestamp, static version, platform add-on version, entity counts, and the artifact URLs |
| `/v1/generations/{id}/static.zip` | controlled | `application/zip` | Combined static GTFS for exactly generation `{id}`: the official schedule with the missing-stop repair and platform stops already applied |
| `/v1/generations/{id}/official-static.zip` | controlled | `application/zip` | Amtrak's static GTFS for that generation, byte for byte |
| `/v1/generations/{id}/platform-addon.zip` | controlled | `application/zip` | Overlay that rebuilds `static.zip` from the official zip |
| `/v1/generations/{id}/{trip-updates,vehicle-positions,alerts}.pb` | controlled | `application/x-protobuf` | One GTFS-Realtime product from exactly generation `{id}` |
| `/v1/current/{static.zip,official-static.zip,platform-addon.zip,trip-updates.pb,vehicle-positions.pb,alerts.pb}` | controlled | as the generation file | The same file from whichever generation is current when the request arrives, with an `X-Generation-Id` header; see [Fixed URLs](#fixed-urls) |

> [!IMPORTANT]
> When you need one consistent set of files, fetch `/v1/feed-set.json` first and then use only
> the URLs it returns. Do not construct generation URLs or substitute a newer ID between artifact
> requests. Every realtime header is stamped with the manifest's static version and generation
> timestamp, so the artifacts of one manifest always belong together.

**Match rate (additive).** `/v1/feed-set.json` also carries `match_rate` for a generation this
process built: `trip_updates` and `vehicle_positions`, each with `emitted` (distinct entities the
source returned) and `matched` (the ones that resolved against the generation's static feed). A
fall in `matched / emitted` is the earliest sign that the static and realtime data disagree, for
example after an Amtrak schedule change; the service also logs both numbers every cycle and warns
when fewer than 80% of at least ten trip updates match. It is measured over what the source
returned, because the source crate exposes no count of the raw trains it observed. It is stored
with each generation (`match-rate.txt`, beside the unchanged manifest), so the feed set served
from disk right after a restart carries it too. Only a generation written by 0.8.0 or earlier,
before that file existed, has no `match_rate`. Consumers that ignore unknown keys are unaffected.

`static.zip` is still the feed to load if you want one file. It is the official zip plus the
platform add-on. `assigned_stop_id` values such as `NYP:track:21` exist only in that combined
feed. To build it yourself, unzip `official-static.zip`, then replace each file named on the
`files=` line of the add-on's `addon.txt` with the copy from `platform-addon.zip`. Leave
`addon.txt` out of the GTFS directory. The manifest field `platform_addon_version` is
`amtrak-platform-addon/v1` when the overlay changes nothing, and that token plus a digest when
it changes `stops.txt` or `stop_times.txt`. The missing-stop repair (stop times whose stop is
absent from `stops.txt`) lives in the add-on's `stop_times.txt`, not in the official zip.

```mermaid
sequenceDiagram
  participant C as Consumer
  participant S as Service
  C->>S: GET /v1/feed-set.json
  S-->>C: 200 manifest with generation id and four URLs
  C->>S: GET /v1/generations/{id}/trip-updates.pb
  S-->>C: 200 application/x-protobuf
  C->>S: GET /v1/generations/{id}/static.zip
  S-->>C: 200 application/zip
  Note over C,S: 403 unauthorized peer, 404 unknown generation or artifact,<br/>503 no current or fresh generation
```

**Access control.** Controlled routes authorize the direct socket peer. With no explicit
allowlist, only loopback peers are admitted. `Forwarded` and `X-Forwarded-For` are ignored. The
service does not assume nginx or Tailscale Serve is installed on the host.

**Optional proxy.** The one `amtrak-gtfs-rt` container is the stack, and it keeps
`127.0.0.1:8090`. To put Caddy in front of it, from a checkout (the proxy image is built locally):

```bash
docker compose --profile proxy up -d
```

Caddy listens on `127.0.0.1:8091` (HTTP). `127.0.0.1:8443` is the TLS port, used when `AMTRAK_PROXY_TLS` is not `off`. It gzips
responses, writes an access log, and allows 120 requests per minute per client IP
(`AMTRAK_PROXY_RATE_EVENTS`, `AMTRAK_PROXY_RATE_WINDOW`). `ETag`, `Last-Modified`, and `304` are
forwarded. A gzipped response's `ETag` is weakened to `W/"..."`, and the proxy strips that `W/`
before the next conditional request so the origin's exact match still returns `304`.

`AMTRAK_PROXY_TLS` defaults to `off`. Set it to `internal` for a Caddy-local certificate, or to an
email address and set `AMTRAK_PROXY_DOMAIN` for a public certificate. The proxy's address on the
Compose network is `172.31.240.10`, which is allowlisted. Other peers are still rejected.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  client["Client"] --> direct["127.0.0.1:8090"]
  client --> caddy["127.0.0.1:8091 profile proxy"]
  direct --> service["amtrak-gtfs-rt"]
  caddy --> service
```

### Fixed URLs

Apps and routing backends that are configured once with fixed feed URLs can use
`/v1/current/{artifact}` instead of the manifest. Each request returns that file from whichever
generation is current when it arrives:

```text
http://127.0.0.1:8090/v1/current/static.zip
http://127.0.0.1:8090/v1/current/trip-updates.pb
http://127.0.0.1:8090/v1/current/vehicle-positions.pb
http://127.0.0.1:8090/v1/current/alerts.pb
```

- **Same bytes and headers.** A response carries the same `ETag`, `Last-Modified` and
  `Cache-Control` as that generation's own URL, so polling with `If-None-Match` gets `304` while
  the file is unchanged.
- **`X-Generation-Id` names the generation** the response came from.
- **Separate requests can straddle a new generation.** `static.zip` changes about once a day, and
  a new realtime generation is published every cycle. To check that files belong together,
  compare `X-Generation-Id`, or each realtime header's `feed_version` and `timestamp`. A client
  that needs one consistent set reads `feed-set.json` instead.
- **Stale data is still served.** A current generation that is older than the readiness limit is
  still served; `/readyz` is the health signal.

## Running from source

Requires a current stable Rust toolchain (the `amtrak-gtfs-rt` dependency uses edition 2024;
developed against 1.96) and **`protoc`**, the protobuf compiler. The `gtfs-realtime` crate
generates its Rust bindings from `.proto` files at build time:

```bash
brew install protobuf                        # macOS
sudo apt-get install -y protobuf-compiler    # Debian/Ubuntu
```

```bash
cargo run
```

On startup the service recovers a retained last-good generation, validates a newly fetched static
schedule when needed, and begins polling. Once it is listening it prints its endpoints and which
optional sources are on, then prints the file URLs of the first generation it publishes:

```text
amtrak-gtfs-rt listening on 127.0.0.1:8080
  Feed set (start here)  http://127.0.0.1:8080/v1/feed-set.json
  Generation files       http://127.0.0.1:8080/v1/generations/{id}/{static.zip,trip-updates.pb,vehicle-positions.pb,alerts.pb}
  Readiness              http://127.0.0.1:8080/readyz
  Liveness               http://127.0.0.1:8080/livez
  Access                 loopback clients only
  Advisories             off
  Tracks                 off
First generation 1792384949000000000-0 published:
  Vehicle positions      http://127.0.0.1:8080/v1/generations/1792384949000000000-0/vehicle-positions.pb
  Trip updates           http://127.0.0.1:8080/v1/generations/1792384949000000000-0/trip-updates.pb
  Alerts                 http://127.0.0.1:8080/v1/generations/1792384949000000000-0/alerts.pb
  Static schedule        http://127.0.0.1:8080/v1/generations/1792384949000000000-0/static.zip
  Generation URLs change on every refresh; read the feed set for the current ones.
```

With tracks on, the banner lists each track source (Amtrak status, NJ Transit RailData, the
Hartford Line board) and why any of them is off. The printed URLs are the first generation's
only. Query the manifest rather than a mutable feed URL:

```bash
manifest=$(curl -fsS http://127.0.0.1:8080/v1/feed-set.json)
vehicle_url=$(printf '%s' "$manifest" | jq -r '.urls.vehicle_positions')
curl -fsS "http://127.0.0.1:8080${vehicle_url}" --output vehicle-positions.pb
```

## Container

Versioned releases are published for `linux/amd64` and `linux/arm64` at
`ghcr.io/tracksidetransport/amtrak-gtfs-rt`. The image is public, so released tags can be pulled
without a registry login:

```bash
docker pull ghcr.io/tracksidetransport/amtrak-gtfs-rt:0.12.1
```

`amtrak-gtfs-rt` is the only package this repository publishes. From `v0.8.0` it is one image,
built from the root `Dockerfile`, that contains the service, the browser worker, and the
validator, so there is nothing else to pull. Each release pushes the version tag (`0.12.1`), a
minor tag (`0.10`), and `latest`; `docker compose pull` fetches the version the Compose file names,
and `image-release.txt` records the manifest digest and both platform digests.

> [!WARNING]
> **Deprecated:** `ghcr.io/sohampatwardhan/amtrak-gtfs-rt-track-fetcher` and
> `ghcr.io/sohampatwardhan/amtrak-gtfs-rt-advisory-fetcher` (published with `v0.7.0` and
> `v0.7.1`) are replaced by the browser worker inside `amtrak-gtfs-rt`. They receive no new
> versions. Remove the `track-fetcher` and `advisory-fetcher` services and any
> `AMTRAK_TRACKS_AMTRAK_URL` or `AMTRAK_ADVISORIES_URL` that points at them; see
> [Upgrading from the three-container layout](#upgrading-from-the-three-container-layout). A
> maintainer unlinks and deletes the two packages after the first one-image release, once the owner
> confirms; deleting a package cannot be undone.

> [!TIP]
> `latest` is a convenience pointer that can move. For reproducible production deployment, pin the
> manifest digest recorded in the release's `image-release.txt`:
>
> ```bash
> docker pull ghcr.io/tracksidetransport/amtrak-gtfs-rt@sha256:<release-manifest-digest>
> ```

### The one image

The root `Dockerfile` builds **one image** with every feed and helper in it
([design](docs/one-container.md)). `v0.8.0` is the first release to publish it; `0.7.1` and earlier
are the `scratch` service image, with the two fetcher images beside it.

| Part | What it is |
|------|------------|
| `tini` | PID 1. Reaps zombies and forwards signals. |
| `amtrak-gtfs-rt-service` | The static musl binary in combined mode: one `getTrainsData` poll per cycle, the daily `GTFS.zip`, and the HTTP API on `:8080`. |
| Browser worker | `python3 -m worker` ([`browser-worker/`](browser-worker/README.md)) with one headless Chromium, on `127.0.0.1:8081` only. The service starts it only when `AMTRAK_TRACKS_AMTRAK` or `AMTRAK_ADVISORIES` is on, restarts it with backoff, and exits non-zero after 5 failed starts in a row so the restart policy takes over. With both off, no Python or Chromium process runs. |
| Validator | A `jlink`'d glibc Java 17 runtime and the MobilityData validator v8.0.1, rebuilt from SHA-256-pinned source with reviewed security-version overrides; the upstream suite runs during the build and a fixed reproducible JAR digest gates copy-forward. |
| Base | `python:3.12-slim-bookworm`, digest-pinned and upgraded at build time. Chromium needs glibc, so the image is no longer `scratch`. |

It is about 1 GB uncompressed on linux/arm64, most of it Chromium.

```bash
docker run -d -p 127.0.0.1:8090:8080 -v amtrak-data:/data \
  ghcr.io/tracksidetransport/amtrak-gtfs-rt:0.12.1
curl -fsS http://127.0.0.1:8090/v1/feed-set.json
```

To run a build of this checkout instead, `docker build --tag amtrak-gtfs-rt:local .` and use
`amtrak-gtfs-rt:local` as the image. No other settings are needed. The image binds `0.0.0.0:8080` and sets
`AMTRAK_ALLOWED_PEER_IPS=gateway`: the keyword resolves, once at startup, to the container's IPv4
default gateway, which is the address a request through a published port arrives from. So the
`-p` binding decides who can reach the feed. `-p 127.0.0.1:8090:8080` keeps it on the host;
`-p 8090:8080` exposes it on every interface, as for any other container. `Forwarded` and
`X-Forwarded-For` are still ignored. With no default route (`--network none`) the keyword admits
nobody and only loopback peers are served. Other containers on the same network are not the
gateway; list their exact IPs beside the keyword (`gateway,172.31.240.10`).

**A private network where the caller's address changes on every deploy** (Railway, Fly.io, a
Kubernetes pod network) cannot be listed by exact address. Name the network's range instead:
`AMTRAK_ALLOWED_PEER_IPS=fd12:3456::/32`, or `10.0.0.0/8`, with `gateway` and exact addresses
beside it if you also need them. Take the range from the platform's private-network
documentation, and keep it as narrow as the platform allows. A prefix of `0` is refused, since a
range that admits every peer is no allowlist. A platform whose private network is IPv6-only needs
`AMTRAK_BIND_ADDR=[::]:8080`; on Linux that listens on IPv4 too unless the host sets
`net.ipv6.bindv6only=1`, and an IPv4 client then arrives as `::ffff:a.b.c.d`, which the service
judges as its IPv4 address. Do not give the service a public domain or published port on that platform: its edge proxy may
connect from an address inside the range, and would be admitted.

> [!WARNING]
> With `--network host` the container shares the host's interfaces, so `0.0.0.0:8080` listens on
> every host interface and `gateway` is your LAN router. Keep a host-networked run on loopback:
>
> ```bash
> docker run -d --network host -e AMTRAK_BIND_ADDR=127.0.0.1:8080 -e AMTRAK_ALLOWED_PEER_IPS= \
>   -v amtrak-data:/data ghcr.io/tracksidetransport/amtrak-gtfs-rt:0.12.1
> ```

Turn browser sources off with their flags (`-e AMTRAK_TRACKS_AMTRAK=off -e AMTRAK_ADVISORIES=off`).
`docker stop` stops the worker, then the service, inside the default 10-second grace period.

**Image contract:** runs as UID/GID `10001` (home `/home/amtrak`), entrypoint
`tini -- /usr/local/bin/amtrak-gtfs-rt-service`, documented port `8080/tcp`, persistent volume
`/data`, and a Docker healthcheck (`amtrak-gtfs-rt-service --healthcheck`) that fails when `/livez`
is not `200` or, while the service runs the browser worker, when the worker's listener does not
answer. Container defaults differ from the host defaults:

| Variable | Host default | Container default |
|----------|--------------|-------------------|
| `AMTRAK_OUTPUT_DIR` | `./out` | `/data` |
| `AMTRAK_GTFS_VALIDATOR_JAR` | `./tools/gtfs-validator-v8.0.1-cli.jar` | `/opt/amtrak/gtfs-validator-v8.0.1-amtrak-hardened.1-cli.jar` |
| `AMTRAK_BIND_ADDR` | `127.0.0.1:8080` | `0.0.0.0:8080` |
| `AMTRAK_ALLOWED_PEER_IPS` | empty (loopback only) | `gateway` |

The host rule is unchanged: a host binary that binds a non-loopback address with no allowlist
refuses to start, and so does the image with `AMTRAK_ALLOWED_PEER_IPS=` set empty.

The [Compose stack](#compose-stack) adds the hardening defaults: read-only root filesystem, tmpfs
`/tmp` and home, all capabilities dropped, `no-new-privileges`, memory and PID limits, and a 64 MB
`/dev/shm` for Chromium.

`docker build --build-arg BROWSER_BUNDLE=full` adds full Chromium and Xvfb for
`BROWSER_MODE=xvfb-headful`, the fallback if Amtrak blocks the headless shell.

[`docker-bake.hcl`](docker-bake.hcl) builds this one image (`docker buildx bake`).

### Health, readiness, manifest, and artifacts

```bash
# Docker liveness (public; used by HEALTHCHECK):
docker inspect -f '{{.State.Health.Status}}' <container>
curl -fsS http://127.0.0.1:8080/livez

# Feed readiness — 200 only while the current generation is < 300s old (peer-gated):
curl -fsS http://127.0.0.1:8080/readyz

# Manifest first, then only the URLs it returns (peer-gated):
manifest=$(curl -fsS http://127.0.0.1:8080/v1/feed-set.json)
static_url=$(printf '%s' "$manifest" | jq -r '.urls.static_zip')
curl -fsS "http://127.0.0.1:8080${static_url}" --output static.zip
```

`/livez` is the Docker health signal: process liveness only. `/readyz` is a separate, peer-gated
feed-availability signal. They are deliberately distinct, so Docker does not restart a healthy
process that is merely waiting for its first good generation.

### Volume retention and rollback

> [!IMPORTANT]
> Generations live only in the mounted volume, so **retain the named volume across upgrades**.

`GenerationStore` recovers the last complete, valid generation on startup and rejects partial
state, so recreating the container over the same volume — even before any successful upstream
refresh — recovers the previous last-good feed set byte-for-byte.

Each realtime poll publishes a new immutable generation. The static ZIP rarely changes, so it is
stored once under `blobs/<sha256>` and hard-linked into `generations/<id>/static.zip`. Served URLs
stay `/v1/generations/{id}/static.zip`; only the inode is shared.

After every publish, and again on startup, the store applies three limits to generations that are
**not** the current feed set:

1. **Retention window.** A generation is deleted once it has been superseded for
   `AMTRAK_GENERATION_RETAIN_SECS` (default 600). This keeps a reader that fetched the previous
   manifest able to download the artifact URLs it names. The supersession time is the newer
   generation's manifest mtime, so the window is measured from disk and survives restarts: after
   an outage, everything that went stale while the service was down is removed at startup.
2. **Count cap.** At most `AMTRAK_GENERATION_MAX` generations (default 20, current included) are
   kept. This is a backstop and wins over the window, so a fast poll cannot grow the store.
3. **Byte budget.** The oldest are deleted until unique bytes are within
   `AMTRAK_GENERATION_BUDGET_BYTES` (default 256 MiB; `0` disables this cap).

Every retained generation is held in memory for lock-free responses, so the count cap also bounds
resident memory. Startup reads only the current generation, prunes the volume by directory
metadata, and then loads the survivors, so it uses about the same memory however many directories
an older release left behind. The current generation is never deleted, even when it alone is
larger than the budget. If the filesystem still cannot hold the next publish, older non-current
generations are removed until there is room or only the current feed set remains.

```mermaid
flowchart TD
  poll["Realtime poll"] --> publish["Write generations/id"]
  publish --> blob{"Static SHA-256 already in blobs/?"}
  blob -->|yes| link["Hard-link generations/id/static.zip"]
  blob -->|no| store["Write blobs/sha256, then hard-link"]
  link --> marker["Replace current marker"]
  store --> marker
  marker --> age["Delete generations superseded longer than the window, or beyond the count cap"]
  age --> cap{"Unique bytes over budget?"}
  cap -->|yes| drop["Delete oldest generation that is not the current feed set"]
  drop --> cap
  cap -->|no| serve["GET /v1/generations/id/static.zip"]
```

> [!TIP]
> Size the volume about one static ZIP larger than the budget, because a publish briefly keeps the
> previous generation beside the new one. On a 512 MiB tmpfs, the old unbounded layout (about
> 19 MiB copied into every generation) filled the disk by the 27th publish. Dedup plus the 256 MiB
> cap keeps that from happening.

Rollback is running the preceding image tag against the retained volume. Immutable artifacts are
never rewritten and there is no on-disk migration:

```bash
docker rm -f <container>                       # keep the volume
docker run -d --network amtrak-net -p 127.0.0.1:8080:8080 \
  -e AMTRAK_BIND_ADDR=0.0.0.0:8080 -e AMTRAK_ALLOWED_PEER_IPS=172.31.240.1 \
  -v amtrak-data:/data \
  ghcr.io/tracksidetransport/amtrak-gtfs-rt@sha256:<release-manifest-digest>
```

### Smoke test

[`scripts/test-container.sh`](scripts/test-container.sh) runs a bounded, fail-closed smoke test
against a built image on an isolated bridge and named volume. It:

- waits for health, readiness, and the manifest, then fetches and independently decodes all four
  artifacts;
- asserts that denied-peer and spoofed-header requests get `403`, and that a wildcard bind without
  a policy and a non-writable `/data` refuse to start;
- verifies retained-volume recovery;
- records image size and time-to-health, and exports an SBOM plus a CVE report under
  `validation-reports/container/`.

CVE scanning prefers Docker Scout (needs `docker login`) and falls back to
[grype](https://github.com/anchore/grype) if it is installed (no auth required). Unavailable CVE
evidence is reported as such, never assumed clean. The smoke-only shell/curl helper is separately
digest-pinned and never enters the production image. Reviewed release evidence is retained under
[`.security/risk-acceptance/evidence/`](.security/risk-acceptance/evidence/).

```bash
scripts/test-container.sh amtrak-gtfs-rt:local
```

### Release evidence and licensing

The tag-triggered (or explicit main-only recovery) workflow builds and tests each architecture
separately, scans each exact platform digest, attaches its SPDX SBOM as a registry attestation, and
only then assembles the public version tags. The final multi-platform digest receives a provenance
attestation. The GitHub Release records that digest and attaches per-platform SPDX SBOMs,
vulnerability reports, and license evidence. No release workflow deploys a running service.

The one image is built natively on amd64 and arm64 runners and must pass the container smoke test
and the fixable Critical and High policy above on both platforms before any version tag is
created. The release workflow no longer builds or publishes the two fetcher images. Recovering a
tag that published them (`v0.7.0`, `v0.7.1`) is not supported, because their images and release
evidence are already complete.

The project is licensed `AGPL-3.0-only`. The complete project license and generated Rust
third-party notices are available inside every released image at `/licenses/`, in the repository,
and as GitHub Release assets. `/licenses/README` (`container/licenses/README`) is the index of the
notices for everything else in the image: the MobilityData validator, the Chromium and ffmpeg
downloads, the Java runtime, every Debian package, CPython and every Python package, and the
Node.js bundled with Playwright. `scripts/verify-release-image.sh` checks them all, on both
architectures in every pull request's CI and on each release platform digest, so a release with a
missing notice cannot be published. OCI labels identify the exact source repository, revision, version, and project license.

> [!NOTE]
> Still out of scope: anonymous public exposure of a running feed service, reverse-proxy or
> forwarded-identity trust, Docker Hub publication, and orchestration.

## Deployment

### Raspberry Pi (linux/arm64)

Every released image has a native `linux/arm64` build, so a Raspberry Pi on a 64-bit OS pulls it
instead of building Chromium on the device. With Docker Engine and the Compose plugin installed,
follow [Install with Docker](#install-with-docker); no checkout is needed. `v0.8.0` is the first
release that ships the one image.

Without Compose, pull the image as in [Container](#container). Check that a pulled image is
the arm64 build with `docker image inspect --format '{{.Architecture}}' <image>`. A 32-bit OS
cannot run these images; there is no `linux/arm/v7` build. To build on the Pi instead, use
`AMTRAK_IMAGE_TAG=local docker compose up -d --build`.

**Turn on the memory cgroup first.** Raspberry Pi kernels usually boot with the memory cgroup
disabled (`cgroup_disable=memory` in `/proc/cmdline`). Docker then ignores the Compose
`mem_limit` without failing: `docker info` prints `WARNING: No memory limit support`, the
container runs with no memory limit, and `docker stats` shows `0B / 0B`. Check with:

```bash
grep -o 'cgroup_[a-z]*=memory' /proc/cmdline       # prints cgroup_disable=memory when it is off
cat /sys/fs/cgroup/cgroup.controllers              # lists memory when it is on
```

To turn it on, add `cgroup_enable=memory` to the end of the single line in
`/boot/firmware/cmdline.txt` (`/boot/cmdline.txt` on older images), reboot, and recreate the
container (`docker compose up -d --force-recreate`). Without it, a memory leak can exhaust the
whole Pi instead of stopping at the container's limit.

### Process supervisor

Run it under a process supervisor. The service exits with a non-zero status if any of its
long-lived tasks (poller, static refresher, HTTP server) stops unexpectedly, so a supervisor
configured to restart on failure brings it back:

```ini
[Service]
ExecStart=/usr/local/bin/amtrak-gtfs-rt-service
Environment=AMTRAK_OUTPUT_DIR=/var/lib/amtrak-gtfs-rt
Restart=on-failure
```

> [!WARNING]
> The built-in HTTP layer is the supported access boundary. Do not expose the generation directory
> through a generic file server: that would bypass peer authorization, readiness semantics, strict
> identifier parsing, and manifest-first discovery.

## Configuration (environment variables)

| Variable | Default | Description |
|----------|---------|-------------|
| `AMTRAK_STATIC_URL` | `https://content.amtrak.com/content/gtfs/GTFS.zip` | Static GTFS source |
| `AMTRAK_OUTPUT_DIR` | `./out` | Where feed files are written and served from |
| `AMTRAK_POLL_SECS` | `45` | Realtime poll interval (seconds) |
| `AMTRAK_STATIC_REFRESH_SECS` | `86400` | Static feed refresh interval (seconds) |
| `AMTRAK_FALLBACK_ASM` | on | The [fallback position source](#fallback-position-source): used only when the Amtrak source fails or returns nothing. Accepts the same on/off words as `AMTRAK_TRACKS`; any other value is a startup error |
| `AMTRAK_FALLBACK_ASM_URL` | `https://asm-backend.transitdocs.com/map` | Override for the fallback's map URL. An explicitly empty value turns the fallback off |
| `AMTRAK_FILTER_CAPITAL_CORRIDOR` | off | Drop Capital Corridor (route 84); a better feed exists via 511.org. Accepts the same on/off words as `AMTRAK_TRACKS`; any other value is a startup error |
| `AMTRAK_BIND_ADDR` | `127.0.0.1:8080` | HTTP bind address; non-loopback requires an allowlist |
| `AMTRAK_ALLOWED_PEER_IPS` | empty | Comma-separated exact peer IPs, CIDR ranges (`10.0.0.0/8`, `fd12:3456::/32`; prefix `0` is refused), or the keyword `gateway` (the IPv4 default gateway, resolved at startup; the image default); empty admits loopback only |
| `AMTRAK_PUBLIC_URL` | empty | Base URL the startup banner prints, for a listener reached through a published port (Compose sets `http://127.0.0.1:8090`). Display only. Empty prints the bind address, with `0.0.0.0` shown as `127.0.0.1` |
| `AMTRAK_GTFS_VALIDATOR_JAR` | `./tools/gtfs-validator-v8.0.1-cli.jar` | Readable, approved MobilityData validator 8.0.1 CLI JAR (official host artifact or repository-hardened container build) |
| `AMTRAK_GENERATION_BUDGET_BYTES` | `268435456` (256 MiB) | Unique on-disk bytes kept for generations. The current feed set is never deleted. `0` disables the cap |
| `AMTRAK_GENERATION_RETAIN_SECS` | `600` | Seconds a superseded generation stays addressable, measured from the newer generation's write time on disk. `0` deletes it as soon as it is superseded |
| `AMTRAK_GENERATION_MAX` | `20` | Most generations kept on disk and in memory, current included. Must be at least `1`; wins over the retention window |
| `AMTRAK_VALIDATOR_CACHE` | on | Skip the Java GTFS validator when the static ZIP's SHA-256 already has an accept or standards-reject result. `off` validates every fetch |
| `AMTRAK_ADVISORIES` | on | Merges Service Alerts & Notices into `alerts.pb`. Set `off`, `false`, `0`, or `no` to turn it off; any other value is a startup error. Fail-open: without a reachable browser worker, only the ASM and Surfliner alerts publish |
| `AMTRAK_ADVISORIES_URL` | `http://127.0.0.1:8081/service-alerts-and-notices` (built-in browser worker) | Override for the notices snapshot, for example a worker run elsewhere. Plain HTTP to `www.amtrak.com` is Akamai-blocked |
| `AMTRAK_ADVISORIES_TTL_SECS` | `900` | Minimum seconds between advisory page fetches |
| `AMTRAK_TRACKS` | on | Publishes live platform/track and gate assignments. Set `off`, `false`, `0`, or `no` to turn them off; any other value is a startup error. Fail-open |
| `AMTRAK_TRACKS_PLATFORMS` | `NYP=1-21;NWK=A,1-5;NHV=1-4,8,10,12,14` | Covered stations and their real tracks (`STOP=labels`, ranges allowed, `track@gate` for a gated track). Each becomes a platform stop |
| `AMTRAK_TRACKS_REFRESH_SECS` | `60` | Seconds between background board refreshes |
| `AMTRAK_TRACKS_MAX_AGE_SECS` | `300` | Oldest board reading that may still be published |
| `AMTRAK_TRACKS_REQUEST_TIMEOUT_SECS` | `10` | Timeout for each board request |
| `AMTRAK_TRACKS_RAILDATA_BASE` | `https://raildata.njtransit.com/api/TrainData` | NJ Transit RailData `TrainData` base URL |
| `NJT_RAILDATA_USERNAME` | empty | Registered RailData username. Set with the password, or set neither |
| `NJT_RAILDATA_PASSWORD` | empty | Registered RailData password. Never commit this |
| `AMTRAK_TRACKS_NJT_STATIONS` | `NY,NP,NA,MP,NB,PJ,TR,PH` | RailData station codes to read. Each code needs a map entry |
| `AMTRAK_TRACKS_STATION_MAP` | `NY=NYP,NP=NWK,NA=EWR,MP=MET,NB=NBK,PJ=PJC,TR=TRE,PH=PHL` | RailData code to Amtrak GTFS `stop_id`. Overrides or extends the default |
| `AMTRAK_TRACKS_HARTFORD` | on | The Hartford Line board for New Haven. Set `off` to skip it |
| `AMTRAK_TRACKS_HARTFORD_URL` | `https://hartfordline.com/connecting-train-status/` | New Haven board URL. Setting it empty also skips the board |
| `AMTRAK_TRACKS_HARTFORD_STOP` | `NHV` | Amtrak `stop_id` for that board |
| `AMTRAK_TRACKS_AMTRAK` | on | Amtrak's own track and gate status documents, read through the browser worker. Set `off` to skip them |
| `AMTRAK_TRACKS_AMTRAK_URL` | `http://127.0.0.1:8081/tracks.json` (built-in browser worker) | Override for Amtrak's status JSON. Setting it empty also skips that source and logs a warning at startup. This is not `www.amtrak.com`; that host blocks plain HTTP |
| `AMTRAK_STOP_NAMES` | on | Renames `stops.txt` from Amtrak's station names (see [Station names](#station-names)). Takes effect only when `AMTRAK_TRACKS` and `AMTRAK_TRACKS_AMTRAK` are on. Set `off` to publish Amtrak's own names with no `+names` suffix |
| `AMTRAK_STOP_NAMES_REFRESH_SECS` | `1209600` | Seconds between renamings (14 days), and, when the service starts the browser worker, how often the worker refetches Amtrak's station directory (it passes this as `STATIONS_REFRESH_SECS`, unless that is set). The first renaming comes 24 hours after the worker's first successful directory fetch. The service reads the worker's `/stations.json` at most this often, unless a renaming is requested with `refresh-station-names`. `604800` is weekly. See [Station names](#station-names) |
| `AMTRAK_TRACKS_RETAIN_GRACE_SECS` | `900` | How long an Amtrak track stays published after the stop's latest time |
| `AMTRAK_TRACKS_BASE_INTERVAL_SECS` | `900` | Seconds between full track polls. Hot stations, including a lead-time profile such as PVD, are still checked every `POLL_INTERVAL_SECS` between them. Read by the browser worker |
| `AMTRAK_TRACKS_LEAD_TIME_FILE` | empty | An `amtrak-station-lead-time/v1` JSON file. Only `confidence=observed` with `compared_to_default=wider` changes a station's lookahead and hot window. Read by the browser worker |
| `AMTRAK_TRACKS_DEBOUNCE_SECS` | `5` | Quiet time that collapses a burst of `train` or `station` queries on trip updates into one early refresh. A bad value is a startup error |
| `AMTRAK_TRACKS_MIN_GAP_SECS` | `90` | Least time between early refreshes of one train |
| `AMTRAK_TRACKS_MAX_EARLY` | `24` | Most trains one early flush may release |
| `AMTRAK_ROLE` | unset | Removed. Any value other than unset, empty, or `combined` refuses to start; see [Upgrading from the three-container layout](#upgrading-from-the-three-container-layout) |

> [!CAUTION]
> Pass `NJT_RAILDATA_USERNAME` and `NJT_RAILDATA_PASSWORD` through the environment only. Never put
> them in the repository, a Compose file, or an image.

The browser worker has its own settings, documented in
[`browser-worker/README.md`](browser-worker/README.md). Its notices settings carry a `NOTICES_`
prefix so they do not collide with the track source's `POLL_INTERVAL_SECS` and
`MAX_STALE_SECS`.

## Compose stack

One Compose file, `docker-compose.yml`, runs one service, `amtrak-gtfs-rt`: the one image with
its browser worker inside, every optional source on, and the hardening defaults. It names the
released GHCR image at the version in `docker-compose.yml`, so it is pulled instead of built. Every
GitHub Release attaches the file, so it works by itself in an empty directory
([Install with Docker](#install-with-docker)) as well as from the repository root:

```bash
docker compose pull && docker compose up -d
```

The service keeps its `build:` section, so it still builds from a checkout. `--build` tags the
result with the same GHCR name; set `AMTRAK_IMAGE_TAG` to keep local builds apart from a pulled
release:

```bash
docker compose up -d --build                         # build from this checkout
AMTRAK_IMAGE_TAG=local docker compose up -d --build  # ...tagged :local instead of :0.12.1
```

```mermaid
flowchart LR
  host["Host loopback 127.0.0.1:8090"] --> svc
  subgraph net["Compose network amtrak 172.31.240.0/24"]
    subgraph box["amtrak-gtfs-rt container"]
      svc["service :8080"]
      worker["browser worker 127.0.0.1:8081"]
      svc -->|"starts, restarts, stops"| worker
    end
  end
  svc --- data[("amtrak-data volume")]
```

That service sets:

```text
AMTRAK_TRACKS=on
AMTRAK_TRACKS_AMTRAK=on
AMTRAK_ADVISORIES=on
AMTRAK_ALLOWED_PEER_IPS=gateway,172.31.240.10
AMTRAK_PUBLIC_URL=http://127.0.0.1:8090
```

`gateway` is the Compose network's gateway, `172.31.240.1`, which is where requests through the
published port arrive. `172.31.240.10` is the optional proxy. A `403` means the observed peer
differs; the denied request logs `peer=<ip>`.

NJ Transit's tracks also need `NJT_RAILDATA_USERNAME` and `NJT_RAILDATA_PASSWORD`, for example in
the `.env` file next to `docker-compose.yml`, which Compose reads; without them that board is
skipped. Turn sources off with their flags. With both browser sources off, no Python or Chromium
process runs:

```bash
AMTRAK_TRACKS_AMTRAK=off AMTRAK_ADVISORIES=off docker compose up -d
AMTRAK_TRACKS=off docker compose up -d   # no track stamps or platform stops at all
```

The feed is published on host loopback port 8090 (`http://127.0.0.1:8090`), leaving host port 8080
free for other services. The worker is never published.

Compose confines the container: a read-only root filesystem, tmpfs `/tmp` and `/home/amtrak`
(Chromium's profile), all capabilities dropped, `no-new-privileges`, a 1.5 GB memory limit, a
512-process limit, and a 64 MB `/dev/shm` (Chromium runs with `--disable-dev-shm-usage`). `/data`
is the only writable volume. Playwright's bundled Chromium is not a package Grype can see, so
keeping the pinned Playwright version current is what keeps Chromium patched.

> [!TIP]
> The worker uses `chromium-headless-shell`, the lightest browser that passes Amtrak's Akamai
> check. If Amtrak starts rejecting it, rebuild with full Chromium and Xvfb and run it headful.
> The image gets larger and headful Chromium uses more memory:
>
> ```bash
> AMTRAK_IMAGE_TAG=local FETCHER_BROWSER_BUNDLE=full FETCHER_BROWSER_MODE=xvfb-headful \
>   docker compose up -d --build
> ```

The optional `proxy` profile builds its Caddy image from the `proxy/` directory, so it needs the
repository; the released Compose file alone runs only `amtrak-gtfs-rt`.

Without Compose, run the image by itself (no hardening defaults, every source on):

```bash
docker run -d -p 127.0.0.1:8090:8080 -v amtrak-data:/data \
  ghcr.io/tracksidetransport/amtrak-gtfs-rt:0.12.1
```

### Upgrading from the three-container layout

`main` briefly ran three containers (`vehicle-positions`, `trip-updates`, `alerts`) selected by
`AMTRAK_ROLE`. That layout never shipped in a release and is gone:

- Unset `AMTRAK_ROLE`. Any value other than unset, empty, or `combined` now refuses to start, with
  an error that names this section.
- Run the one `amtrak-gtfs-rt` service (above). A `docker-compose.override.yml` that names
  `vehicle-positions`, `trip-updates`, or `alerts` must name `amtrak-gtfs-rt` instead.
- The `fleet/` and `contrib/` directories that the roles wrote on the shared volume are no longer
  read or written. Delete them from an existing `amtrak-data` volume to reclaim the space they
  took (they were never pruned):

  ```bash
  docker run --rm -v amtrak-data:/data --entrypoint sh busybox -c 'rm -rf /data/fleet /data/contrib'
  ```

From v0.7.1 (the service plus the two fetcher sidecars), remove the `track-fetcher` and
`advisory-fetcher` services and any `AMTRAK_TRACKS_AMTRAK_URL` or `AMTRAK_ADVISORIES_URL` that
points at them; the built-in worker replaces both.

## Fallback position source

When the Amtrak source errors or returns an empty batch, the next source in the chain takes over,
so the feed keeps publishing positions and delays instead of going stale. The fallback reads the
[TransitDocs](https://transitdocs.com) ASM train map (`asm-backend.transitdocs.com/map`), the same
endpoint the catenary crate already reads for alerts. It makes **no request while the Amtrak source
is healthy**, and at most one per cycle while it is not.

Each Amtrak train in the map is matched to a static trip by its train number (`trip_short_name`)
and the service calendar on the train's service date (its origin date, or the day after for a
train that leaves the West in the evening after midnight Eastern), and a train with no active
matching trip is left out, so every trip and stop id in the batch resolves against the static feed. Delays are the
map's per-stop `variance` values (seconds); positions convert mph to metres per second. On the day
this was written, 82 of 93 live Amtrak trains resolved to a static trip. While the fallback is
the source, `/v1/feed-set.json` names it (`source: transitdocs-asm`), trips carry no track or gate
stamps, and `alerts.pb` carries the station and passenger notices (from the same cache the Amtrak
source uses) but no train-status alerts, which come only with the Amtrak source's batch. Each
train keeps the identity the Amtrak source gives it: entity id and `vehicle.id` such as
`20261119-172` (service date and train number), and `vehicle.label` the train number, on its trip
update and its vehicle position.

Each cycle that falls back logs a `WARN` line, `primary realtime source failed; falling back`,
with the Amtrak source's error (a timeout, connection failure, HTTP status, or decode failure,
with any URL removed). When the Amtrak source answers again, one `INFO` line says it recovered.

The client is original code written against the endpoint's public JSON, not a copy of anyone's
code. Credit for the data goes to TransitDocs. I could not find published terms of use for that
endpoint; check that your use suits them, or turn the fallback off with `AMTRAK_FALLBACK_ASM=off`.
RailRat, named in the original design, is not implemented.

## Service Alerts & Notices

Station Advisories and Passenger Advisories from Amtrak's notices page are merged into the
published `alerts.pb` only when an operator turns them on. The Rust service does not run a
browser. `www.amtrak.com` resets plain HTTP clients (Akamai), so the supported source is the
notices source of the [browser worker](browser-worker/README.md). The worker snapshots the
notices list and each linked `/alert/...` detail page. The service GETs those pages on the worker
origin: `header_text` is the list title, and `description_text` is the detail body (effective
date, paragraphs, and PSN). A missing detail page keeps that alert's title and effective date.

Every published alert has a `header_text`. The per-train alerts from Amtrak's train status (entity
ids such as `20261117-98`) arrive with only a description, so the service titles each one from the
description's leading label and the informed trip's train number: `Train 98: Delay Notification`,
`Train 98: Service Resumption`, or `Train 98 service alert` when there is no label. When every
notice in the description is a `Delay Notification`, `effect` is `SIGNIFICANT_DELAYS`; otherwise
it is left unset.

The worker re-renders the notices list on `NOTICES_POLL_INTERVAL_SECS` (default 15 minutes), in a
fresh browser context in its one Chromium. It samples
the page HTML until the size is stable and the advisory markup is present, then closes the
renderer instead of waiting out the page's ~20 second timers. Detail pages already stored within
`NOTICES_DETAIL_TTL_SECS` (default 24 hours) are not rendered again; the HTTP server keeps serving
them for `NOTICES_DETAIL_MAX_STALE_SECS` (default 24 hours, and it must be at least the TTL). The
list snapshot uses `NOTICES_MAX_STALE_SECS`.

```mermaid
flowchart TD
  tick["Every NOTICES_POLL_INTERVAL_SECS"] --> list["Render notices list until HTML size is stable"]
  list --> kill["Close the page; close the context at the end of the cycle"]
  kill --> due{"Detail younger than NOTICES_DETAIL_TTL_SECS?"}
  due -->|yes| cache["Keep the cached detail page"]
  due -->|no| detail["Render that detail until its size is stable, then close it"]
  cache --> http["HTTP snapshot"]
  detail --> http
  http --> service["Rust service GETs the list and /alert pages"]
```

> [!NOTE]
> Advisories fail open. A list fetch or parse failure, a stopped browser worker, or
> `AMTRAK_ADVISORIES=off` adds no advisory entities and still publishes trip updates and vehicle
> positions. A missing worker does not fail a generation.

## Platform and track assignments

Trip updates carry the live track at stations whose boards publish it, and the boarding gate where
Amtrak posts one, in the form the GTFS-Realtime reference defines:
`stop_time_properties.assigned_stop_id` names a platform stop that exists in the published static
feed, and that stop's `platform_code` is what riders see (`24`, or `24 (Gate H)`). This is on by
default; `AMTRAK_TRACKS=off` publishes Amtrak's feeds without it.

> [!IMPORTANT]
> Tracks change the published **static** feed as well as trip updates. Consumers that
> list every row of `stops.txt` should filter by `location_type` or `parent_station`, so parent
> stations and platforms do not show up as separate places. Consumers that match stop times by
> `stop_id` should fall back to `stop_sequence` when `stop_id` is absent.

### Static feed

Amtrak's `stops.txt` has one plain stop per station, referenced directly by `stop_times.txt`, so
the service adds structure for each station in `AMTRAK_TRACKS_PLATFORMS`:

- a parent station `{stop}:station` (`location_type=1`);
- `parent_station={stop}:station` on the original stop, whose id and trips are unchanged;
- one platform stop per track, `{stop}:track:{label}` (`location_type=0`, `platform_code` = track);
- one more per track and gate Amtrak has posted together, `{stop}:track:{track}:gate:{gate}`
  (`platform_code` = `24 (Gate H)`, `stop_name` = `Washington Union Station Track 24 Gate H`).

```mermaid
flowchart TD
  parent["NYP:station (location_type 1)"] --> stop["NYP, Amtrak's scheduled stop (unchanged id and trips)"]
  parent --> t1["NYP:track:1 (platform_code 1)"]
  parent --> t2["NYP:track:2 (platform_code 2)"]
  parent --> tn["... one platform stop per track"]
  parent --> tg["NYP:track:12:gate:W (platform_code 12 (Gate W))"]
  stop -.->|"trip update assigned_stop_id"| t1
```

The published static version becomes `{feed_version}+tracks.{digest}`, where the digest changes
only when the platform list changes. When [station names](#station-names) apply, `+names.{digest}`
follows it (`{feed_version}+tracks.{digest}+names.{digest}`). `feed_info.txt`'s `feed_version` carries the same value, so it
matches the `feed_version` in every GTFS-Realtime header, as the reference requires;
`official-static.zip` keeps Amtrak's own version. Nothing else in Amtrak's feed changes, and the
other files are copied byte-for-byte (after the [stop-reference repair](#validation-gate), when one
applies). The augmented bytes go through the same MobilityData validator gate; if
augmentation fails or is rejected, Amtrak's feed is published unchanged and no tracks are stamped.
The only new validator notice is a `stop_without_stop_time` warning per platform stop, because no
scheduled trip calls at a platform directly.

### Platform list and observed tracks

The seeded list covers tracks from published track maps: New York Penn 1–21, Newark Penn A and
1–5, and New Haven Union's platform tracks (1–4, 8, 10, 12, 14). Add a known list ahead of time
with `AMTRAK_TRACKS_PLATFORMS`, for example `NYP=1-21;NWK=A,1-5;NHV=1-4,8,10,12,14;EWR=1-4`.

A track any source later reports that is not in that list is recorded as an observed platform in
`{AMTRAK_OUTPUT_DIR}/tracks/observed-platforms.txt`, and the static feed is rebuilt. The rebuild
waits 30 seconds so a burst of new labels is one refresh, and runs at most once every 10 minutes.
The track is stamped only once that platform stop is in the published snapshot.

- The file holds only observed labels, not the configured ones, so removing a track from
  `AMTRAK_TRACKS_PLATFORMS` takes effect, and deleting the file resets observations.
- It is loaded on startup, so a restart does not change the static version. A file that does not
  parse is renamed to `observed-platforms.txt.invalid` and ignored.
- Only stations in the active static feed are observed, and at most 1000 labels are kept.
- If the static validator rejects the feed with the observed platforms, it is rebuilt with the
  configured platforms alone, so one bad observation cannot remove every platform stop.

Labels are platform tokens such as `4`, `14`, `2A`, `A`, or the named track `MAIN` (Buffalo). A
track Amtrak posts with a boarding gate is recorded as `track@gate`, such as `24@H` at Washington
(`WAS=24@H` in the file); a gate is one to three uppercase letters or digits. Anything else, such
as `TBD`, is ignored, and a placeholder gate leaves the plain track. A station that is not in the static feed at all is
skipped.

### Trip updates

A matching stop time gets `assigned_stop_id={stop}:track:{label}` (or
`{stop}:track:{track}:gate:{gate}` for a gated track) and its `stop_sequence`, and its `stop_id` is
removed, as the reference prefers. GTFS-Realtime has no gate field, so the gate travels in the
assigned platform stop, which every consumer that reads `assigned_stop_id` already resolves. A stop time is stamped only when it is not skipped,
has a predicted time between one hour before and twelve hours after the generation, and visits its
station exactly once in the trip. Vehicle positions are unchanged.

### Sources and precedence

A background task reads the boards every `AMTRAK_TRACKS_REFRESH_SECS`; generation only reads its
latest results, so a slow or failed board never delays the feed. NJ Transit and Hartford readings
are published for at most `AMTRAK_TRACKS_MAX_AGE_SECS`, and a failed refresh never extends that
age.

When two sources name the same train and stop, the order is:

1. Amtrak's own status, while its document is fresh (fetched by the browser worker within
   `AMTRAK_TRACKS_MAX_AGE_SECS`). This is what the Amtrak app shows.
2. NJ Transit RailData.
3. The Hartford Line board.
4. An older Amtrak track that is still before departure.

The other boards fill the gap before Amtrak publishes a number, and a live NJ Transit or Hartford
reading replaces a stale Amtrak track, so a blocked browser worker cannot hold a track over a board's
track change.

```mermaid
flowchart TD
  maps["maps.amtrak.com getTrainsData"] --> dec["Decrypt in the browser worker"]
  dec --> win["Stops from 10 min past to 30 min ahead"]
  win --> hot["Boarding stop with tracks within 12 min, no track yet"]
  hot --> first["No document yet: first, 90s cooldown"]
  hot --> outer["Otherwise: 90s cooldown, 24 fetches max"]
  win --> outer
  first --> browser["One resident headless browser"]
  outer --> browser
  browser --> status["Status JSON for that train-day"]
  status --> snap["/tracks.json"]
  snap --> store["Assignment store"]
  njt["RailData NY NP NA MP NB PJ TR PH"] --> store
  hart["Hartford board at New Haven"] --> store
  store --> rank["Fresh Amtrak, then NJ Transit, then Hartford, then older Amtrak"]
  rank --> stamp["assigned_stop_id on trip updates"]
  status --> seen["Track not in the seeded list"]
  njt --> seen
  hart --> seen
  seen --> file["observed-platforms.txt"]
  file --> static["Next static refresh adds the platform stop"]
  static --> stamp
```

#### Amtrak's train-status API

Amtrak's own status covers every station where Amtrak posts a track. The service does not call
`www.amtrak.com` itself: it reads the track source of the
[browser worker](browser-worker/README.md), which serves `GET /tracks.json`, at
`AMTRAK_TRACKS_AMTRAK_URL` (default `http://127.0.0.1:8081/tracks.json`). The one image
starts the worker inside the container, and the service supervises it. Run directly on a host, nothing listens there until the
worker is started too; the source fails open, and `AMTRAK_TRACKS_AMTRAK=off` silences it.

Where Amtrak posts a boarding gate beside the track (`departure.gate.number`), the gate from that
same arrival or departure is kept with the track. On 2026-10-19 train 66 left Washington from track
24, gate `H`; its trip update gets `assigned_stop_id=WAS:track:24:gate:H`, a platform stop
whose `platform_code` is `24 (Gate H)`. Gates also appeared at New Carrollton, Minot, and Cary
(gate `A`). [`python -m worker.tracks.dump`](browser-worker/README.md#one-shot-track-dump) prints what
Amtrak posts for any train.

A track Amtrak shows at a station outside `AMTRAK_TRACKS_PLATFORMS` (Providence, for example) is
recorded as an observed platform, the static feed is rebuilt with `PVD:track:1`, and from then on
matching stop times carry `assigned_stop_id=PVD:track:1`.

On 2026-10-17 the app showed track 1 at Providence for train 167 about ten minutes before arrival
(`arrival.track.number` `1`, `asOf` 16:57, scheduled 17:06). Some stations publish hours earlier,
and that value is already on the document once the train is near the stop, so the worker polls
trains with a stop inside a 30-minute lookahead and a 10-minute lookback instead of the whole
fleet. A train is hot when a stop within about 12 minutes still has no track, counting only stops
where riders can board (a static `pickup_type` other than 1, so not Route 128 or Back Bay on a
Boston-bound train) at stations where a track has been published (a station in
`AMTRAK_TRACKS_PLATFORMS` or `observed-platforms.txt`). A hot train with no status document yet
goes ahead of the rest. A boarding stop at a station where no track has been seen yet still keeps
its train checked between full polls, so a fresh install polls Providence while it learns where
Amtrak publishes tracks. Every train, hot or not, waits a 90-second cooldown after Amtrak answers
for it, oldest fetch first, and a cycle makes at most 24 fetches. A track Amtrak has shown is kept until
the stop's latest scheduled or predicted time plus `AMTRAK_TRACKS_RETAIN_GRACE_SECS` (default 15
minutes), including when a later document drops the field after departure.

Stations where Amtrak's status documents carried a track on 2026-10-17:

| Amtrak | Station | When the track appeared |
| --- | --- | --- |
| `RTE` | Route 128, MA | Hours ahead |
| `PVD` | Providence, RI | About 8–10 minutes before arrival (train 167, track 1) |
| `KIN` | Kingston, RI | Overnight (`asOf` 01:18, train 167, track 1) |
| `OSB` | Old Saybrook, CT | Hours ahead |
| `NYP` | New York Penn | Hours ahead on the New York–Washington board (train 109, track 12, gate `W`) |
| `PHL` | Philadelphia 30th Street | Minutes before the stop |
| `WIL` | Wilmington, DE | Minutes before the stop |
| `BAL` | Baltimore Penn | Minutes before the stop |
| `BWI` | BWI Airport, MD | Hours ahead |
| `FBG` | Fredericksburg, VA | Minutes before the stop |
| `RVR` | Richmond Staples Mill Road, VA | Minutes before the stop |
| `NFK` | Norfolk, VA | Not recorded |
| `RHI` | Rhinecliff, NY | Overnight (`asOf` 01:19, train 49, track 1) |
| `BUF` | Buffalo-Depew, NY | Hours ahead (`asOf` 12:29, train 49, track `MAIN`) |
| `WTI` | Waterloo, IN | Overnight (`asOf` 01:19, train 49, track 1) |
| `TCL` | Tuscaloosa, AL | Not recorded |
| `LAJ` | La Junta, CO | Not recorded |

> [!NOTE]
> Amtrak publishes no list of the stations it posts tracks for. This table is a one-day sample: a
> twelve-train sample, the Lake Shore Limited (train 49), and the New York–Washington board. The
> worker reads whatever Amtrak posts, so a station not listed here is picked up as soon as Amtrak
> shows a track for it.
> [`python -m worker.tracks.coverage`](browser-worker/README.md#station-coverage) surveys the active fleet
> and writes an `amtrak-station-lead-time/v1` profile. `AMTRAK_TRACKS_LEAD_TIME_FILE` loads it:
> `observed` stations marked `wider` use their suggested windows, and every other station keeps
> the global window.

Amtrak posted no track that day for train 167 at Westerly (`WLY`), New Haven (`NHV`), or its New
York arrival, and none for train 1164 at Princeton Junction (`PJC`). New Haven comes from the
Hartford board and Princeton Junction from NJ Transit RailData. A track posted minutes before the
stop is why trains near a stop are polled every cycle; one posted hours ahead is already on the
document when the train enters the window.

The worker keeps a single `chromium-headless-shell` between polls and blocks image, font,
stylesheet, and media requests, and every host outside `amtrak.com`. The maps feed, which has no
track field, is decrypted without a browser and only decides who is near a stop. A browser failure
ends that cycle's fetches, and relaunches back off from 1 to 15 minutes. If every fetch in a cycle
fails, `/tracks.json` goes `503` after five minutes instead of serving old documents as current. In
Compose the worker runs inside the one service, which is read-only, has no capabilities, and
publishes only the feed port; the worker itself listens on `127.0.0.1:8081` and is never
published. The headless-shell build is the one the on-device notes ran on a Raspberry Pi 5
(`linux/arm64`), and the one image is published for `linux/arm64`.

> [!WARNING]
> The worker sends up to 24 status requests a minute to `www.amtrak.com`, fewer once trains near
> a stop already show their tracks. Check that this volume suits Amtrak's terms of use before
> running it.

#### NJ Transit RailData

RailData covers every station both railroads schedule. Amtrak rows are those whose `TRAIN_ID`
starts with `A`; the prefix and leading zeros are stripped before matching GTFS
`trip_short_name`. The codes are Appendix V of NJ Transit's Rail Real-time Data API, checked
against Amtrak's station codes:

| RailData | Amtrak | Station |
| --- | --- | --- |
| `NY` | `NYP` | New York Penn |
| `NP` | `NWK` | Newark Penn |
| `NA` | `EWR` | Newark Liberty Airport |
| `MP` | `MET` | Metropark |
| `NB` | `NBK` | New Brunswick |
| `PJ` | `PJC` | Princeton Junction |
| `TR` | `TRE` | Trenton |
| `PH` | `PHL` | Philadelphia 30th Street |

New York and the six New Jersey stops are Amtrak's scheduled stops in the state (FY25 fact sheet)
plus New York Penn. Philadelphia is the Atlantic City Line's terminal, which Amtrak also serves.
North Philadelphia (`NF` / `PHN`) is not polled: a few Keystone trains stop, and NJ Transit does
not. Wilmington, Baltimore, BWI, New Carrollton, and Washington are stop codes on Amtrak
itineraries in the same API, and NJ Transit does not operate them. Westerly is not in that station
list.

This source needs a registered RailData account from the
[NJ Transit developer portal](https://developer.njtransit.com/registration). Without credentials,
NJ Transit stations are skipped. One cached token is reused for the whole pass, and it is kept in
`{AMTRAK_OUTPUT_DIR}/tracks/raildata-token.json` (mode `0600`, never served). A token is requested
only when the cache is empty or older than 23 hours, and never more than 10 times in 24 hours, NJ
Transit's limit. The pass stops when credentials are rejected or that budget is spent. Any failed
token request (rejected credentials, an NJ Transit error such as `Missing user account.` for an
unknown username, or a network failure) pauses NJ Transit requests for an hour, so each failure
costs one request.

```bash
NJT_RAILDATA_USERNAME=... NJT_RAILDATA_PASSWORD=... \
  docker run --rm --network host -v amtrak-data:/data \
  -e NJT_RAILDATA_USERNAME -e NJT_RAILDATA_PASSWORD amtrak-gtfs-rt:local
```

> [!NOTE]
> The station codes were checked against NJ Transit's API appendix and Amtrak's station list, not
> yet against a live RailData response.

#### CTrail Hartford Line board

The CTrail Hartford Line connecting-train board covers New Haven Union, which is not an NJ Transit
RailData station. Amtrak's own status had no New Haven track for train 167 on 2026-10-17, while
this board showed track 3. Set `AMTRAK_TRACKS_HARTFORD_URL` empty to skip it.

## Station names

Amtrak's own `stop_name`s are often ambiguous or uninformative (`NYP` is "Ny Moynihan Train Hall At
Penn Station", and `BOS`, `BBY` and `BON` are all "Boston"). With `AMTRAK_STOP_NAMES` on (the
default), the service renames the plain stops in the published `static.zip` to the names on
Amtrak's departure boards, and no two stops share a `stop_name`. Only `stops.txt` changes. No
`stop_id`, `parent_station`, platform id or `platform_code` changes, and neither do the realtime
feeds or `official-static.zip`.

> [!IMPORTANT]
> Most `stop_name`s change. Consumers that match stops by name must re-match by `stop_id`. The
> static version also gains a `+names.{digest}` suffix; see [Consumer migration](#consumer-migration).

**The rule.** For each plain stop (not a generated parent or platform), the base `stop_name` is the
first available of:

1. the departure-board name (`displayName`) from a station status document;
2. that document's `name` ("City, ST");
3. the `name` in Amtrak's station directory;
4. today's static name.

Duplicates are then removed in order, repeating until nothing changes: (a) stops whose bare names
share a city take their "City, ST" form; (b) stops still equal add ` – ` plus the directory's
`facilityName64`; (c) anything still equal gets ` (CODE)`. A stop with no
source keeps its static name, made unique the same way.

`stop_desc` carries the station name, the facility (` – ` plus `facilityName64`, else the status
document's `facility`), and ` (in {directory name})` when the directory's city differs from the
station name's city. It is empty when it would equal `stop_name`. `tts_stop_name` is the
announcement name (`audioName`) where Amtrak has one, else empty. The generated parent
`{stop}:station` takes the stop's final name, and each platform is named from it (`New Haven (State
Street) Track 2`).

`wheelchair_boarding` is `1` for a station Amtrak flags as accessible (`stationAccessible` in
`https://www.amtrak.com/services/contentService.stationsinfo.json`, fetched by the worker with the
directory). It is station-wide: the stop and its generated `{stop}:station` parent carry it, and
the platform stops inherit it. Every other station is left empty (no information), because
Amtrak's `false` may mean "not assessed"; a value already in the feed is never overwritten.

Three custom columns carry Amtrak's raw flags, `1` or `0`, and are empty when Amtrak has no value
(unknown is not `0`): `amtrak_station_accessible` (`stationAccessible`, so a `0` stays
distinguishable from unknown), `amtrak_staffed` (`staffed`; GTFS has no standard field for it) and
`amtrak_wheelchair_available` (`wheelChairAvailable`: a wheelchair to lend, not step-free access;
PJC is accessible with none to lend). They sit on the stop and its `{stop}:station` parent; the
platform stops leave them empty. Consumers that do not know the columns ignore them.

**Sources.** Both come from the [browser worker](browser-worker/README.md), because `www.amtrak.com`
blocks plain HTTP. The worker fetches Amtrak's station directory
(`https://www.amtrak.com/services/data.stations.json`) in its browser page, and records each
station that appears in the status documents it already reads for tracks. The service reads both
from the worker's `GET /stations.json`. The directory has no board or announcement names, so those
accumulate as trains are seen.

**Cadence.** Names change at most once per `AMTRAK_STOP_NAMES_REFRESH_SECS` (default `1209600`, 14
days; unless refreshed manually with `refresh-station-names`), so the static version does not churn. The worker retries a failed directory fetch hourly. The
first renaming comes 24 hours (`86400` s) after the directory's first successful fetch. A failed or
empty read keeps the names already applied, and an empty set is never applied.

**How often.** `AMTRAK_STOP_NAMES_REFRESH_SECS` is the one setting: it sets how often the service
renames stops and how often the worker refetches Amtrak's station directory, because the service
passes it to the worker it starts as `STATIONS_REFRESH_SECS`. For example,
`AMTRAK_STOP_NAMES_REFRESH_SECS=604800` renames and refetches weekly. Setting
`STATIONS_REFRESH_SECS` yourself overrides only the worker's refetch (the service's own value is
left alone), which matters when the worker runs apart from the service.

**Refresh now.** To rename stops from Amtrak's current station names without waiting for the
schedule, run

```bash
docker compose exec amtrak-gtfs-rt amtrak-gtfs-rt-service refresh-station-names
```

(`amtrak-gtfs-rt` is the Compose service name; with plain `docker exec`, use the container name.)
The command writes the request time to `{AMTRAK_OUTPUT_DIR}/tracks/station-names-refresh-requested`
on the data volume, prints that a refresh was requested, and exits `0`. It starts no service and
needs no network. With station names off (`AMTRAK_STOP_NAMES`, `AMTRAK_TRACKS` or
`AMTRAK_TRACKS_AMTRAK`), when `AMTRAK_TRACKS_AMTRAK_URL` does not end in `/tracks.json` (no worker
would act on the request), or when the file cannot be written, it prints the reason to stderr, writes
nothing and exits `2`. The worker then refetches the directory on its next poll cycle, ignoring its
interval and the hourly failure backoff, and acts on each request once. The service checks every
minute and renames as soon as the worker's directory was fetched at or after the request, or ten minutes
after the request even if it is not, skipping the 14-day and first-24-hour waits. The guards still
apply: an empty set is never applied, and an empty directory never replaces applied names. In
practice, fresh names are published within about two minutes. The service deletes the request file
once the renaming is applied. It retries every minute after a failed read, and gives up, deletes
the file and logs a warning one hour after the request. A manual renaming restarts the 14-day
clock.

**Board names persist.** Each renaming merges what the worker knows over the names already
applied: a new value wins, so a board name Amtrak changes is updated, but a field or station the
worker no longer has keeps its applied value. A worker whose station files were reset or set
aside therefore cannot roll board names back to "City, ST". An empty directory keeps the applied
directory.

**Configuration.** `AMTRAK_STOP_NAMES` (`on` by default) takes effect only when `AMTRAK_TRACKS` and
`AMTRAK_TRACKS_AMTRAK` are on. When it is off, `stops.txt` is unchanged and the version has no
`+names`. The service finds `/stations.json` by replacing a trailing `/tracks.json` in
`AMTRAK_TRACKS_AMTRAK_URL`; with any other URL, names are never applied (or, once applied, never renewed) and a warning is
logged.

**Files.** The worker keeps `{AMTRAK_OUTPUT_DIR}/tracks/stations-directory.json` and
`stations-seen.json`. The refresh command's request file,
`{AMTRAK_OUTPUT_DIR}/tracks/station-names-refresh-requested`, sits beside them. The service keeps
the names it applied in
`{AMTRAK_OUTPUT_DIR}/tracks/station-names-applied.json`, so a restart rebuilds the same names. Every
write is atomic, and a corrupt file is renamed to `*.invalid` and ignored.

## Station and train status CLI

`amtrak-status` answers station-departure and train-status questions from one coherent generation
of the local feed service, or straight from Amtrak. It renders times in each station's local zone,
shows delay against the schedule, prints `track N` where a platform is assigned, and always names
the generation it read. It is built only with the `status` feature, so it stays out of the
released service image:

```bash
cargo run --features status --bin amtrak-status -- station NYP --limit 10
cargo run --features status --bin amtrak-status -- train 167
cargo run --features status --bin amtrak-status -- train 167 --source amtrak
```

`--source local` (the default) reads `--base-url` (default `http://127.0.0.1:8080`). Exit codes:
`0` success, including a resolved "no such station or train" answer; `1` a feed fetch or decode
failure; `2` a usage error; `3` the service has no current generation.

## Resilience

- **Fallback chain.** Sources are tried in order; the first fresh, non-empty batch wins.
- **Last-good serving.** Source, conversion, validation, static, or publication failure leaves the
  current immutable generation unchanged and the scheduled poller retries later.
- **Atomic publication.** Static GTFS, three realtime feeds, and the manifest become visible only
  after durable generation-directory and current-marker commits. Readers see a complete old or
  complete new generation, never a mixture.
- **Version consistency.** A valid replacement static snapshot remains pending until realtime has
  been built, validated, and committed against it.
- **Freshness semantics.** Readiness becomes false at exactly 300 seconds of generation age while
  liveness remains independently available.

```mermaid
stateDiagram-v2
  [*] --> Active: bootstrap or recover from /data
  Active --> Pending: refresh stages a valid new static snapshot
  Pending --> Pending: a newer valid snapshot replaces it
  Pending --> Active: realtime built, validated, and committed against it
  Active --> Active: a rejected or unchanged refresh keeps the active snapshot
```

## Project layout

| Path | Responsibility |
|------|----------------|
| `src/main.rs` | Wiring: configuration, sources, static bootstrap, supervised tasks |
| `src/config.rs` | Environment-driven configuration |
| `src/sources/mod.rs` | `RtSource` trait and the `RtBatch` normalization model |
| `src/sources/amtrak.rs` | Amtrak source, wrapping the catenary crate |
| `src/sources/advisories.rs` | Optional Service Alerts & Notices scraper (`AMTRAK_ADVISORIES`) |
| `src/sources/tracks/` | Optional platform/track assignments (`AMTRAK_TRACKS`): Amtrak status documents, RailData client, Hartford board, precedence and retention, background refresher, stamper |
| `src/static_augment.rs` | Platform stops added to the published static feed when tracks are on |
| `src/static_repair.rs` | Drops stop times that name a stop missing from upstream `stops.txt` |
| `src/static_gtfs.rs` | Exact-byte static GTFS validation and pending/active lifecycle |
| `src/orchestrator.rs` | Source selection, coherent generation build/validation, and recoverable polling |
| `src/serve.rs` | Controlled immutable HTTP delivery and freshness health |
| `src/writer.rs` | Durable immutable generation persistence and recovery |
| `src/bin/amtrak_status.rs`, `src/bin/status/` | `amtrak-status` CLI (`--features status`) |
| `browser-worker/` | Python browser worker with one Chromium: Amtrak's train-status documents at `/tracks.json` and the notices pages at `/service-alerts-and-notices`, on `127.0.0.1:8081` |
| `scripts/` | Container smoke test, feed validation gate, release tooling |
| `docs/` | Design specs, implementation plans, and research notes |

## Testing

```bash
cargo test                          # unit + integration (offline)
cargo test --features status        # also the amtrak-status CLI
cargo test -- --include-ignored     # also runs live tests against Amtrak's endpoints

(cd browser-worker && python -m pytest tests -q)   # worker tests, no browser or network
```

Pull requests and pushes to `main` build and test all Rust targets and features with
`--locked`, including the status CLI. The offline suite checks source fallback, conversion,
Protobuf round-trips, atomic publication, and HTTP delivery without contacting Amtrak.

The **Validate feeds / Live Amtrak ingestion and Protobuf conversion** job separately runs the
two ignored core live tests daily, on relevant pushes to `main`, and on manual dispatch:

```bash
bash scripts/test-live-amtrak.sh
```

It fetches real Amtrak data using the checked-out service code, requires nonempty trip updates
and vehicle positions after conversion, and decodes all three products with matching static
versions, timestamps, and FULL_DATASET headers. Empty alerts are valid; no particular train
number is required. Each live test has a three-minute deadline. The runner checks that both
tests exist and saves logs in `validation-reports/live-amtrak/`, uploaded even after failure.
Upstream failures fail this live job; they do not affect the offline Rust job. This job runs
independently of the MobilityData validator job, so an expired validator baseline cannot prevent
the ingestion test from running. It does not replace the external compliance gate or container
smoke test.

The feeds are verified two ways in the suite: RT protobuf round-trips through the decoder, and a
live end-to-end test fetches real Amtrak data and asserts non-empty, statically-bound output.
CI also builds both standalone browser-worker images, in both browser bundles, natively on amd64
and arm64.

The [release gates](.github/workflows/release-gates.yml) workflow runs the release's per-platform
image checks on pull requests before a tag is pushed: it builds the linux/amd64 service image, runs
[`scripts/test-container.sh`](scripts/test-container.sh), and scans it with the pinned syft and
grype from [`scripts/install-release-scanners.sh`](scripts/install-release-scanners.sh) under the
release's policy: no Critical or High match that has a fix. The scratch image's zero-match policy
ended with the one image's Debian and Chromium base, which always carries unfixed matches; the
full Grype report stays a release asset. Because the smoke test fetches live Amtrak data, it runs only when a PR
touches the image inputs (`Dockerfile`, `.dockerignore`, `container/`, any file in `src/`,
`Cargo.toml`, `Cargo.lock`, or the smoke/scanner/policy scripts), which includes every release PR's
version bump. It also runs weekly and on demand, so a new advisory against the current image shows
up before release day. On failure the Grype report and smoke diagnostics are uploaded as an
artifact. arm64 is still checked only by the release itself.

## Validation gate

Spec compliance is enforced separately by
[MobilityData's gtfs-validator](https://github.com/MobilityData/gtfs-validator) and
[gtfs-realtime-validator](https://github.com/MobilityData/gtfs-realtime-validator), run against
feeds generated from live data:

```bash
./scripts/validate-feeds.sh
```

The script generates feeds (or reuses `out/`), fetches and pins both validators, validates each RT
feed type in its own directory, and prints every notice by severity. Reports land in
`validation-reports/`, which is ignored run output: nothing there is tracked, so a run never
changes a checked-in file. It needs Java 17 and Maven, and falls back to Docker automatically if they
aren't installed.

**How the gate decides.** It fails when a validator reports an ERROR code that is not listed in
[`validation/baseline.json`](validation/baseline.json). Occurrence *counts* are not gated — they
track how many trains are running and vary legitimately between runs, whereas a new error *code*
is a real regression.

The baseline currently records three known RT error codes (`E022` and `E025` for upstream
estimates that are not increasing or put departure before arrival, `E029` for vehicle positions far
from the trip shape), all inherited from upstream. Each entry is annotated with its cause; they are debt to burn down, not permanent
exemptions. Amtrak's static GTFS currently produces **zero** ERROR notices, so the static side is
gated at zero.

**Repaired stop references.** Before validation, the service drops any `stop_times.txt` row whose
`stop_id` is missing from `stops.txt` and logs a warning per stop
(`stop times name a stop missing from stops.txt; dropped`). Without this, one undefined stop makes
the GTFS parser reject Amtrak's whole schedule (`The id OSM is not known`), and the service keeps
serving the last accepted one. Amtrak's 20261018 feed is a known case: the Mardi Gras
Service calls at Ocean Springs (`OSM`) without defining it, so those four calls are dropped and the
rest of each trip is kept. A feed with no such rows is published unchanged.

> [!NOTE]
> CI runs this gate nightly, on pushes that touch the pipeline, and on demand — not on pull
> requests, since an Amtrak outage would otherwise block unrelated work.

## Consumer migration

> [!WARNING]
> The mutable `/trip-updates.pb`, `/vehicle-positions.pb`, `/alerts.pb`, `/static.zip`, and
> `/health` routes are removed from the generation API.

Controlled consumers must switch atomically to manifest-first discovery, accept
`application/x-protobuf` for realtime products, and treat `403`, `404`, and `503` distinctly:
unauthorized peer, unknown immutable generation or artifact, and no current or fresh generation
respectively. Rollback uses the preceding service binary and retained generation directory; it
never rewrites immutable artifacts.

**Vehicle identity (#100, #122, 0.9.0).** Every trip update and vehicle position whose id
holds a date and number now carries a `VehicleDescriptor`, from either source: `vehicle.id` is the
train's per-train-day id, the same string as its entity id (`20261119-172`), and `vehicle.label`
is the train number (`172`). Join a trip update to its vehicle position by `vehicle.id`. Generations built by the `transitdocs-asm`
fallback change in three ways:

- entity ids are `20261119-172`, as the Amtrak source's are, not `asm-172-20261119`;
- `vehicle.id` is that per-train-day id, not the bare train number;
- `vehicle.label` is the train number, not the route name (`Northeast Regional`).

A consumer that keyed on `asm-` entity ids, or showed `vehicle.label` as a route name, must
change: take the route from `trip.route_id` and the static `routes.txt`. A consumer that reads the
train number from the static `trip_short_name` (Trackside does) is not affected.

**Station names (#179, Unreleased).** Most `stop_name`s in `static.zip` change to Amtrak's
departure-board names, unique across the feed, and `stop_desc` and `tts_stop_name` are filled in.
`stop_id`s are unchanged, so a consumer that matches stops by name must re-match by `stop_id`. The
static version and `feed_info.txt`'s `feed_version` gain `+names.{digest}` after `+tracks.{digest}`.
`AMTRAK_STOP_NAMES=off` keeps Amtrak's names and drops the suffix. See
[Station names](#station-names).

## Changelog

See [CHANGELOG.md](CHANGELOG.md).

## License

**AGPL-3.0-only.** This service depends on the AGPL-3.0-licensed
[`catenarytransit/amtrak-gtfs-rt`](https://github.com/catenarytransit/amtrak-gtfs-rt) crate, which
does the core decryption and GTFS matching. Thanks to the Catenary project.
