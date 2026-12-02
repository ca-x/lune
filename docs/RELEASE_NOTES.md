# 月白 0.3.0 · LUNE 0.3.0

- 统一片库、发现和收藏的海报网格。豆瓣推荐与续播架隐藏横向滚动条，保留触屏滑动和键盘翻页。浏览影片可在分类弹窗内搜索分类。
- 播放器提供网页全屏和原生全屏。片名区域更紧凑，底部播放工具可自动隐藏。
- 观看历史默认按本地日期显示时间线，可切换成列表。两个视图都支持续播和删除记录。
- 站点管理新增封禁、解封、密码重置和删除用户入口。影视订阅支持多个地址，按片源标识和规范化地址去重。任何订阅读取失败时保留已保存的配置。
- 磁力播放器可附加 HTTPS Tracker 列表，默认使用 `https://cf.trackerslist.com/best.txt`。
- 懒猫版保留 OIDC，用户点击「使用懒猫微服登录」后开始授权。

The library, discovery and favorites share a responsive poster grid. Douban and Continue Watching shelves support touch scrolling and keyboard navigation without a visible horizontal scrollbar. The video catalogue includes a searchable category picker. The player has separate web and native fullscreen controls and an optional auto-hide toolbar. Watch history offers a timeline and list, with resume and removal actions in both. Site administrators can maintain member accounts, and owners can merge multiple subscriptions with duplicate sources removed. The magnet player can add UDP trackers from an HTTPS list. LazyCat sign-in starts when the user selects **Continue with LazyCat**.

## 月白 0.2.0 · LUNE 0.2.0

- 片库按影片汇总来源，支持跨源续播、豆瓣分类和按账号启停插件。局域网片库支持 SMB、WebDAV 和挂载目录。
- 资源搜索可直接打开磁力播放器或投递到 qBittorrent。只有一个下载目标时直接提交，多个目标时先选实例。
- 支持加密备份到 WebDAV 或 S3 并从远端归档恢复。新增账户资料、OIDC 绑定和密码登录入口。

Movie results group available sources and preserve playback position when switching. Enable the NAS library for SMB, WebDAV and mounted folders. Resource search can open a magnet in the player or send it to an authorized qBittorrent instance. Site owners can schedule encrypted WebDAV or S3 backups and restore individual archives. Members can link an OIDC identity after signing in with a password.

### 目录缓存

懒猫包的 Apache Kvrocks 2.17.0 参数已通过单活复测。请为每个 SQL 主库运行一个活动 Lune 进程。若两个活动进程共用同一主库和 Kvrocks，在一个进程清理目录缓存后，另一个仍可能用本地内存中的旧片库、搜索和直播结果响应请求。测试中，重启该进程后，三类请求均按新代号回源。[数据契约](DATA.md#目录缓存的单活边界)

Run one active LUNE server per SQL database. Redis, Valkey and Apache Kvrocks are interchangeable cache backends. Each server keeps its own in-memory cache until expiry or restart. Download the matching Linux archive, verify it against `SHA256SUMS`, and keep `lune-qbittorrent` next to `lune` for remote downloads.
