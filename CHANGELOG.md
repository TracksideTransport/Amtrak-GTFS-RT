# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.13.0] - 2026-12-11

### Added

- **CIDR ranges in `AMTRAK_ALLOWED_PEER_IPS`.** An entry of the form `address/prefix`
  (`10.0.0.0/8`, `fd12:3456::/32`) admits every peer inside the range, beside exact addresses and
  `gateway`, so the feed can run on a private network where the caller's address changes on every
  deploy. A prefix of `0` is refused with an error naming the entry, a malformed range is refused
  the same way, and a range alone satisfies the rule that a non-loopback bind needs an allowlist.
  The startup banner lists the ranges. An IPv4-mapped IPv6 peer (`::ffff:a.b.c.d`) is now judged
  as its IPv4 address, for exact entries and for the loopback-only default too. Forwarded headers
  are still ignored (#201).

### Changed

- **`serde_json` 1.0.154 to 1.0.157**, which fixes RUSTSEC-2026-0649. The service does not use
  `RawValue`, so it was not affected; the update keeps the release dependency audit free of the new finding.

### Fixed

- **Runtime image picks up the current Debian security updates.** The release gates reuse a cached
  build, so the `apt-get upgrade` layer kept old `libc6`, `libdbus-1-3` and `util-linux` packages and
  failed the vulnerability gate even though the base digest was already the newest. The Dockerfile now
  has an `APT_REFRESH` build argument that invalidates that layer when its value changes.

## [0.12.1] - 2026-12-03

### Fixed

- **`static.zip` no longer puts Los Banos, CA in Manitoba.** Amtrak's official feed gives stop `LBO`
  coordinates in Canada (54.77395978, -101.84806319) and the Eastern timezone, and gives the
  California Thruway stops `WMD`, `SAA` and `OLD` the Eastern timezone too. The published
  `static.zip` now carries `America/Los_Angeles` for all four and, for `LBO`, coordinates at
  955 W Pacheco Blvd, Los Banos (37.0566, -120.8697; the OpenStreetMap geocode of the address
  schedule aggregators list, accurate to the block). Each correction applies only while Amtrak
  still publishes the known-wrong value, and logs a warning when it does. `official-static.zip`
  stays byte for byte; `platform-addon.zip` lists `stops.txt` as before. No id, parent or version
  changes.

## [0.12.0] - 2026-12-03

The static feed now carries Amtrak's station access flags.

### Upgrading from 0.11.1

- **`stops.txt` gains four columns** (`wheelchair_boarding`, `amtrak_station_accessible`,
  `amtrak_staffed`, `amtrak_wheelchair_available`), and the static version's `+names.{digest}`
  changes once, so the first station-names refresh after the upgrade rebuilds the static feed
  (run `amtrak-gtfs-rt-service refresh-station-names` to do it at once). Consumers that do not
  know a column ignore it. The flags come with the station names, so they need `AMTRAK_STOP_NAMES`
  on (the default).

### Added

- **`wheelchair_boarding` in `stops.txt`.** A station Amtrak flags `stationAccessible` gets
  `wheelchair_boarding=1` on its stop and on the generated `{stop}:station` parent (the platform
  stops inherit it); every other station stays empty (no information). The browser worker fetches
  Amtrak's `contentService.stationsinfo.json` with the station directory, and the flag follows the
  station names (`AMTRAK_STOP_NAMES`, refreshed with them). The column is added to `stops.txt` and
  the static version's `+names.{digest}` changes once, so the first refresh after upgrading
  rebuilds the static feed. Consumers that ignore the column are unaffected.
- **Raw access flags as custom `stops.txt` columns.** `amtrak_station_accessible`
  (`stationAccessible`), `amtrak_staffed` (`staffed`) and `amtrak_wheelchair_available`
  (`wheelChairAvailable`, a wheelchair to lend) are `1` or `0`, and empty when Amtrak has no value.
  GTFS has no standard field for a staffed station or a wheelchair on loan, and
  `amtrak_station_accessible` keeps a `0` that `wheelchair_boarding` leaves empty.

## [0.11.1] - 2026-12-03

The release image now publishes from the `TracksideTransport` organization. The feed is the same as
0.11.0, which was tagged but never published.

### Upgrading from 0.10.0

Everything in 0.11.0's upgrade notes below applies. One change is new:

- **The image moved.** Pull `ghcr.io/tracksidetransport/amtrak-gtfs-rt:0.11.1`, not
  `ghcr.io/sohampatwardhan/amtrak-gtfs-rt`. No new tags are published under the old name, and the
  `amtrak-gtfs-rt` Compose service's `image:` line already points at the new one.

### Changed

- **Release and image metadata use `ghcr.io/tracksidetransport/amtrak-gtfs-rt`** and the
  `TracksideTransport/Amtrak-GTFS-RT` repository: `release.yml`, `recover-release-provenance.yml`,
  `docker-compose.yml`, `docker-bake.hcl`, the image's OCI `source` and `documentation` labels, the
  release scripts and the docs. The `0.11.0` tag's release failed with `permission_denied` pushing to
  the old namespace, so `0.11.0` has no image and no GitHub Release.

## [0.11.0] - 2026-12-03

Station names from Amtrak's departure boards, and a sturdier release build.

### Upgrading from 0.10.0

No configuration changes are required. Pull the new image and recreate the container.

- **Most `stop_name`s change.** Match stops by `stop_id`, not by name (see Changed below).
- **New, optional: `refresh-station-names`.** Renames stops from Amtrak's current names now instead
  of at the next 14-day renaming.
- **New settings, both optional:** `AMTRAK_STOP_NAMES` (`on`) and `AMTRAK_STOP_NAMES_REFRESH_SECS`
  (`1209600`).

### Added

- **Station names in `stops.txt` (#179).** The service renames plain stops to the names on Amtrak's
  departure boards, unique across the feed, and fills `stop_desc` (station, facility, municipality)
  and `tts_stop_name` (Amtrak's announcement name). Names come from Amtrak's station directory and
  the station status documents, both read through the browser worker, and change at most every 14
  days. New settings: `AMTRAK_STOP_NAMES` (`on` by default; takes effect only with `AMTRAK_TRACKS`
  and `AMTRAK_TRACKS_AMTRAK` on) and `AMTRAK_STOP_NAMES_REFRESH_SECS` (`1209600`). The browser worker
  gains `GET /stations.json`, `STATIONS_REFRESH_SECS` (`1209600`), and station names in its logs and
  `worker.tracks.dump` output. Board names persist: each renaming merges new names over the applied
  ones, so a reset worker cannot erase them.
- **Refresh station names now.** `docker compose exec amtrak-gtfs-rt amtrak-gtfs-rt-service
  refresh-station-names` renames stops from Amtrak's current names within about two minutes instead
  of at the next 14-day renaming, and restarts that clock. `AMTRAK_STOP_NAMES_REFRESH_SECS` is now
  the single refresh setting: the service passes it to the worker it starts as
  `STATIONS_REFRESH_SECS`, which still overrides the worker's refetch when set.

### Changed

- **Most `stop_name`s change.** Consumers that match stops by name must re-match by `stop_id`; no
  `stop_id`, `parent_station`, platform id or `platform_code` changes. The static version and
  `feed_info.txt`'s `feed_version` gain `+names.{digest}` after `+tracks.{digest}`. Realtime feeds
  and `official-static.zip` are unchanged. `AMTRAK_STOP_NAMES=off` keeps Amtrak's names and drops the
  suffix.
- **Runtime base image refreshed** to the current `python:3.12-slim-bookworm` digest, which
  carries the Debian security updates (`libpam`, `libcups2`, `zlib1g`) that the release
  vulnerability gate requires.

## [0.10.0] - 2026-11-21

Fixed feed URLs for apps and routing backends, and the catenary crate's new trip matching.

### Upgrading from 0.9.0

No configuration changes. Pull the new image and recreate the container.

- **New, optional: `/v1/current/{artifact}`.** These are stable URLs for consumers configured once
  with fixed feed URLs. `feed-set.json` and the generation URLs are unchanged (#111).
- **New header: `X-Generation-Id`.** Every artifact response carries it, on the generation URLs
  too (#111).
- **Some trains change id or start date.** A train whose trip began on the previous GTFS service
  day now carries that day in `trip.start_date`, the entity id and `vehicle.id`. For example,
  `20261119-448`, not `20261120-448` (#171).
- **Some trains reappear.** Trains whose route id 0.9.0 got wrong (seen: 486, 63, 64) now carry
  the matched trip's route and are published again (#171).
- **Known regression: Amtrak Cascades trains from Vancouver BC are left out.** The catenary crate
  reads Amtrak's Mountain-time `VAC` times as Pacific, so these trains miss their trip by an hour
  (#171).
- **More log lines.** Per unmatched train, the catenary crate writes `Amtrak schedule match
  failed` to stderr and `Possible trips for this train` to stdout (#171).

### Added

- **Fixed feed URLs.** `/v1/current/{artifact}` serves each file (`static.zip`,
  `official-static.zip`, `platform-addon.zip`, `trip-updates.pb`, `vehicle-positions.pb`,
  `alerts.pb`) from the generation that is current when the request arrives, with the same
  `ETag`/`304` behaviour as the generation URLs and an `X-Generation-Id` header. It is for apps and
  routing backends configured with fixed URLs. Separate requests can straddle a new generation;
  `feed-set.json` still gives one consistent set (#111).
- **Generation URLs also carry `X-Generation-Id`.**

### Changed

- **The catenary crate is updated from 0.9.1 (`f3a83db`) to 0.10.1 (`dd6f9ef`)** (#171). It
  matches each Amtrak train to its static trip by scheduled origin departure and GTFS service day,
  and respects calendar removals. Compared with 0.9.1 on the same live data and static feed
  (2026-11-20, 137 trains):
  - **`start_date` and the entity id use the trip's GTFS service day.** A train that runs past
    midnight Eastern on a trip that began the day before (for example 448, Chicago to Boston,
    seen from Albany) now carries the earlier date: `20261119-448`, not `20261120-448`. The
    fallback source also dates a train by its trip's GTFS service day.
  - **`route_id` comes from the matched trip.** Trains 486 (Valley Flyer), 63 and 64 (Maple Leaf)
    were published with another route's id, and the feed dropped them for the mismatch. They are
    now published.
  - **More trains are matched.** 2 (Sunset Limited) now matches its trip. In that sample the
    published feed went from 127 to 130 trains.
  - **Known regression: Amtrak Cascades trains from Vancouver BC.** 0.10.1 reads Amtrak's `VAC`
    times as Pacific, but Amtrak reports them in Mountain time, which matches the static
    schedule. So the trains miss their trip by an hour and are left out (train 517 in the
    sample).
  - **Gold Runner trains are still left out.** 0.9.1 gave them trip ids such as `701` that are not
    in the static feed, and the feed dropped them. 0.10.1 gives them no trip id.
- **The catenary crate logs more per unmatched train.** It writes `Amtrak schedule match failed`
  diagnostics to stderr and `Possible trips for this train` lines to stdout. These lines come
  from the dependency, not this service.

## [0.9.0] - 2026-11-20

One vehicle identity for a train across both realtime sources, explicit schedule relationships,
and the fixes found while testing v0.8.0, including the browser worker's memory growth.

### Upgrading from 0.8.0

- **Every trip update and vehicle position carries `vehicle.id` and `vehicle.label`.**
  `vehicle.id` is the per-train-day id `{YYYYMMDD}-{train}`, the same string as the entity id
  (`20261119-172`), and `vehicle.label` is the train number (`172`). Join a trip update to its
  vehicle position by `vehicle.id` (#100).
- **The fallback's `asm-` entity ids are gone.** A generation built from `transitdocs-asm` uses the
  Amtrak source's ids (`20261119-172`, not `asm-172-20261119`), and its `vehicle.label` is the
  train number, not the route name (`Northeast Regional`). Take the route from `trip.route_id` and
  the static `routes.txt`; see "Consumer migration" in the README (#122).
- **`static.zip`'s `feed_info.feed_version` carries the `+tracks.{digest}` suffix,** so it matches
  the realtime headers. To compare with Amtrak's own version, strip the suffix or read
  `official-static.zip` (#108).
- **`schedule_relationship` is explicit.** Trip updates, stop time updates, vehicle positions, and
  alert trips carry `SCHEDULED` where they carried none. The meaning is unchanged: GTFS-Realtime
  already read an absent value as `SCHEDULED` (#101).
- **`BROWSER_MAX_AGE_SECS` defaults to `1800`, not `21600`.** If you set it, raise it toward the old
  value only with memory to spare: the renderer then grows larger than in 0.8.0 (#118).
- **An Amtrak answer with no trains falls back.** It now counts as empty, so `transitdocs-asm`
  takes over. When the fallback is also empty or off, no new generation is published: the last one
  keeps serving, and `/readyz` returns `503` once it is 300 s old. 0.8.0 published a generation
  with alerts and no trains instead (#110).
- **`fleet-trains.json` gains optional fields.** A stop can carry `"boarding": false`, and the list
  carries `track_stations`. The schema stays `amtrak-fleet-trains/v1`; a reader of the file must
  accept the new fields (#120).
- **On a Raspberry Pi, turn on the memory cgroup.** Pi kernels usually boot with
  `cgroup_disable=memory`, and Docker then ignores the Compose `mem_limit` without failing. Add
  `cgroup_enable=memory` to `/boot/firmware/cmdline.txt`, reboot, and recreate the container; see
  "Raspberry Pi" in the README (#139).

### Added

- **Trip updates and vehicle positions carry a vehicle id.** A train's trip update and its
  vehicle position now carry the same `VehicleDescriptor`: `vehicle.id` is the train's
  per-train-day id, the entity id it already had (`20261119-172`), and `vehicle.label` is the
  train number (`172`). Consumers can join a trip update to its vehicle position by `vehicle.id`,
  and the MobilityData validator no longer reports W002 (`vehicle_id not populated`) on every
  entity. The descriptor is set after the pinned `amtrak-gtfs-rt` crate encodes the feed, which
  sets none; an entity whose id does not hold a service date and train number gets none rather
  than an invented one. The offline fixture (`scripts/validate-feeds.sh --fixture`) now encodes its
  train as that crate does and fails on W002 (#100).
- **Every trip and stop time update says it is scheduled.** Trip updates, their stop time updates,
  vehicle positions, and the `trip` in an alert's informed entity now carry
  `schedule_relationship: SCHEDULED` where they carried none, from the Amtrak source and the
  TransitDocs ASM fallback alike. GTFS-Realtime already read an absent value as `SCHEDULED`, so
  the meaning is unchanged, but the best practices ask for it to be explicit, and the MobilityData
  validator no longer reports W009 (`schedule_relationship not populated`) on all three feeds.
  Values a source sets, such as `SKIPPED` on a canceled stop, are kept. An unset stop on a trip
  marked `UNSCHEDULED` becomes `UNSCHEDULED`, as the reference requires for every stop of such a
  trip. The offline fixture now carries a train-status alert informed by
  its trip, as the crate builds one, and fails on W009 (#101).
- **System requirements in the README.** CPU, memory, disk, OS, and network, with the memory
  figures measured on v0.8.0, and how to check and enable the Raspberry Pi memory cgroup so the
  Compose `mem_limit` applies (#136, #139).

### Changed

- **The status page is recycled every 30 minutes, between poll cycles.** `BROWSER_MAX_AGE_SECS`
  now defaults to `1800` instead of `21600`. Chromium's renderer for the status page grew from
  about 230 MiB to about 700 MiB over three hours of status fetches, which with the worker and
  driver put a 1.5 GiB container near its limit. The recycle now runs between cycles, never in the
  middle of one: the new page is loaded before the old one closes, and a reload that fails keeps
  the old page, fetches every train that cycle, and starts no relaunch backoff. With the fix below,
  the renderer settles higher than before over a long-lived page (about 355 MiB against 245 MiB
  after 8000 fetches in a local test), so this recycle is now what bounds it. Raising
  `BROWSER_MAX_AGE_SECS` toward the old `21600` gives a larger renderer than v0.8.0 did, so raise
  it only with memory to spare (#118).

### Fixed

- **A hot train with no status document gets fetched.** The track poller fetched up to 24 hot
  trains every cycle, soonest stop first, with no cooldown, so with more than 24 a train 8 to 13
  minutes out could go without one: train 172 had no document until about 6 minutes before
  Providence, and after a restart none again until Route 128 was about 6 minutes away. A train
  whose remaining stops are deboard-only (Route 128 and Back Bay toward Boston) or at stations
  that never show a track also stayed hot until its last stop, taking a slot every cycle. Hot
  trains with no document now go first; every train, hot or not, waits out `TRACK_COOLDOWN_SECS`
  after Amtrak answers for it (even with a 404 or an empty answer), oldest fetch first. A train is
  now hot only for a stop inside the hot window where riders can board and Amtrak has published a
  track: `fleet-trains.json` marks a stop with static `pickup_type` 1 `"boarding": false`, and
  lists the stations with a configured or observed platform as `track_stations`. A boarding stop
  inside the hot window at a station not yet listed (on a fresh install, everything but the seeded
  New York, Newark, and New Haven) still keeps the train checked between full polls, under the
  cooldown. Both fields are optional and the schema stays `amtrak-fleet-trains/v1`; a list without
  them counts every stop, as before. A browser failure mid-cycle no longer marks the trains it left
  unfetched as attempted: a hot one is retried as soon as the browser is back, and a ready one
  waits for the next full poll, up to 15 minutes, unless it is warm or hinted. The pick whose own
  status fetch failed (timed out or refused) does count as an attempt and waits out its cooldown,
  so one train's failing request cannot take the browser down after every relaunch. Each cycle
  also logs one INFO line naming every pick, whether it was hot or ready, and its outcome, for
  example `track poll picks: 172 hot stored, 86 hot rejected (http 404), 95 hot browser
  unavailable (Error), 66 ready skipped (browser unavailable)` (#120).
- **The browser worker no longer grows with every status fetch.** The status page routed every
  request, its own status fetches included, and Playwright keeps a request, a route, and a
  response object, in the worker and in its Node driver, for each routed request until the page
  closes. At up to 24 fetches a minute that grew the worker by about 40 MiB an hour and the driver
  with it, until the page was recycled six hours later. Status fetches are now left out of the
  route (they were never blocked), so a fetch leaves nothing behind. A status context that will not
  close now closes its browser rather than staying open beside a notices cycle, and stored status
  documents are pruned every cycle, not only when `/tracks.json` is read. This fixes the cause
  found for #118; confirmation that a built image stays under 1 GiB through 24 hours on defaults,
  notices peaks included, is still pending (#118).
- **The fallback names a train as the Amtrak source does.** A generation built from
  `transitdocs-asm` gave every vehicle its route name as `vehicle.label` (`Northeast Regional`),
  put the bare train number in `vehicle.id`, and used entity ids such as `asm-172-20261119`, so
  a train's identity changed whenever the source did. The fallback now uses the Amtrak source's
  scheme: entity id and `vehicle.id` `20261119-172` (service date and train number) and
  `vehicle.label` `172`, on the trip update as well as the vehicle position. The fallback's
  service date now follows the schedule, as the Amtrak source's does: a train that leaves the
  Central, Mountain or Pacific zone in the evening after midnight Eastern, such as 595 out of San
  Diego at 21:01 Pacific, runs on the next day's service. Before, it got the origin's local date,
  so its `start_date` was a day early and it was matched against the wrong day's calendar; a
  train whose local origin date matches no service day is now left out. Consumers that keyed
  on `asm-` entity ids or read `vehicle.label` as a route name must change; see "Consumer
  migration" in the README. Consumers that read the train number from `trip_short_name` are not
  affected (#122).
- **`AMTRAK_FILTER_CAPITAL_CORRIDOR` applies to the fallback.** The filter wrapped only the
  Amtrak source, so with it on, a generation built from `transitdocs-asm` still published Capitol
  Corridor (route `84`) trip updates and vehicle positions. The fallback is now filtered the same
  way.
- **Observed tracks reach `static.zip` while the service runs.** A static snapshot built
  from the configured platforms alone no longer counts as current once a track is observed, so the
  rebuild downloads `GTFS.zip` in full instead of accepting a `304`. Before, observed platforms were
  published only after a fresh start or a new upstream feed. A scheduled rebuild now logs
  `new track observed; static rebuild scheduled` (#112).
- **`static.zip`'s `feed_info.feed_version` matches the realtime headers.** It now carries the
  published static version, `{feed_version}+tracks.{digest}`, as the GTFS-Realtime reference
  requires. Before, it kept Amtrak's version, and two `static.zip` files with
  different platform stops shared one `feed_version`. `official-static.zip` is unchanged, and
  `platform-addon.zip` now lists `feed_info.txt` among its files. Consumers that read
  `feed_info.feed_version` to compare with Amtrak's own version should strip the `+tracks.` suffix
  or read `official-static.zip` (#108).
- **A stalled `GTFS.zip` download times out.** The download had no timeout, so a connection that
  stalled could hang startup or the daily refresh until the operating system gave up. It now
  allows 30 seconds to connect and 5 minutes in all, and a timeout is reported like any other
  download failure (#106).
- **A fatal startup error says what failed.** It is logged at `ERROR` through tracing with its
  stage (`configuration`, `static GTFS bootstrap`, `HTTP listener bind`, ...) and the full cause
  chain, for example `static GTFS download failed: error sending request: client error
  (Connect): tcp connect error: Connection refused`, in place of a bare
  `Error: StaticError("static fetch failed")`. A failed static download now names the timeout,
  DNS, connect, TLS, or HTTP status cause in scheduled refresh warnings too. URLs are never
  logged. The process exits with status 1, as before: the `exit=0` in the report is what
  `docker inspect` shows for a container that a restart policy has already started again (#106).
- **Train-status alerts have a `header_text`.** The per-train alerts in `alerts.pb` (ids such as
  `20261117-98`) had only `description_text`, although GTFS-Realtime requires a header. The header
  is now the description's leading label after the train number, such as `Train 98: Delay
  Notification`, with `Train 98 service alert` or `Service alert` as the fallback. An alert whose
  notices are all delay notifications gets `effect: SIGNIFICANT_DELAYS`; other alerts keep no
  effect. Alerts that already had a header are unchanged (#107).
- **Falling back to `transitdocs-asm` says why.** Each cycle in which the Amtrak source errors or
  returns nothing logs `WARN primary realtime source failed; falling back` with the source, the
  fallback, and the error (timeout, connect, HTTP status, decode), with URLs removed. A fallback
  that also fails, or a chain with no fallback, is warned too. When the Amtrak source succeeds
  again, one `INFO` line says it recovered; a healthy source logs nothing extra. The bare
  `ASM data successfully downloaded` line each cycle is a `println!` in the pinned
  `amtrak-gtfs-rt` crate and still appears (#110).
- **An Amtrak answer with no trains falls back.** An answer with no trip updates and no vehicle
  positions still counted as a batch when it carried alerts: the Amtrak crate adds its Pacific
  Surfliner advisories even when it returns no trains, and with notices on the cached station and
  passenger notices were added too. The chain did not fall back to `transitdocs-asm`, nothing was
  warned, and the generation published alerts and no trains. Such an answer now counts as empty,
  and notices are added only to a batch that has something in it, so the fallback takes over and
  publishes the notices. When the fallback is also empty or switched off, no new generation is
  published: the last one keeps serving, and `/readyz` returns `503` once it is 300 s old (#110).
- **Notices survive a fallback generation.** A generation built from `transitdocs-asm` published
  no station or passenger notices, so they vanished from `alerts.pb` for that cycle. The fallback
  now shares the Amtrak source's notices cache, so it publishes the same notices without another
  page fetch. Train-status alerts still come only from the Amtrak source (#110).
- **The feed set served right after a restart has `match_rate`.** Each generation now stores its
  match rate in `match-rate.txt` beside `manifest.txt`, and recovery reads it, so the manifest
  served from disk matches the live one. `manifest.txt` keeps its exact shape, so 0.8.0 can still
  recover these generations after a rollback, and a generation written by 0.8.0 still loads, with
  no `match_rate` (#116).
- **Generation ids count up by one.** The `-<sequence>` suffix advanced by 2 per published
  generation because the `current` marker's temp file name took a number from the same counter.
  The marker has its own counter now, so the suffix reads `-0`, `-1`, `-2`, and a failed publish
  does not use a number up. It still starts at 0 after a restart; the timestamp prefix keeps ids
  unique, and an id already on disk is skipped. Ids remain opaque: fetch `/v1/feed-set.json`
  rather than predicting them (#117).
- **A stalled notices request no longer holds up the feeds.** The service's request to the
  notices page had no timeout, and it runs while the generation is assembled, so a worker that
  accepted the connection and then stopped answering held up every feed. It now gives up after 5
  seconds to connect or 30 seconds in all, and the generation publishes with the last good notices
  (#109).
- **A cold start no longer logs a traceback.** Until the service writes its first train list
  (`{AMTRAK_OUTPUT_DIR}/tracks/fleet-trains.json`), the worker's track poll logs one INFO line,
  `waiting for the service's first train list`, and retries on the next tick. A train list that
  exists but cannot be read, is not JSON, or is not `amtrak-fleet-trains/v1` still logs at ERROR
  (#103).
- **A client that hangs up no longer prints a traceback.** The container healthcheck reads only
  the status line of the worker's `/healthz` and closes, so the worker's body write could fail
  with `ConnectionResetError` or `BrokenPipeError`, and `socketserver` printed the traceback to
  stderr. The worker now logs one line with the peer and path (no query string): DEBUG for
  `/healthz`, WARNING for any other path. Any other handler error is logged at ERROR, with its
  traceback, through the worker's logger. No feed data was lost: the service's track and notices
  requests read whole bodies (#109).
- **Browser failures in the worker's log name their cause.** The track poller logged
  `browser launch failed: Error` when the browser had launched and only the first load of the
  status page had failed. It now logs `first status page load failed:` or `browser launch failed:`
  followed by the error's type and the first line of its message, for example
  `Error: Page.goto: net::ERR_TUNNEL_CONNECTION_FAILED at https://www.amtrak.com/tickets/train-status.html`.
  A failed status fetch carries the same detail. The notices poller's
  `advisories markup not obtained this cycle` line now gives the reason: the navigation error, a
  gate that never appeared, or a page still changing at the timeout. A failed detail page also
  logs its reason. A notices cycle in which the browser itself fails (for example, it closed
  mid-cycle) logs one `WARNING`, `poll cycle failed (...)`, instead of a traceback whose Playwright
  message carried the browser's recent output, page URLs and query strings included; any other
  error still logs its traceback. Any URL in these lines keeps only its scheme, host, port, and
  path (#115).
- **Validation reports carry only their own run.** `validation-reports/` held two tracked
  records from August 2026, so every `scripts/validate-feeds.sh` run overwrote the tracked
  `release-evidence.json` and the `validation-reports` and `offline-validation-reports`
  artifacts paired fresh evidence with a stale "block" `release-decision.json`. The two records
  now live in `.security/release-gate/2026-08-14/`, `validation-reports/` is fully ignored, and
  `scripts/test-release-controls.sh` fails if a file under it is tracked (#102).

### Security

- **Playwright 1.65.2 with Node 26.13.1.** The Node.js runtime that Playwright 1.64.1 bundled,
  24.22.1, has fixable High advisories CVE-2026-123863, CVE-2026-123864, CVE-2026-123865,
  CVE-2026-123866, CVE-2026-123872, CVE-2026-123874, and CVE-2026-126051, so the image's
  vulnerability gate failed. 1.65.0 bundles Node 26.13.0, which is not the fixed release. The
  browser worker also gets the Chromium build that ships with Playwright 1.65.

## [0.8.0] - 2026-11-18

The first release of the one image: the service, its browser worker with one Chromium, and the
GTFS validator in `ghcr.io/sohampatwardhan/amtrak-gtfs-rt`, installable with Docker alone.

### Upgrading from 0.7.1

- **Drop the two sidecars.** Remove the `track-fetcher` and `advisory-fetcher` services and any
  `AMTRAK_TRACKS_AMTRAK_URL` or `AMTRAK_ADVISORIES_URL` that points at them. The worker inside the
  image replaces both. The Compose service keeps its name, `amtrak-gtfs-rt`, and its published
  port, `127.0.0.1:8090`.
- **Notices are on by default.** Set `AMTRAK_ADVISORIES=off` to keep them off (#70).
- **The fallback position source is on by default.** Set `AMTRAK_FALLBACK_ASM=off` to keep
  publishing nothing while the Amtrak source is down (#62).
- **The image binds `0.0.0.0:8080` and admits `gateway`.** The `-p` binding decides who can reach
  the feed. With `--network host`, set `AMTRAK_BIND_ADDR=127.0.0.1:8080` (and you may clear
  `AMTRAK_ALLOWED_PEER_IPS`) to keep the old loopback-only posture (#71).
- **Notices-only settings carry `NOTICES_`.** `NOTICES_POLL_INTERVAL_SECS`,
  `NOTICES_MAX_STALE_SECS`, `NOTICES_SOURCE_URL`, `NOTICES_SNAPSHOT_DIR`,
  `NOTICES_GATE_SELECTOR`, `NOTICES_DETAIL_TTL_SECS`, `NOTICES_DETAIL_MAX_STALE_SECS`,
  `NOTICES_RENDER_STABLE_MS`, and `NOTICES_RENDER_POLL_MS`, because `POLL_INTERVAL_SECS` and
  `MAX_STALE_SECS` belong to the track source. `SERVE_PATH` is gone (#73).
- **`AMTRAK_ROLE` is rejected.** Any value other than unset, empty, or `combined` refuses to
  start. This only affects a deployment of `main` between releases; the README's "Upgrading from
  the three-container layout" says what to change and how to delete the old `fleet/` and
  `contrib/` directories (#72).

### Added

- **Install with Docker alone.** Each GitHub Release attaches `docker-compose.yml`, which pulls
  and runs the release it names from an empty directory, with no checkout, toolchain, or registry
  login. The README opens with the three commands, and the Raspberry Pi steps no longer clone the
  repository. `docker run -p 127.0.0.1:8090:8080 -v amtrak-data:/data
  ghcr.io/sohampatwardhan/amtrak-gtfs-rt:0.8.0` serves the full feed with no other settings.
- **One image with every feed and helper.** The root `Dockerfile` builds the image from
  `docs/one-container.md` on `python:3.12-slim-bookworm` (digest-pinned): `tini` as PID 1, the
  static musl service, the browser worker with Playwright's `chromium-headless-shell`, and a
  `jlink`'d glibc Java 17 runtime (Temurin 17.0.21) with the same digest-checked validator JAR.
  It is no longer `scratch`, and it is about 1 GB uncompressed on linux/arm64. pip is removed from
  the image. `BROWSER_BUNDLE=full` adds full Chromium and Xvfb (#71).
- **The service supervises the browser worker.** It starts `python3 -m worker` on
  `127.0.0.1:8081` only when `AMTRAK_TRACKS_AMTRAK` or `AMTRAK_ADVISORIES` is on, restarts it with
  backoff (2 s doubling to 60 s), and exits non-zero after 5 exits in a row so the restart policy
  takes over; a run of 5 minutes resets the count. With both off, no Python or Chromium process
  runs. The worker runs in its own process group, which is killed after every exit. On `SIGTERM`
  the service stops the worker (`SIGTERM`, then `SIGKILL` after 5 s), then itself, and exits `0`
  inside Docker's 10-second grace period. `--healthcheck` also fails while the worker's listener
  is not answering. The worker does not inherit `NJT_RAILDATA_USERNAME` or
  `NJT_RAILDATA_PASSWORD` (#71, #52).
- **`gateway` in `AMTRAK_ALLOWED_PEER_IPS`.** The keyword resolves at startup to the IPv4 default
  gateway from `/proc/net/route`, which inside a container is where requests through a published
  port arrive. With no default route it admits nobody. A host binary is unchanged: a non-loopback
  bind with no allowlist still refuses to start (#71).
- **An on/off flag for every optional source.** `AMTRAK_TRACKS_AMTRAK` and
  `AMTRAK_TRACKS_HARTFORD` (both default on) turn Amtrak's own track documents and the Hartford
  board off without blanking a URL. `AMTRAK_ADVISORIES_URL` and `AMTRAK_TRACKS_AMTRAK_URL` default
  to the built-in worker and remain overrides; an explicitly empty URL still skips its source.
  `AMTRAK_ADVISORIES` and `AMTRAK_FILTER_CAPITAL_CORRIDOR` accept the same words as
  `AMTRAK_TRACKS` (`on`/`true`/`1`/`yes`, `off`/`false`/`0`/`no`), and any other value is a
  startup error instead of being read as off. The startup banner names each source, says why one
  is off, and shows the Capital Corridor filter; it never prints a source URL (#70).
- **A fallback position source.** `AMTRAK_FALLBACK_ASM` (default on) and
  `AMTRAK_FALLBACK_ASM_URL` add TransitDocs' ASM train map after the Amtrak source. It runs only
  when the Amtrak source errors or returns an empty batch, matches each train to a static trip by
  train number and service calendar, and publishes only trains whose trip and stop ids resolve,
  with delays in seconds and positions converted from mph. The manifest's `source` reads
  `transitdocs-asm` while it supplies a generation; its trips carry no track or gate stamps. Live
  check: 82 of 93 Amtrak trains resolved. The README credits TransitDocs and notes that no terms
  of use were found for the endpoint (#62).
- **The feed set reports a match rate.** `/v1/feed-set.json` adds `match_rate` (`trip_updates`
  and `vehicle_positions`, each `emitted` and `matched`). The same numbers are logged every cycle,
  and a warning fires when fewer than 80% of at least ten trip updates match, the earliest sign of
  a static and realtime mismatch. A generation recovered from disk has none until the next one is
  built, so the on-disk manifest format is unchanged and a rollback can still read it (#61).
- **Official static GTFS is served untouched.** `official-static.zip` is Amtrak's download.
  `platform-addon.zip` (`amtrak-platform-addon/v1`, plus a digest when it changes a file) holds the
  dangling-stop repair and platform stops. `static.zip` is still the combined feed.
  `feed-set.json` names all three and `platform_addon_version`.
- **Optional Caddy proxy.** `docker compose --profile proxy up` adds gzip, a per-IP rate limit,
  access logs, and TLS when `AMTRAK_PROXY_TLS` is set. It is off by default, builds from the
  repository's `proxy/` directory, and `amtrak-gtfs-rt` still serves `127.0.0.1:8090`.
- **Track schedule and station lead times.** Full track polls default to every 15 minutes
  (`AMTRAK_TRACKS_BASE_INTERVAL_SECS`), with hot checks between them. `AMTRAK_TRACKS_LEAD_TIME_FILE`
  loads an `amtrak-station-lead-time/v1` profile; `observed` stations marked `wider` use their
  suggested windows and other stations keep the global window. `python -m
  worker.tracks.coverage` writes that file (`tracks` queries named trains, `survey` walks the
  active fleet, `merge` folds snapshots).
- **Early track refreshes.** A `train` or `station` query on trip updates queues a debounced
  background refresh (one file per flush under `tracks/early-refresh/`) and still returns the
  cached protobuf; a `station` query refreshes the due trains that stop there.
  `AMTRAK_TRACKS_DEBOUNCE_SECS`, `AMTRAK_TRACKS_MIN_GAP_SECS`, and `AMTRAK_TRACKS_MAX_EARLY` are
  parsed with the rest of the configuration, so a non-numeric value is a startup error that names
  the variable; a blank value counts as unset (#72).
- **Pull requests run the validators on a deterministic fixture.** `scripts/validate-feeds.sh
  --fixture` validates a feed set that `cargo run --example validation_fixture` builds without
  any network, through the real generation builder. Both MobilityData validators must report zero
  ERROR notices. The `Offline GTFS and GTFS-RT validators` CI job runs it when feed-shaping paths
  change; it is not a required check yet. The live daily gate and `validation/baseline.json` are
  unchanged (#88).

### Changed

- **One browser worker with one Chromium replaces the track and advisory fetchers.**
  `browser-worker/` (`python -m worker`) runs Amtrak's train-status documents and the Service
  Alerts & Notices pages in one process, serves `/tracks.json`, `/service-alerts-and-notices`, and
  `/alert/...` from one listener on `127.0.0.1:8081`, and lends one Chromium to both: each source
  opens its own browser context, the track page keeps the browser resident, and with tracks off a
  notices cycle launches the browser and closes it afterward. It reads the service's own flags.
  The one-shot tools are `python -m worker.tracks.dump` and `python -m worker.tracks.coverage`
  (#73).
- **One `getTrainsData` poll feeds every product.** The service writes
  `{AMTRAK_OUTPUT_DIR}/tracks/fleet-trains.json` (`amtrak-fleet-trains/v1`) after each published
  generation and passes it to the worker as `AMTRAK_FLEET_TRAINS_FILE`, so the worker never polls
  the map. A track cycle with no train list yet retries on the next `POLL_INTERVAL_SECS` tick, so
  tracks arrive about two minutes after a cold start instead of fifteen. A test pins one upstream
  poll per generation cycle (#71, #55).
- **One track scheduler per concern.** The worker's poller is the only implementation of the base
  and hot schedule and the lead-time profile; the service is the only implementation of request
  debouncing, the minimum gap, and the 24-per-flush cap. With a lead-time profile, a train is hot
  when any upcoming stop is inside its own station's hot window, and a train named by an
  early-refresh hint skips the worker's 90-second cooldown. A lead-time file that is missing,
  unreadable, or has the wrong schema logs a warning. `AMTRAK_TRACKS_BASE_INTERVAL_SECS` is now
  checked by the worker alone (#66).
- **One hardened Compose service.** `docker-compose.yml` runs `amtrak-gtfs-rt` from the released
  image on `127.0.0.1:8090` with a read-only root filesystem, tmpfs `/tmp` and `/home/amtrak`, all
  capabilities dropped, `no-new-privileges`, a 1.5 GB memory limit, a 512-process limit, and a
  64 MB `/dev/shm` (#71).
- **The daily `GTFS.zip` refresh is conditional.** Later refreshes send `If-None-Match` and
  `If-Modified-Since`, and a `304` keeps the current snapshot without downloading or validating
  again. A restart's first refresh, and a rebuild for new platform tables, always download (#60).
- **Artifacts are hashed once and served without a copy; conditional requests follow RFC 9110.**
  Warm reads and `304` revalidations of the roughly 19 MB `static.zip` no longer re-hash and
  re-copy it on every request. `If-Modified-Since` is ignored when `If-None-Match` is present;
  `*` and weak tags match. ETag values, headers, and URLs are unchanged (#56).
- **`scripts/validate-feeds.sh` also validates `official-static.zip`** on its own, with its own
  report directory and a zero-ERROR gate, so a notice can be pinned on Amtrak's data or on the
  repair and platform stops (#55). Its network steps retry Maven Central's HTTP 429 with backoff
  (`VALIDATION_NETWORK_ATTEMPTS`, `VALIDATION_NETWORK_BASE_DELAY`), and its caches hash only the
  validator pins (#89).
- **The validator's JSON report is the static gate.** OGNL 3.4.13 removes `DefaultMemberAccess`,
  so Thymeleaf's HTML export exits non-zero after `report.json` is written. A report with no
  `ERROR` notices is accepted.
- **The image's vulnerability gate is "no fixable Critical or High".** The Debian, Python, and
  Chromium base always carries Grype matches with no fix (479 on linux/arm64 at this change,
  including 4 Critical that Debian marks won't-fix), so the `scratch` image's zero-match policy
  cannot hold. The full Grype report remains a release asset (#71).
- **License notices are checked package by package.** `/licenses/README` indexes the notices for
  everything in the image: the validator, Playwright's Chromium and ffmpeg downloads, the Java
  runtime, every Debian package, CPython and every Python package, and the Node.js bundled with
  Playwright, plus the offer of source for the AGPL service. `scripts/verify-release-image.sh`
  checks them on both architectures in every pull request. `THIRD_PARTY_LICENSES.html` is
  regenerated against the current `Cargo.lock`, and the release metadata check compares it with
  a fresh `cargo about` run (#74).
- **CI builds the one image on both architectures.** The required `One image (amd64)` and
  `One image (arm64)` checks build both browser bundles natively and run
  `scripts/test-image-offline.sh`. Heavy CI jobs skip their steps when a pull request changes only
  documentation (#72, #96).
- **gtfs-mcp and Trackside are the named consumers.** Public URLs, content types, manifest
  fields, and protobuf header meanings stay; new names are additions. A contract test pins the URL
  list and the artifact cache headers.
- **Docs match the one-container layout.** The README's container, Compose, Raspberry Pi,
  advisories, and track-source passages describe the one image, and its configuration table lists
  every new variable (#57).

### Deprecated

- **`amtrak-gtfs-rt-track-fetcher` and `amtrak-gtfs-rt-advisory-fetcher`** (last published at
  v0.7.1) get no new versions. Unlinking and deleting them waits for the owner's confirmation
  after this release (#74).

### Removed

- **The three-container roles that `main` briefly ran.** `src/roles.rs`, `src/cohort.rs`, the
  fleet and contribution snapshots on the shared volume, `trip-updates.Dockerfile`,
  `alerts.Dockerfile`, and their bake targets are gone, which retires #49, #51, and #54; new
  platforms are staged by an in-process notifier after a 30-second debounce, at most once per 10
  minutes (#72).
- **The fetcher images.** The release no longer builds, scans, attests, or publishes them, and
  `image-release.txt` lists only the one image. `browser-worker/Dockerfile`,
  `scripts/test-fetcher-image.sh`, `track-fetcher/`, `advisory-fetcher/`, and the fetcher bake
  targets are removed (#73, #74).

### Security

- **Patched Rust crates.** The lockfile moves h2 to 0.4.16, rustls to 0.23.46, rustls-webpki to
  0.103.16, tokio to 1.53.3, webpki-root-certs to 1.0.10, `rustix` to 1.1.6 (RUSTSEC-2026-0486),
  and `quinn-proto` to 0.11.19 and `quinn-udp` to 0.5.16 (RUSTSEC-2026-0338, -0523, -0524, and
  -0538). The 2026-11 Cargo risk acceptance is approved and replaces the v0.2.0 record (#58).
- **Playwright 1.64.1 with Node 24.22.1.** 1.64.0 bundled Node 24.21.0, which has fixable High
  advisories CVE-2026-105482, CVE-2026-105483, CVE-2026-106069, and CVE-2026-111497.
- **The validator JAR forces Guava 33.7.2 and OGNL 3.4.13**, the fixed releases for
  GHSA-xxph-c9ww-hj94 and GHSA-crwc-vw2r-qr6m. The Java runtime moves to Temurin 17.0.21, which
  fixes CVE-2026-41254 and CVE-2026-47063 (#71).

## [0.7.1] - 2026-10-21

### Fixed

- **Publishing a new image retries the manifest read.** Tagging a GHCR package that did
  not exist yet can make the next `imagetools inspect` exit 255 with no message. The
  publish job retries that read. A rerun verifies a version tag whose platform digests
  already match, and still refuses a tag that points at something else.
- **The track sidecar can read Amtrak's train list again.** `maps.amtrak.com`'s
  `getTrainsData` now answers `Accept: application/json` with HTTP 406 and serves the
  ciphertext as `text/plain`. The poll asks for `*/*`, which that endpoint accepts. The
  Rust service does not send this header: positions still come from the `amtrak-gtfs-rt`
  crate's default client. `/healthz` stays up through one failed poll and returns 503
  after three in a row, so a loop that keeps running while every poll fails is restarted.

## [0.7.0] - 2026-10-20

### Added

- **Amtrak's boarding gates in GTFS-Realtime.** Where Amtrak posts a gate beside the track
  (Washington's `24` with gate `H`, for example), the stop time's `assigned_stop_id` names a
  platform stop for that track and gate, `WAS:track:24:gate:H`, whose `platform_code` is
  `24 (Gate H)`. GTFS-Realtime has no gate field, so the gate travels in the platform stop that
  consumers already resolve for the track. Gated platforms are observed and added to the static
  feed like new tracks, and `AMTRAK_TRACKS_PLATFORMS` accepts `track@gate` (`WAS=24@H`).
- **One-shot Amtrak track dump.** `python -m fetcher.dump 66 2150 --date 2026-10-19`, run from
  `track-fetcher/` or inside its image, prints every track Amtrak has posted for those trains:
  station, arrival or departure, track, gate, scheduled time, and when Amtrak posted it. It loads
  amtrak.com once in headless Chromium, like the sidecar, then makes one paced status request per
  train-day, capped at 40 by default.
- **The service prints where its feed is.** Once listening it prints the feed-set, generation,
  readiness, and liveness URLs, who may read them, and whether advisories and each track source
  (Amtrak status, NJ Transit RailData, Hartford Line board) are on, then prints the
  vehicle-positions, trip-updates, alerts, and static URLs of the first generation it publishes.
  `AMTRAK_PUBLIC_URL` sets the base URL shown for a published port; Compose sets
  `http://127.0.0.1:8090`. `cargo run` now starts the service without `--bin`.

- **Releases publish the browser sidecars.** Tagged releases push
  `ghcr.io/sohampatwardhan/amtrak-gtfs-rt-track-fetcher` and
  `ghcr.io/sohampatwardhan/amtrak-gtfs-rt-advisory-fetcher` for `linux/amd64` and `linux/arm64`,
  with the service image's tags (version, minor, `latest`) and OCI labels, so a Raspberry Pi pulls
  all three. Each platform digest is built on a native runner, smoke-tested offline (Chromium
  renders a page under the Compose confinement, `/healthz` answers, `SIGTERM` stops it), scanned,
  and SBOM-attested before any tag is created. SIGTERM kills a Playwright navigation that would
  otherwise ignore cancellation, so `docker stop` returns during a poll. The sidecars fail a
  release on a fixable Critical or High Grype match; the service keeps its zero-match policy.
  `image-release.txt` records the sidecars' manifest and platform digests after the service's.

### Changed

- **Image gates run on pull requests.** A pull request that changes the service image, and the
  weekly rescan, runs the container smoke test and the zero-match Grype policy before a tag is
  pushed. Sidecar changes run the sidecar smoke test and the fixable Critical/High policy on
  both architectures.
- **Sidecar images clear fixable High advisories.** Playwright is pinned to 1.64.0, whose driver is
  Node 24.21.0 (1.61.0 shipped Node 24.17.0), and track-fetcher's `cryptography` is pinned to
  50.0.2. Both Dockerfiles `apt-get upgrade` before installing packages, so a release build contains
  Debian security updates. The sidecar gate still fails on any remaining fixable Critical or High
  Grype match.
- **Compose and bake name the released GHCR images.** The root `docker-compose.yml` runs
  `ghcr.io/sohampatwardhan/amtrak-gtfs-rt{,-track-fetcher,-advisory-fetcher}` at
  `${AMTRAK_IMAGE_TAG:-0.7.0}`, so `docker compose pull && docker compose up -d` needs no build.
  The `build:` sections stay; `AMTRAK_IMAGE_TAG=local docker compose up -d --build` builds from
  the checkout. Bake tags each target with the same name as well as `<name>:local`. The release
  metadata check requires both defaults to match the release version.
- **Tracks are on by default.** `AMTRAK_TRACKS` now defaults to on; set `off`, `false`, `0`, or
  `no` to publish Amtrak's feeds without platform stops. Any other value is a startup error
  instead of silently meaning off. This changes the published static feed for deployments that did
  not set it: covered stations gain a parent station and platform stops, and the static version
  gains a `+tracks.{digest}` suffix.
- **The Compose stack runs the track sidecar and reads Amtrak's tracks and gates.** `track-fetcher`
  is no longer behind the `tracks` profile, and `AMTRAK_TRACKS_AMTRAK_URL` points at it by default,
  so `docker compose up` publishes Amtrak's tracks, including at stations outside
  `AMTRAK_TRACKS_PLATFORMS`. `AMTRAK_TRACKS=off docker compose up -d --scale track-fetcher=0` runs
  without tracks or the sidecar's Chromium. Run outside Compose, the Amtrak URL is still empty by
  default, and the service warns at startup that Amtrak's own tracks are off.

## [0.6.2] - 2026-10-19

### Fixed

- **The container starts with the rebuilt validator.** The service checks the bundled GTFS
  validator against a list of approved SHA-256 digests, and that list still named the jar from
  before the jsoup 1.23.2 rebuild, so the `v0.6.1` image refused to start
  (`AMTRAK_GTFS_VALIDATOR_JAR must match an approved MobilityData 8.0.1 CLI SHA-256`). The
  approved repository-hardened digest is now the rebuilt jar's.

### Notes

- `v0.6.0` and `v0.6.1` never completed publication; their changes ship in this release.

## [0.6.1] - 2026-10-19

### Security

- **jsoup 1.23.2 in the bundled GTFS validator.** The release scan blocked `v0.6.0` on
  GHSA-65r4-943x-97jj (High): jsoup 1.23.1's XML parser could exhaust memory on deeply nested
  namespace declarations. The validator's dependency override now pins the fixed 1.23.2.

## [0.6.0] - 2026-10-19

### Added

- **RailData coverage for every station Amtrak and NJ Transit both serve.** The default poll is
  New York Penn, Newark Penn, Newark Airport, Metropark, New Brunswick, Princeton Junction,
  Trenton, and Philadelphia 30th Street (`NY`, `NP`, `NA`, `MP`, `NB`, `PJ`, `TR`, `PH` mapped to
  `NYP`, `NWK`, `EWR`, `MET`, `NBK`, `PJC`, `TRE`, `PHL`). A track from that board is published
  even when it is not in the seeded New York, Newark, and New Haven platform lists. All eight
  stations share one cached token.
- **Amtrak's own track numbers** (still default-off). Set `AMTRAK_TRACKS_AMTRAK_URL` to the
  `track-fetcher` sidecar and `AMTRAK_TRACKS=on`. The sidecar reads
  `GET /dotcom/travel-service/statuses/{train}?service-date={YYYY-MM-DD}` — the document the
  Amtrak app uses for `departure.track.number`, falling back to `arrival.track.number` — for
  trains with a stop inside a 30-minute lookahead and a 10-minute lookback. A train whose next
  stop is within about 12 minutes and still has no track is fetched every minute; the rest of
  that window rotates under a 90-second cooldown with at most 24 fetches a cycle, using one
  resident headless browser. A track stays published until the stop's latest time plus
  `AMTRAK_TRACKS_RETAIN_GRACE_SECS` (default 900), including when a later document omits it.
  Amtrak wins over NJ Transit and the Hartford board while its document is fresh; an older
  Amtrak track yields to a live board reading. An Amtrak track that is not already in
  `AMTRAK_TRACKS_PLATFORMS`, at a station in the static feed, is recorded in
  `observed-platforms.txt` (observed labels only, at most 1000) and becomes a platform stop on a
  static rebuild at most every 10 minutes; if the validator rejects it, static is rebuilt with
  the configured platforms alone. The sidecar backs off browser relaunches, times out each
  request, blocks hosts outside `amtrak.com`, serves `503` when every fetch fails, and fails
  `/healthz` when its poll loop stalls; in Compose it runs read-only with no capabilities and a
  768 MB memory limit. Unset the URL to leave this source off. `docker buildx bake` does not build
  the sidecar; CI builds it on amd64 and arm64.
- **Time- and count-bounded generation retention.** A superseded generation is deleted once it
  has been superseded for `AMTRAK_GENERATION_RETAIN_SECS` (default 600), measured from the newer
  generation's manifest mtime so the window holds across restarts. `AMTRAK_GENERATION_MAX`
  (default 20, current included) caps how many are kept on disk and in memory. The current feed
  set is never deleted.
- **Byte-capped generation retention.** `AMTRAK_GENERATION_BUDGET_BYTES` (default 256 MiB, `0` to
  disable) deletes the oldest immutable generations once unique on-disk bytes exceed the cap.
  The generation referenced by the current feed set is never deleted. Unchanged static GTFS is
  stored once under `blobs/<sha256>` and hard-linked from each `generations/<id>/static.zip`, so
  served URLs stay `/v1/generations/{id}/static.zip`.
- **Static validator cache.** `AMTRAK_VALIDATOR_CACHE` (default on) skips the Java GTFS validator
  when a ZIP's SHA-256 already has an accept or standards-reject result. Tool failures and
  timeouts are not cached.
- **Advisory render limits.** The fetcher re-renders the notices list on its existing 15-minute
  poll, stops each page once the HTML size is stable instead of waiting on page timers, and
  reuses detail pages for `DETAIL_TTL_SECS` (default 24 hours).
- **`amtrak-status` delay deltas.** Train and station output now annotate each predicted time
  with how it compares to the static schedule — `(on time)`, `(12 min late)`, `(3 min early)` —
  and the train-level `delay:` line uses the same label. The delay prefers the feed's own
  GTFS-Realtime `delay` when present and otherwise derives it as predicted time minus scheduled
  time, with the scheduled instant rebuilt in the stop's timezone and aligned to the service
  day nearest the prediction. Amtrak's feed publishes predicted times without `delay` values,
  so the derivation is what normally produces the number; previously the `delay:` line could
  only appear when a feed supplied `delay` explicitly, and per-stop times carried no delay
  information at all.

### Changed

- A static GTFS feed that does not parse now reports why, for example
  `static parse failed: The id OSM is not known` for a stop time that names a stop missing from
  `stops.txt`, instead of a bare `static parse failed`. A rejected daily static refresh logs the
  same reason. Parse errors come from in-memory bytes and never include a URL or credential.
- The README is reorganized: GitHub callouts for warnings and requirements, diagrams for the
  architecture, the manifest-first request flow, the Compose stack, platform stops, and the static
  snapshot lifecycle, a table of the stations where Amtrak's own status posted a track, and a
  section for the `amtrak-status` CLI.
- The container Java runtime's `jlink` set now includes `java.sql` (Gson loads `java.sql.Time`
  while parsing GTFS dates; without it the CLI does not produce a report) and strips debug
  symbols. `java.desktop` remains because notice introspection loads `java.beans`. The validator
  process is started with `-Djava.awt.headless=true`.
- The advisory-fetcher image installs Playwright's Debian 12 Chromium libraries and
  `chromium-headless-shell` directly, instead of `playwright install --with-deps`, which also
  pulled xvfb and the large font packs. Compose sizes `/dev/shm` at 64 MiB because the browser
  is launched with `--disable-dev-shm-usage`.

### Fixed

- **Amtrak's static schedule is accepted again when it names an undefined stop.** In Amtrak's current feed
  (20261018) the Mardi Gras Service calls at Ocean Springs (`OSM`), which `stops.txt` does not
  define, so every static refresh failed with `The id OSM is not known` and the service kept the
  last accepted schedule. With tracks on, this also meant no track was ever stamped. Stop times
  naming a stop that `stops.txt` lacks are now dropped before parsing and validation, with a
  warning naming the stop; the rest of each trip is kept.
- **RailData login errors no longer spend the daily token budget.** NJ Transit answers failed
  logins with HTTP 500 and a JSON `errorMessage` (for example `Missing user account.`); these were
  treated as transport errors, so the service requested a new token for every station and used all
  10 of the day's requests within a minute. Such answers are now classified as rejected credentials
  (or as NJ Transit's daily limit when the message says so), and any failed token request pauses
  NJ Transit requests for an hour.
- **Turning tracks on or off takes effect at startup.** A restart recovered the static feed saved
  by the previous run, so platform stops appeared (or disappeared) only at the next daily static
  refresh and every track was dropped until then. When the recovered static was built for a
  different track configuration, the first static refresh now runs immediately.
- **`BROWSER_MODE=xvfb-headful` works in both browser sidecars.** Neither image had full
  Chromium or Xvfb, and nothing started an X server, so the documented fallback failed at launch.
  Build with `--build-arg BROWSER_BUNDLE=full` (or `FETCHER_BROWSER_BUNDLE=full` for Compose and
  bake) to add both; the fetcher then starts Xvfb itself. The default image is unchanged, and
  selecting headful mode on it stops at startup with a message naming the build argument. CI
  builds both bundles of both images on amd64 and arm64.
- Startup no longer reads every generation on the volume into memory. It loads the current
  generation, prunes the rest by directory metadata, and then loads only the survivors. A volume
  with hundreds of generations left by an older release previously pushed the process past
  5 GB RSS within a minute of starting.

## [0.5.0] - 2026-09-28

### Added

- **Live platform and track assignments** (default-off). With `AMTRAK_TRACKS=on`, the published
  static feed gains a parent station and one platform stop per configured track (`{stop}:track:{label}`
  with `platform_code`) at each covered station, and trip updates point
  `stop_time_properties.assigned_stop_id` at the platform stop with `stop_sequence` set and
  `stop_id` omitted, as the GTFS-Realtime reference requires. Tracks come from NJ Transit's
  registered RailData API (New York Penn, Newark Penn, Newark Airport, Metropark, New Brunswick,
  Princeton Junction, Trenton) and the CTrail Hartford
  Line board (New Haven Union). Defaults cover New York Penn, Newark Penn, and New Haven Union;
  other tracks are added with `AMTRAK_TRACKS_PLATFORMS`. Boards refresh in the background,
  readings expire after five minutes, and the RailData token is cached so the service stays within
  NJ Transit's 10 token requests a day. The static version gains a `+tracks.{digest}` suffix while
  tracks are on.

## [0.4.0] - 2026-09-27

### Added

- **Advisory detail text in `alerts.pb`.** The advisory-fetcher now snapshots each
  advisory's detail page, and the service copies its paragraphs, effective date, and
  PSN into the alert's `description_text`. A missing detail page keeps the title-only
  description.
- **`amtrak-status` consumer** for station departures and train status, reading
  either the local feed set or Amtrak directly.
- **Root-level packaging.** `docker compose up -d --build` at the repository root
  builds and runs the scratch service and the advisory-fetcher together with
  advisories on, published on host loopback port 8090. `docker buildx bake` builds
  both images without starting them. Chromium stays out of the service image.

### Changed

- CI now also runs the advisory-fetcher's offline tests, the release-control
  fixtures, and a Compose/Bake config check, and release scan failures upload the
  reports that explain them.

### Notes

- `v0.3.0` never completed publication; its changes ship in this release.

## [0.3.0] - 2026-08-18

### Added

- **Service advisories as scoped GTFS-RT alerts** (default-off). When enabled, the
  service turns Amtrak's Service Alerts & Notices into alert entities: station
  advisories become stop-scoped (`stop_id`) and passenger advisories become
  route-scoped (`route_id`). It is fail-open — an unreachable source, unexpected
  markup, or an unmappable station never fails feed generation — and is configured
  through `AMTRAK_ADVISORIES` and `AMTRAK_ADVISORIES_URL`.
- **`advisory-fetcher` sidecar** (`advisory-fetcher/`): a standalone Python +
  Playwright container that runs a headless Chromium to defeat Amtrak's Akamai bot
  gate (which blocks plain requests) and serves the advisories HTML over HTTP for
  the service to consume. It is memory-efficient (launch-per-poll, a single browser
  per cycle with none resident between polls, subresource-blocking) and fail-open,
  and ships as its own image so the service keeps its scratch/musl,
  no-vulnerabilities posture. Verified end-to-end on a Raspberry Pi 5.

## [0.2.0] - 2026-08-14

### Added

- **Immutable feed generations** containing one static GTFS snapshot, separated
  TripUpdates, VehiclePositions, Alerts, and a manifest that identifies their
  shared generation and static version.
- **Manifest-first API** at `/v1/feed-set.json` with generation-pinned artifact
  URLs, plus independent `/livez` and freshness-aware `/readyz` health routes.
- **Durable recovery** through an atomically replaced current marker and validated
  generation scan, preserving the last-good feed set across process restarts and
  upstream outages.
- **Internal peer access policy** with loopback-only defaults, exact-IP allowlists,
  fail-closed transport-peer identity, and no trust in forwarding headers.
- **Feed validation gate** running content-pinned MobilityData `gtfs-validator`
  8.0.1 and a commit-pinned `gtfs-realtime-validator` against exactly one
  manifest-selected feed set. It independently decodes all three realtime feeds
  and rejects malformed, expired, or unapproved validator exceptions.
- **CI workflows**: `ci.yml` (build and offline tests on every push and pull
  request) and `validate-feeds.yml` (the validation gate, nightly plus on
  pipeline changes and on demand — kept off pull requests so an Amtrak outage
  cannot block unrelated work).
- **Spec-driven delivery record** under `.specs/amtrak-gtfs-rt-service`, including
  approved requirements, design, task execution evidence, and rollout decision.
- **Public multi-platform container release** for `linux/amd64` and `linux/arm64`
  through GitHub Container Registry, with immutable-digest installation support.
- **Release licensing evidence** containing the project AGPL text, third-party
  notices, per-platform SPDX SBOMs, vulnerability reports, and provenance.

### Changed

- Replaced the Debian/JRE container with a package-manager-free, non-root scratch
  runtime and a source-built MobilityData validator whose Gradle distribution,
  dependency graph, source archive, and final JAR are checksum-verified. The
  exact final image has a retained SPDX SBOM and zero-match Grype report.
- Replaced mutable top-level feed files with immutable generation routes.
- Split mixed upstream entities into type-correct GTFS-Realtime products, removed
  invalid FULL_DATASET deletions, normalized headers, and filtered unresolved
  static references.
- Static GTFS replacements now pass the same pinned standards validator at
  runtime before they can participate in a committed generation.
- Long-lived task supervision now cancels and drains sibling activities when the
  poller, static refresher, or HTTP server exits or fails.

### Known issues

- The complete Cargo audit retains nine inherited advisory warnings with no
  confirmed CISA KEV match. They are not treated as clean, although none blocks
  this container-only remediation.

### Planned

- `TransitDocsSource` / `RailRatSource` positional fallback implementations (the
  `RtSource` trait is already in place for them).
- ETag-conditional static refresh (currently a full re-download each cycle).

## [0.1.0] - 2026-07-29

First working release. Serves live Amtrak GTFS-Realtime feeds, verified end-to-end
against Amtrak's production endpoints (145 trip updates, 145 vehicle positions,
31 alerts in a live poll).

### Added

- **GTFS-Realtime feeds** served over HTTP: `/trip-updates.pb`,
  `/vehicle-positions.pb`, and `/alerts.pb` as `application/protobuf`.
- **Static GTFS** ingest from Amtrak's official
  `https://content.amtrak.com/content/gtfs/GTFS.zip`, re-served at `/static.zip`
  and refreshed on an interval (default daily).
- **`/health`** liveness endpoint.
- **`RtSource` trait** normalizing any provider's data into an `RtBatch`, so
  fallback sources can be added without touching the orchestrator. `AmtrakSource`
  is the sole v1 implementation, delegating decryption, per-station arrival
  parsing, trip matching, and multi-day date-offset handling to
  [`catenarytransit/amtrak-gtfs-rt`](https://github.com/catenarytransit/amtrak-gtfs-rt).
- **Source fallback chain**: sources are tried in order and the first fresh,
  non-empty batch wins; empty and failing sources are logged and skipped.
- **`feed_version` stamping**: every RT feed header carries the active static
  feed's version so consumers can confirm the two match.
- **Atomic writes**: the three `.pb` files are written to temp files and renamed
  as a group, so a failure partway through can never leave a mix of fresh and
  stale feeds — and consumers never read a partial file.
- **Last-good serving**: a poll cycle with no fresh data leaves the previous
  files untouched rather than serving empty or malformed feeds. A failed static
  refresh likewise keeps the last-good schedule.
- **Non-zero exit** when a long-lived task dies, so process supervisors using
  `Restart=on-failure` actually restart the service.
- **Configuration** via environment variables: `AMTRAK_STATIC_URL`,
  `AMTRAK_OUTPUT_DIR`, `AMTRAK_POLL_SECS`, `AMTRAK_STATIC_REFRESH_SECS`,
  `AMTRAK_FILTER_CAPITAL_CORRIDOR`, `AMTRAK_BIND_ADDR`.
- **Optional Capital Corridor filter** (route 84), which has a better dedicated
  feed via 511.org.
- 21 tests, including live integration tests against Amtrak's real endpoints
  (run with `cargo test -- --include-ignored`).

[Unreleased]: https://github.com/sohampatwardhan/Amtrak-GTFS-RT/compare/v0.8.0...HEAD
[0.8.0]: https://github.com/sohampatwardhan/Amtrak-GTFS-RT/compare/v0.7.1...v0.8.0
[0.7.1]: https://github.com/sohampatwardhan/Amtrak-GTFS-RT/releases/tag/v0.7.1
[0.7.0]: https://github.com/sohampatwardhan/Amtrak-GTFS-RT/compare/v0.6.2...v0.7.0
[0.6.2]: https://github.com/sohampatwardhan/Amtrak-GTFS-RT/compare/v0.6.1...v0.6.2
[0.6.1]: https://github.com/sohampatwardhan/Amtrak-GTFS-RT/compare/v0.6.0...v0.6.1
[0.6.0]: https://github.com/sohampatwardhan/Amtrak-GTFS-RT/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/sohampatwardhan/Amtrak-GTFS-RT/releases/tag/v0.5.0
[0.4.0]: https://github.com/sohampatwardhan/Amtrak-GTFS-RT/releases/tag/v0.4.0
[0.3.0]: https://github.com/sohampatwardhan/Amtrak-GTFS-RT/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/sohampatwardhan/Amtrak-GTFS-RT/releases/tag/v0.2.0
[0.1.0]: https://github.com/sohampatwardhan/Amtrak-GTFS-RT/releases/tag/v0.1.0
