# 月白 0.2.0 · LUNE 0.2.0

- 片库按影片汇总来源，支持跨源续播、豆瓣分类和按账号启停插件。局域网片库支持 SMB、WebDAV 和挂载目录。
- 资源搜索可直接打开磁力播放器或投递到 qBittorrent。只有一个下载目标时直接提交，多个目标时先选实例。
- 支持加密备份到 WebDAV 或 S3 并从远端归档恢复。新增账户资料、OIDC 绑定和密码登录入口。

Movie results group available sources and preserve playback position when switching. Enable the NAS library for SMB, WebDAV and mounted folders. Resource search can open a magnet in the player or send it to an authorized qBittorrent instance. Site owners can schedule encrypted WebDAV or S3 backups and restore individual archives. Members can link an OIDC identity after signing in with a password.

## 目录缓存

懒猫包的 Apache Kvrocks 2.17.0 参数已通过单活复测。请为每个 SQL 主库运行一个活动 Lune 进程。若两个活动进程共用同一主库和 Kvrocks，在一个进程清理目录缓存后，另一个仍可能用本地内存中的旧片库、搜索和直播结果响应请求。测试中，重启该进程后，三类请求均按新代号回源。[数据契约](DATA.md#目录缓存的单活边界)

Run one active LUNE server per SQL database. Redis, Valkey and Apache Kvrocks are interchangeable cache backends. Each server keeps its own in-memory cache until expiry or restart. Download the matching Linux archive, verify it against `SHA256SUMS`, and keep `lune-qbittorrent` next to `lune` for remote downloads.
