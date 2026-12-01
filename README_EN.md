# LUNE

[简体中文](README.md)

Lune is a self-hosted video server for your own catalog sources, live TV subscriptions and Emby libraries. Sign in from a phone or desktop to save a title, choose an episode and resume playback. The Rust executable embeds the React application and stores accounts, configuration and viewing history in SQLite by default.

![Lune on desktop in English](docs/screenshots/desktop-en.webp)

<details open>
<summary>Mobile</summary>
<img src="docs/screenshots/mobile-en.webp" width="300" alt="Lune on a phone in English">
</details>

The screenshots show a local demo collection of photo essays made from [NASA archive imagery](https://images.nasa.gov/).

## Start with Docker

Run these commands from the project root. Set `PASSWORD` in `.env` and choose an owner `USERNAME`. If you serve Lune on a public domain, set `SITE_BASE` to the HTTPS origin visitors will use.

```sh
cp .env.example .env
${EDITOR:-vi} .env
docker compose up -d --build
```

Open `http://localhost:3000` and sign in with the owner credentials. Compose persists the database in the `lune-data` volume. Set `LUNE_PORT` to change the host port.

To use the published image, add `LUNE_IMAGE=ghcr.io/ca-x/lune:0.1.0` to `.env`, then run `docker compose pull` and `docker compose up -d --no-build`. Images are available for Linux amd64 and arm64.

The LazyCat MicroServer package, installation guide and release history are available in the [LazyCat packaging repository](https://github.com/lazycat-contrib/lune-lzcapp).

### Run the binary

Building from source requires stable Rust and Node.js 24. Cargo installs the locked web dependencies, builds the React application and embeds it in the executable. To run a release archive, extract it and start `./lune` with a `.env` in the working directory or the equivalent process environment.

```sh
cargo build --release --locked
./target/release/lune
```

## Add your first source

1. Open the account menu and choose **Administration → Configuration**.
2. Open **Import sources from a subscription**. Enter an HTTP(S) address serving JSON or Base58-encoded JSON and select **Fetch subscription**. You can also add an Apple CMS JSON endpoint or an M3U playlist under **Add a video or live TV source**.
3. Review the draft, select **Save configuration** and return to the library. Enable daily refresh to pick up subscription changes. Sources you add manually are retained.

Search displays each source as soon as it responds. Playback supports HLS, progressive video and browser-decodable FLV/MPEG-TS streams. You can retry a failed stream or look for the same title on another source. Live TV can display each channel's XMLTV schedule. When you switch sources, LUNE matches the episode and resumes at your position. If the episode lists differ and there is no clear match, you can pick an episode to play from the beginning. Returning to search restores the results, filters and scroll position.

In Appearance, choose Moonlight, Tide or Amber. Each palette supports light, dark and system appearance. The browser saves your preferences and synchronizes them across open tabs.

## Deployment settings

| Variable | Purpose |
| --- | --- |
| `USERNAME`, `PASSWORD` | Owner login. A nonempty password is required. Rotating the same owner's password at startup revokes their previous sessions. |
| `HOST`, `PORT` | The binary listens on `0.0.0.0:3000` by default. |
| `DATA_DIR` | Directory for `lune.sqlite3`. Defaults to `data` on the host and `/app/data` in the container. |
| `DATABASE_URL` | Optional PostgreSQL connection string, for example `postgresql://lune@db/lune`. Provision the database and role first. |
| `CONFIG_FILE` | Seed JSON read when the database has no configuration. Subsequent changes are saved through Administration. |
| `SITE_BASE` | Public HTTPS origin for secure sessions and external sign-in callbacks. |
| `NEXT_PUBLIC_SITE_NAME`, `ANNOUNCEMENT` | Initial site name and announcement. |
| `NEXT_PUBLIC_SEARCH_MAX_PAGE`, `NEXT_PUBLIC_FLUID_SEARCH` | Initial search page limit and progressive search preference. |

Preserve `Host` when reverse proxying. Forward WebSocket upgrades under `/api/watch-room/`, turn off response buffering on `/api/search/ws` and support media Range requests. Fly.io and Render templates are included. Configure credentials, a public origin and a persistent disk when deploying. Use a local filesystem for SQLite and one active application instance. Rooms, media signatures and portions of external sign-in use process memory.

## Backups and migration

Open **Backups**, enter a separate encryption password and save the downloaded snapshot on another disk. Restoring a snapshot replaces application data and revokes existing sessions. Restore to a separate instance first and verify accounts, favorites, recent playback and permissions before switching traffic. Lune reads its own encrypted backups and supported LunaTV `.dat` snapshots. Stop writes on the source before making the final export for a SQLite/PostgreSQL migration. Earlier backups can still contain subsequently deleted records.

## Development and builds

```sh
cargo test --locked
cargo build --release --locked
python3 scripts/smoke.py target/release/lune
python3 scripts/data-review.py target/release/lune
# Requires Python Playwright, Chromium and ffmpeg with libx264
python3 scripts/browser-smoke.py target/release/lune
```

For frontend development, run `cd web && npm ci && npm run dev` alongside Lune on port 3000. GitHub Actions checks formatting, Clippy, tests and desktop/mobile Chromium playback, builds Linux amd64 and arm64 binaries, and packages GHCR images. A `v*` tag triggers a GitHub release with SHA256 checksums.

See the [porting and acceptance notes](docs/PORTING.md) for integration settings and compatibility limits, and the [data consistency review](docs/DATA.md) for persistence, recovery and concurrency checks.
