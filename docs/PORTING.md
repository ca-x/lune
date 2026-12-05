# LunaTV 对照与部署边界

对照版本为 LunaTV Enhanced Edition `d37fb8fc`。Lune 保留影视聚合服务的使用流程，重新实现 Rust 服务端和 React 客户端。前端采用 Apache-2.0 的 Adobe React Aria Components、TanStack Query 和按需加载的 HLS.js、mpegts.js。[参考项目](https://github.com/SzeMeng76/LunaTV) · [React Aria Components](https://react-aria.adobe.com/)

| 流程 | Lune 行为 | 验收方式 |
| --- | --- | --- |
| 登录和注册 | 站长、管理员和普通账号，邀请码、分组、独立会话；支持 OIDC 和 Telegram | 本地账户、真实数据库；外部身份使用本地协议夹具 |
| 片库和搜索 | 苹果 CMS 列表、分类、繁简搜索、多源逐步返回、列表或网格、单源检索、页内年份筛选与排序、自定义栏目 | 正常、慢和坏源并行；浏览器键盘和手机触屏 |
| 播放 | 选集、换源、倍速、连续播放、收藏、断线进度补传、片头片尾、弹幕、离线导出 | 真实解码 MP4、HLS 和 FLV；检查当前时间和解码帧数；切源和刷新后核对集数、时间 |
| 直播 | M3U、TXT、TVBox 播放列表，按需查看 XMLTV，支持 gzip 和节目时区 | 对照原版解析器的频道元数据；夹具覆盖断线、重试和跨日节目 |
| 私有片库和设备 | Emby 目录、搜索、多音轨、Range；TVBox 使用专用设备凭证 | 模拟协议服务器和浏览器；尚未使用实体电视盒或生产 Emby 库验证 |
| NAS | 挂载目录、WebDAV 和原生 SMB 共享，按源扫描和检索，播放支持 Range，豆瓣资料可校正 | 真实 Samba 双共享、590 项分页、5 GiB 稀疏文件 Range 和 Chromium 解码，双库撤权与失败重扫 |
| 资源和下载 | 磁力播放独立页面；资源搜索发现当前账号可用的下载实例；支持多台 qBittorrent | 回环种子端、双实例 qBittorrent、两个账号和跨标签过时选择 |
| 远程备份 | 站长配置 WebDAV 或兼容 S3 的存储目标，计划加密备份并按对象恢复 | 两种协议都实测上传、还原和会话撤销 |
| 发现 | Bilibili、YouTube、Bangumi、豆瓣、TMDB、短剧、网盘、ACG 和 AI 推荐 | Bilibili 热门和搜索、豆瓣分类获取过真实结果；需密钥或区域可用性的服务使用本地夹具 |
| 观影房 | 内建 WebSocket 同步播放、聊天，WebRTC 语音和屏幕共享 | 三个独立 Chromium 会话，同步、重连、音视频数据。公网 NAT、TURN、真机麦克风和 Safari 仍需部署方验证 |
| 个人页 | 观看记录、续播、统计、剧集关注、上映提醒和站内通知 | 分账号存储，后台按当前片源访问权限读取；按业务键防止重复通知 |
| 运维 | 订阅、访问权限、源检测、缓存统计、加密快照和恢复 | 临时数据目录、正常权限矩阵、承担慢源的测试服务；详见数据审查 |

## 配置可选集成

下列键是部署配置的顶层字段。站长可在「站点管理 → 电视订阅」维护 TVBox，在「站点管理 → 发现服务」配置 AI，在「站点管理 → 播放源 → 列表」分配账号播放源并编辑成人标记。

`UserConfig.Users[].enabledApis` 和 `UserConfig.Tags[].enabledApis` 是 CMS 白名单。Emby 使用独立的 `enabledEmbySources`。普通直播仍可按个人喜好启停，站点停用和成人权限同时生效。个人插件设置按 `cms:<key>`、`emby:<id>` 和 `iptv:<key>` 区分。 [播放源权限与数据设计](PLAYBACK-ACCESS.md)

| 配置块 | 关键字段 |
| --- | --- |
| `HomePageConfig` | `showHotMovies`、`showHotTvShows`、`showNewAnime`、`showHotVariety` 依次控制热门电影、热门剧集、热门动漫、热门综艺，缺省全开。账号可在「片库 → 豆瓣推荐 → 选择分类」保存顺序、清空或恢复站点默认。动漫行使用豆瓣动漫榜，Bangumi 每日放送可在「发现」访问。 |
| `emby` | `sources` 数组，每项含 `id`、`name`、`url`、`api_key` 和 `user_id`。`url` 指向 Emby API 基址。 |
| `tvbox` | `enabled`、`public_url`、`device_token`。专用随机 token 使用字母、数字、`_`、`-`，长度 32 至 160 字符。可选 `username` 将设备绑定至一个有效 Lune 账号并应用其 CMS 权限与插件选择。未绑定的设备独立使用配置。`enabledApis` 和 `showAdultContent` 可进一步限定设备可访问的 CMS。 |
| `AIRecommendConfig` | `enabled`、`apiUrl`、`apiKey`、`model` 配置 Aimux 的 OpenAI 兼容调用。用户需在「插件」中启用 AI 观影推荐，才会在「发现」看到入口。 |
| `WatchRoomConfig` | 在账户的「插件」中启用「一起看」即可使用内置房间。`publicOrigin` 可填写公网源站。需要跨 NAT 语音和共享时配置 `iceServers` 的 TURN 地址和凭证。 |
| `OIDCProviders` | 数组项含 `id`、`name`、`enabled`、`issuer`、`clientId`、可选 `clientSecret` 和 `enableRegistration`。注册 `SITE_BASE/api/auth/oidc/callback/<id>`，提供商须支持 discovery、签名 ID Token 和 S256 PKCE。 |
| `TelegramAuthConfig` | `enabled`、`botToken`、`botUsername`、`autoRegister`、`webhookSecret`。注册 `SITE_BASE/api/telegram/webhook`，将同一个随机 secret 配入 Telegram 的 `secret_token`。 |
| `YouTubeConfig` | `enabled`、`apiKey`、`enableDemo: false` 和可选的 `enabledRegions`。 |
| `SiteConfig` | `TMDBApiKey`、`TMDBLanguage`、`EnableTMDBActorSearch`、`EnableTMDBReleases`。 |
| `NetDiskConfig` | `enabled`、`pansouUrl` 和可选的 `enabledCloudTypes`。 |
| `AIRecommendConfig` | `enabled`、`apiUrl`、`apiKey` 和 `model`。需要兼容 OpenAI 的服务。 |
| `DanmuApiConfig` | `enabled`、`useCustomApi`。自建服务另设 `customApiUrl` 和可选的 `customToken`，请求路径为 `地址/[token/]api/v2`。未启用自建时使用内置服务。「填入内置服务」标签把内置地址写入自定义配置，「测试连接」按草稿配置探测搜索与剧集接口。`timeout` 限定上游超时（1–30 秒，默认 15）。 |
| `DownloadConfig` | `enabled` 控制浏览器导出。直链视频保留原格式。有限时长的 HLS 支持 ZIP，符合条件的连续 MPEG-TS 分片也可导出 TS 或封装为 MP4。下载任务在同一标签页内可查看和取消。 |

## 磁力引擎与个人网盘

磁力引擎参考 Peach 的磁链查询链，网盘参考 BoxPlayer 的来源驱动。月白沿用自身的资源搜索与影库接口，并以 Rust 实现上游协议。[Peach 磁链查询链](https://github.com/peach-mitao/peach/blob/a3c8647e602f29612980eeb569b0372ab5b0d2d3/src/peach/magnet_chain.py) · [BoxPlayer 来源驱动](https://github.com/gaozhangmin/boxplayer/blob/3266b217f0e2d873b354ec673fc7016826364b62/tauri-app/src/features/sources/drivers.ts)

| 上游行为 | 月白接口 | 验证 |
| --- | --- | --- |
| manko.fun 查询和详情、JavDB 搜索及详情、Sukebei RSS | `/api/resource-search` 按账号选择引擎，合并磁链并按 info hash 去重 | `cargo test --locked resource_search::` 验证协议样本、空结果和部分失败。`scripts/resource-search-smoke.py` 验证年龄、选中引擎、设置版本与撤销中的请求。 |
| Dropbox OAuth 和文件 API | 使用用户的 Scoped access App key，并以 PKCE 授权读取。文件通过同源影库播放。 | `cargo test --locked cloud_drives::` 通过本地协议服务验证授权、目录、续页和 Range。 |
| 123 云盘开放平台 | 用户提供 Client ID 和 Client Secret。月白读取目录和签名下载地址。 | 同一套网盘测试验证多账号、失败凭据、目录探测、签名下载和 Range。 |

Peach 的 `SITE_SOURCES` 还包含只返回作品元数据的站点。磁力引擎只接入能提供磁链或种子信息的来源。上游未返回结果时，月白保留该引擎的空结果或错误状态。个人网盘只在连接能读取根目录时进入首页与「发现」。

## 豆瓣缓存

豆瓣和管理员配置的代理仍是数据来源。月白将已解析片单和已验证图片分别放进有容量上限的进程缓存。缓存可丢弃并从来源重建，重启后首次访问会回源。缓存键使用实际线路、完整目标 URL 和直连请求所用凭据的摘要。改动线路或凭据会生成新键。

片单最多缓存 16 MiB。成功结果新鲜 30 分钟，同一键同时只执行一次回源。上游超时、限流或临时故障时，旧结果最多使用到最近一次成功后的 24 小时，30 秒后允许再检查。账号权限和插件开关在查缓存前校验。经月白代理的海报最多缓存 64 MiB，有效期 24 小时，浏览器凭 ETag 重用其已有字节。浏览器直连或个人自定义图片线路时，缓存由对应服务控制。

## 用户体验复审

原版和新界面均以普通用户的实际入口检查。复审发现旧播放链接的集数下标与新链接不同、桌面播放器的进度条曾被挤出首屏、部分源切换会错误继承旧时间，片库缺少源内搜索与年份筛选，以及节目单加载失败时缺少就地重试入口。修复后用桌面和手机视口重新打开这些路径。

- `index=1&t=4` 的旧链接打开第二集第 4 秒。换源时读取目标剧集列表。同一集在备用源排序靠前时仍能按名称或集号匹配，保留时间与暂停状态。目标集号不明确时，原视频留在页面，用户选择剧集后从头播放。
- 搜索页分别说明搜索进度、片源故障和无匹配结果。一个片源超时，用户仍可打开其他片源已返回的影片，也可点击「重试」。所有片源正常返回且没有匹配时，页面提示缩短片名或更换关键词。从播放页返回搜索后，键盘焦点和滚动位置恢复到刚打开的影片。
- 1280×800 桌面视口，播放器底边从 877 像素调整到 764 像素。1024×650 下底边为 604 像素。换源面板支持键盘关闭并回到原按钮，320 像素宽的手机使用底部面板。
- 在 400 Kibit/s、250 ms 延迟的 Chromium 模拟条件下，本地夹具冷启动片库约 4.62 秒可操作。搜索首组结果约 0.86 秒出现。数值用于比较当前构建，公网片源延迟会影响实际体验。
- 提供的 Base58 订阅成功导入 28 个源。站长登录后在 Chrome 实际播放《流浪地球之大夏战狼》，所选源返回 52 集，播放器解码 69 帧并前进到 2.62 秒。部分其他来源返回无效分片或证书错误。

## 与参考版的差异

Lune 以常驻单实例、同源网页和 SQL 数据库为部署方式。Redis、Valkey 和 Apache Kvrocks 可通过 Redis 协议缓存可重建的目录数据。原版的 Upstash HTTP 存储、纯浏览器存储、Vercel Functions 和 EdgeOne 静态发布方式不能直接运行这个二进制。外部网关可以反代常驻的 Lune。

内建房间使用 Lune 的 WebSocket 协议。原有 Socket.IO 房间可由独立部署的旧版客户端访问。Bilibili 使用公开目录与官方播放器；参考版的扫码登录、私有 Cookie 管理不在此实现中。内建 AI 使用配置的推荐服务；Tavily 搜索模式、可信网段免登录、TVBox 自定义 JAR、视频转码及 DRM 播放均未移植。健康检查在 `/healthz`，管理页可查看 HTTP 状态、响应时间、传出字节和上游按域缓存命中；指标覆盖当前进程的滚动窗口。第三方服务可能限制跨域、区域访问、编解码或嵌入播放。

Rust 后端与原版客户端之间没有逐项 API 兼容承诺。原版加密备份有独立导入路径，升级前保留原文件。原项目的内容和许可证见其仓库；本项目代码许可证见根目录 `LICENSE`。

## 截图来源

两份 README 的桌面截图均为 1600×1080 像素，显示浅色片库。手机截图显示深色播放页，在 Chromium 的 390×844 CSS 像素触屏视口以两倍像素密度拍摄，导出尺寸为 780×1688。截图使用本地演示账号和 12 部用公开太空摄影制作的 H.264 短片。月面影像取自阿波罗 11 号的 `AS11-40-5903`，登录页使用阿波罗 8 号拍摄的地出照片。[NASA 月面影像](https://images.nasa.gov/details/as11-40-5903) · [NASA 地出影像](https://images.nasa.gov/details/as08-14-2383)
