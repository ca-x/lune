# LUNE

[简体中文](README.md)

LUNE is a self-hosted video server for your own catalog sources, live TV subscriptions and Emby libraries. Sign in from a phone or desktop to save a title, choose an episode and resume playback. The Rust executable embeds the React application and stores accounts, configuration and viewing history in SQLite by default.

![LUNE on desktop in English](docs/screenshots/desktop-en.webp)

<details open>
<summary>Mobile</summary>
<img src="docs/screenshots/mobile-en.webp" width="300" alt="LUNE on a phone in English">
</details>

The screenshots show a local demo collection of photo essays made from [NASA archive imagery](https://images.nasa.gov/).

## Editions and offline licensing

| Edition | Account capacity | Child accounts | Groups | Personal video subscriptions | Validity | Domain |
| --- | ---: | ---: | ---: | --- | --- | --- |
| Selfhost | 20 | 1 | 3 | — | Included, with no expiry | Set by the site owner |
| Professional | 200 | 5 | 6 | — | Set by the signed license | One exact hostname required |
| Ultimate | Unlimited | Unlimited | Unlimited | Owner can enable | Set by the signed license | One exact hostname or `*` for any domain |

Account capacity includes children, administrators and accounts created by external sign-in. The deployment owner has a separate account. Open the gear on the **Site license** card in **Administration → About** to manage the license.

| Action | What it does |
| --- | --- |
| Import | Choose a `.vk` file and confirm the import. LUNE verifies it offline, stores it at `$DATA_DIR/lune-license.vk` and applies it immediately. |
| Remove | Remove the file and return to Selfhost. Existing accounts and watch history stay in place. Adjust account counts first if they exceed the Selfhost limits. |
| Set an expiry reminder | Professional and Ultimate prompt the site owner when they expire. Set how many days ahead to show the reminder. The dialog can pause reminders until tomorrow or for a set number of days. |

Keep the license file separately when migrating an installation or restoring an encrypted data snapshot. Select the information icon next to Site license in About to see your current license and compare editions.

An exact-domain license also allows local addresses, `heiyu.space` and its subdomains. Set `SITE_BASE` to the primary site origin and preserve the original `Host` and visitor protocol in the reverse proxy. On an unlicensed hostname LUNE shows a domain notice and denies sign-in, existing sessions, media requests and playback synchronization. On expiry, existing accounts can continue on the permitted domains. New accounts are subject to Selfhost capacity until a renewed license is installed.

Selfhost is available for personal, non-commercial self-hosting. Request a commercial or paid license at [fnme@duck.com](mailto:fnme@duck.com). See the [software license terms](LICENSE) for v0.3.14 and later.

## Start with Docker

Run these commands from the project root. Set `PASSWORD` in `.env` and choose an owner `USERNAME`. If you serve LUNE on a public domain, set `SITE_BASE` to the HTTPS origin visitors will use.

```sh
cp .env.example .env
${EDITOR:-vi} .env
docker compose up -d --build
```

Open `http://localhost:3000` and sign in with the owner credentials. Compose persists the database in the `lune-data` volume. Set `LUNE_PORT` to change the host port.

To use the published image, add `LUNE_IMAGE=ghcr.io/ca-x/lune:0.3.2` to `.env`, then run `docker compose pull` and `docker compose up -d --no-build`. Images are available for Linux amd64 and arm64.

The LazyCat MicroServer package, installation guide and release history are available in the [LazyCat packaging repository](https://github.com/lazycat-contrib/lune-lzcapp).

### External sign-in and local accounts

All LazyCat deployment parameters are optional, so a fresh install skips the deployment wizard. A LazyCat administrator can open LUNE and verify their identity to set up the site. The owner can set a local password during setup or continue with LazyCat sign-in and set it later. LUNE displays a reminder until the owner sets one. To sign in locally, use `/login?method=local`. Upgraded sites keep the owner account and password from the database. The deployment parameters remain available for account recovery and OIDC settings.

Add Google OIDC, GitHub OAuth or a custom OIDC provider in **Administration → Login providers**. Copy the callback URL shown there into the provider's app configuration, then enter its client credentials. The sign-in page supports multiple enabled providers. Environment-managed LazyCat settings are read-only in this view. For a private CA, add its root certificate to the LUNE runtime trust store.

Sign in with a local password to link or unlink an identity in **Profile → Account settings → Linked sign-ins**. The site owner also needs `LUNE_OIDC_ALLOW_OWNER_BINDING` enabled and must confirm their current password. Subsequent sign-ups follow the site and provider registration policies. Use **Administration → Permissions** to manage groups and choose all or specific site sources for newly created OIDC accounts.

To recover a forgotten local password, set `USERNAME` to the account's current sign-in name and `PASSWORD` to a new password of at least 12 characters. Start once with `LUNE_RESET_PASSWORD=true`. Recovery revokes that account's sessions and preserves its role and suspension status. Clear the flag and remove the temporary deployment credential afterward.

### Run the binary

Building from source requires stable Rust and Node.js 24. Cargo installs the locked web dependencies, builds the React application and embeds it in the executable. To run a release archive, extract it and start `./lune` with a `.env` in the working directory or the equivalent process environment.

```sh
cargo build --release --locked
./target/release/lune
```

## Add your first source

1. Open the account menu and choose **Administration → Playback sources → Configuration**.
2. Open **Import sources from a subscription**. Enter an HTTP(S) address serving JSON or Base58-encoded JSON and select **Fetch subscription**. CupO-X feeds import Apple CMS JSON sites, live playlists and MacCMS cloud directories. After a title search, expand **Search cloud directories** and select a site. Baidu, Quark and UC shares open on the provider’s website and may require sign-in. You can also add an Apple CMS JSON endpoint or an M3U or TXT live playlist under **Add a video or live TV source**.
3. Review the draft, select **Save configuration** and return to the library. Enable daily refresh to pick up subscription changes. Sources you add manually are retained.

Search displays each source as soon as it responds. Playback supports HLS, progressive video and browser-decodable FLV/MPEG-TS streams. You can retry a failed stream or look for the same title on another source. When you switch sources, LUNE matches the episode and resumes at your position. If the episode lists differ and there is no clear match, you can pick an episode to play from the beginning. Returning to search restores the results, filters and scroll position.

Live TV can display each channel's XMLTV schedule. **Continue watching** takes you to the current broadcast of the last channel you started watching, including when you sign in from another device.

The sign-in page displays the bundled Earthrise photograph by default. In Appearance, choose Moonlight, Tide or Amber. Each palette supports light, dark and system appearance. The browser saves your preferences and synchronizes them across open tabs.

### Manage your plugins

Plugins can ship their own HTML pages. See [Plugin page development, deployment and rollback](docs/PLUGIN_PAGES.md) (Chinese) for the host API, per-account settings, `lune-plugin-pages.tar.gz` and signed private plugins.

In **Administration → Playback sources**, use **Configuration** to enable or disable video sources, Emby servers and IPTV subscriptions for your account, individually or in bulk. **Checks** contains source diagnostics. Members can open **Playback sources** from their account menu and choose among the sources they have permission to use.

Open **Plugins** from the account menu. Douban and Bangumi have separate data and image acceleration switches. Smart source selection is on by default. Enable **Local library** and **Magnet player** when you need them. Under **Appearance**, turn on **Bing daily wallpaper** to show today’s image in the sign-in artwork panel of the current browser.

### Manage child accounts

The site owner can turn on **Parental controls** in Plugins and open its settings to add child accounts. Set a display name, a password, a daily viewing limit, and blocked search terms. Children select their display name and enter their password. The sign-in page opens in kids mode when enabled, with **Grown-up sign-in** in the top right.

The separate Kids library provides title search, on-demand playback, personal favorites, and watch history. It filters sources marked 18+ and explicit adult categories. A child's account cannot use magnet search or manage plugins. The player shows today's remaining time and pauses the timer when playback stops. The allowance resets at midnight in the server's time zone. Turning off the plugin or resetting a child's password signs out the affected accounts.

With a compatible parental controls plugin, choose **Viewing time → When the daily limit is reached** for each child. **Show a rest screen** (the default) stops playback and keeps the child signed in. **Sign out** prevents the child from signing in again for the rest of the day.

### Browse the local library and choose home lists

Enable **Local library** in Plugins, then select **Local library** in the navigation. The site owner can test, save and scan an SMB share, WebDAV directory or server-mounted folder. Enter the SMB share and optional scan folder separately or paste a full address such as `smb://nas.example/media/Movies`. LUNE reads SMB directly using the Rust `smb` library. Use a NAS account with read access to the share. Anonymous WebDAV connections can omit credentials. For an existing mount, bind-mount it read-only and set `LUNE_NAS_ROOT` to its absolute path inside the container.

Filter the local library by type and decade. Use the folder toggle to explore storage and the settings button to manage connections. The poster view groups recognized shows into one card with an episode picker on the playback page. The file list shows individual files. With Douban enabled, `mediascrape` matches titles using filenames, season and episode markers, or the parent folder. The site owner can correct matches. The player's bottom bar offers audio selection when multiple tracks are available. The Docker and LazyCat images include the required tools. For a standalone binary, install `ffmpeg` and `ffprobe` to transcode alternate audio.

With Douban lists enabled, choose and reorder the movie, TV, animation and variety sections on the home page. Local playback remains available during a metadata service outage.

### Resource search, magnet playback and remote downloads

- Enable **Resource search** in Plugins, then open magnet search from the account menu. Choose individual engines in the plugin settings. Each user must confirm they are 18 or older before choosing adult engines. **Magnet player** loads torrent metadata before you choose a video. The server needs access to peers that have the file, and the browser must support its codecs.
- Enable **Dropbox** or **123 Cloud Drive** in Plugins and open its settings to add accounts. Each service supports multiple accounts. The home page shows services with verified connections and their available account counts. Open the service in Discover to choose an account, browse folders and play videos.
- Open **Remote downloads** to add qBittorrent Web UI instances. The owner can test each connection and share selected instances with members. Search discovers the download targets available to the signed-in account. With one target, Download submits the task immediately. With multiple targets, choose an instance before submitting. You can also paste a magnet directly on the downloads page.
- The Docker image and Linux release archives include `lune-qbittorrent`. For a source build, run `cargo build --release --locked --manifest-path plugins/qbittorrent/Cargo.toml --target-dir target` and keep the adapter beside `lune`. The adapter and its modified `qbittorrent_api` dependency are distributed under AGPL-3.0-only with their corresponding source in the release archive.

### Streaming strategies and segment caching

Choose **Automatic**, **Data saver**, or **Smooth playback** under **Player settings → Playback**. The choice is saved for the current account and browser. Automatic adjusts HLS buffering to playback speed, bitrate, and bandwidth. Data saver reads less ahead and skips active probes and parallel mirrors. Smooth playback increases the forward buffer within its budget. The browser manages buffering for native HLS and MP4.

With Smart Source enabled, **Switch source** can measure and sort available sources. It shows first-byte latency, effective throughput, and late segments from recent playback. Optional parallel preparation admits eligible candidates as the current choice slows down. Verified HLS mirrors require matching per-segment SHA-256 digests and can also be used under **Player settings → Video downloads**. [Mirror configuration](docs/PLAYBACK-ACCESS.md#已验证的-hls-镜像)

Site owners can set the verified segment fetch profile and enable danmu under **Administration → Site settings → Video playback**. The three profiles adjust concurrency to current demand and the memory budget. Balanced is the default. In a loopback test with eight cold 192 KiB segments, the median batch finished in 442 ms on Balanced and 203 ms on Higher concurrency. With 4 MiB segments, both opened four concurrent origin requests and completed in about 490 ms. Twelve readers of the same cold segment shared one origin request. [Benchmark conditions and results](README.md#播放策略和分段缓存)

Chromium decoded the first frame in 12 hls.js trials and 24 native HLS trials across three public subscription sources. The strategy comparison uses one cold run per cell and observes playback for 10 seconds after the first frame. [Public playback results](README.md#播放策略和分段缓存)

## Deployment settings

| Variable | Purpose |
| --- | --- |
| `USERNAME`, `PASSWORD` | Create the local owner on a fresh deployment. The username defaults to `admin`. Existing sites use the stored credentials. Recovery uses these two values to choose an existing account and its new password. |
| `LUNE_RESET_PASSWORD` | Defaults to `false`. Set to `true` to reset the password of the exact existing account and revoke its sessions. |
| `LUNE_OIDC_ALLOW_SETUP` | Defaults to `false`. Enable OIDC first-run setup on an empty site without local credentials. Set HTTPS `SITE_BASE`, `LUNE_OIDC_SETUP_PROVIDER`, and exactly one of `LUNE_OIDC_SETUP_SUBJECT` or `LUNE_OIDC_SETUP_GROUP`. |
| `LUNE_OIDC_ALLOW_OWNER_BINDING` | Defaults to `false`. Enables external identity linking and sign-in for the site owner. |
| `LUNE_OIDC_ISSUER`, `LUNE_OIDC_CLIENT_ID`, `LUNE_OIDC_CLIENT_SECRET` | Environment-managed provider with callback `/api/auth/oidc/callback/lazycat`. `LUNE_OIDC_AUTO_LOGIN=true` enables automatic redirect from the regular sign-in page. |
| `HOST`, `PORT` | The binary listens on `0.0.0.0:3000` by default. |
| `DATA_DIR` | Directory for `lune.sqlite3`. Defaults to `data` on the host and `/app/data` in the container. |
| `DATABASE_URL` | Optional PostgreSQL connection string, for example `postgresql://lune@db/lune`. Provision the database and role first. |
| `CONFIG_FILE` | Seed JSON read when the database has no configuration. Subsequent changes are saved through Administration. |
| `SITE_BASE` | Public HTTPS origin for secure sessions and external sign-in callbacks. |
| `NEXT_PUBLIC_SITE_NAME`, `ANNOUNCEMENT` | Initial site name and announcement. |
| `NEXT_PUBLIC_SEARCH_MAX_PAGE`, `NEXT_PUBLIC_FLUID_SEARCH` | Initial search page limit and progressive search preference. |

Preserve `Host` when reverse proxying. Forward WebSocket upgrades under `/api/watch-room/`, turn off response buffering on `/api/search/ws` and support media Range requests. Fly.io and Render templates are included. Configure credentials, a public origin and a persistent disk when deploying. Use a local filesystem for SQLite and one active application instance. Rooms, media signatures and portions of external sign-in use process memory.

### Enable the Redis cache

Choose one cache backend. Set `REDIS_URL` for an existing Redis or Valkey server, or `KVROCKS_URL` for Apache Kvrocks. All three use the same cache interface. Both `redis://` and certificate-verified `rediss://` are supported. `REDIS_URL` takes precedence. `REDIS_KEY_PREFIX` defaults to `lune`. To run the bundled Valkey service, set both `COMPOSE_PROFILES=cache` and `REDIS_URL=redis://cache:6379/0`, then run `docker compose up -d`. Compose keeps the cache port on its internal network.

The cache holds catalog and search results, live playlists and programme guides. The application uses its local memory cache and the upstream source during a Redis outage. Restarting against the same SQL database reuses unexpired Redis entries. The site administrator can inspect local usage and remote hits or clear one category. Accounts, sessions, favorites and watch history stay in SQL.

## Backups and migration

Open **Backups**, enter a separate encryption password and save the downloaded snapshot on another disk. Restoring a snapshot replaces application data and revokes existing sessions. Restore to a separate instance first and verify accounts, avatars, nicknames, favorites, recent playback and permissions before switching traffic. Restore preserves the destination owner’s current sign-in password. LUNE reads its own encrypted backups and supported LunaTV `.dat` snapshots. Stop writes on the source before making the final export for a SQLite/PostgreSQL migration. Earlier backups can still contain subsequently deleted records.

Owners can enable **Remote backup and restore** and add WebDAV or S3-compatible destinations in the backup page. Set an archive passphrase and a schedule for each destination. Test the connection, then run a backup immediately or enable the schedule. To restore, select a remote object and confirm its filename, time and size. Keep the archive passphrase and destination credentials separately so you can restore on a fresh instance.

## Development and builds

```sh
cargo test --locked
cargo build --release --locked
python3 scripts/smoke.py target/release/lune
python3 scripts/data-review.py target/release/lune
# Requires Python Playwright, Chromium and ffmpeg with libx264
python3 scripts/browser-smoke.py target/release/lune
```

For frontend development, run `cd web && npm ci && npm run dev` alongside LUNE on port 3000. GitHub Actions checks formatting, Clippy, tests and desktop/mobile Chromium playback, builds Linux amd64 and arm64 binaries, and packages GHCR images. A `v*` tag triggers a GitHub release with SHA256 checksums.

See the [porting and acceptance notes](docs/PORTING.md) for integration settings and compatibility limits, and the [data consistency review](docs/DATA.md) for persistence, recovery and concurrency checks.
