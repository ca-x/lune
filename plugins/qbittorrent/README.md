# Lune qBittorrent adapter

`lune-qbittorrent` is an optional standalone executable licensed under AGPL-3.0-only. Build it with `cargo build --locked --release --manifest-path plugins/qbittorrent/Cargo.toml` and place the resulting executable alongside `lune`. The container includes the adapter's source in `/usr/share/lune/qbittorrent-source/`. [License](LICENSE) · [Adapter source](https://github.com/ca-x/lune/tree/main/plugins/qbittorrent)

The adapter uses `QBittorrentClient` from `qbittorrent_api` 0.7.1 by RogueOneEcho. The local copy adds `add_magnet` and a read-only authenticated Web API version probe. It lets reqwest set the login form content type, disables redirects and automatic retries, and bounds and validates acknowledgements from the daemon. `Cargo.lock` records the versions used for this build. [Corresponding library source](vendor/qbittorrent_api) · [Original 0.7.1 distribution](https://crates.io/crates/qbittorrent_api/0.7.1) · [Upstream repository](https://github.com/RogueOneEcho/qbittorrent_api)

Each invocation reads one JSON request on stdin. Both operations require `endpoint`, `username`, and `password`. `operation: "probe"` logs in and reads `app/webapiVersion`. `operation: "submit"` also requires `magnet` and posts the single URL to `torrents/add`. The adapter emits a JSON `status` on stdout. Exit code 0 and `connected` or `submitted` indicate success. `unconfirmed` means the daemon may already have accepted the magnet. Inspect the chosen daemon before sending it again.

## Local verification

```sh
cd plugins/qbittorrent
cargo test --locked
cargo build --locked
python3 tests/local.py
```

The Python check requires `qbittorrent-nox` and starts two fresh profiles on loopback. Each queue receives one independently generated trackerless fixture magnet. The script verifies their hashes and removes both profiles on exit. Pass `--nox /path/to/qbittorrent-nox` to select a binary. Pass `--serve` for a one-hour browser fixture with two empty queues. It prints the path to a private JSON file containing the endpoints, temporary credentials, and fixture magnets. Open `/downloads` in Lune as the owner to test the drafts and add the instances.

In a repository checkout, add `--lune /path/to/lune` to test the public Lune routes too. In `--serve` mode the private JSON also contains the `/downloads` page and its temporary owner login.
