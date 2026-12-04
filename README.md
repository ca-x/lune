# 月白

[English](README_EN.md)

月白是一个自托管影视聚合服务器。把自己的影视源、直播订阅和 Emby 片库接到同一个站点，家里的电脑和手机便可以用同一账号收藏、选集和续播。Rust 程序内嵌 React 网页，默认把账号、配置和观看记录保存在 SQLite。浏览器直接访问 Rust 服务。使用远程下载功能时，程序会调用发行包随附的 qBittorrent 适配器。

![月白中文版桌面界面](docs/screenshots/desktop-zh.webp)

<details open>
<summary>手机版</summary>
<img src="docs/screenshots/mobile-zh.webp" width="300" alt="月白中文版手机界面">
</details>

配图使用本地演示片库，海报和摄影短片取材自 [NASA 影像档案](https://images.nasa.gov/)。

## 版本与离线授权

| 版本 | 可创建账号 | 儿童账号 | 有效期 | 域名 |
| --- | ---: | ---: | --- | --- |
| Selfhost | 20 | 1 | 无期限，安装时默认启用 | 自行配置 |
| 专业版 | 200 | 5 | 由授权文件指定 | 必须签发一个具体域名 |
| 旗舰版 | 不限 | 不限 | 由授权文件指定 | 签发一个具体域名，或用 `*` 允许任意域名 |

账号上限包含儿童、管理员和外部登录创建的账号，部署站长不计入。站长可在「站点管理 → 关于 → 导入授权」选择签发的 `.vk` 文件。服务在本地验证并保存到 `$DATA_DIR/lune-license.vk`，立即生效。授权独立于加密数据快照，迁移部署时需另行保留该文件。关于页的资讯图标可查看版本差异。

绑定具体域名后，本地地址、`heiyu.space` 及其子域名也允许访问。请将 `SITE_BASE` 设为站点的主要源站，并让反向代理保留原始 `Host` 和访问协议。用未授权域名打开站点会看到域名提示，登录、已登录会话、媒体和播放同步请求都会被拒绝。付费授权到期后，已有账号可从允许的域名继续访问，新建账号按 Selfhost 的额度核对。更新授权可恢复对应名额。

Selfhost 供个人非商业自托管使用。申请商业或付费版授权，请发邮件至 [fnme@duck.com](mailto:fnme@duck.com)。v0.3.14 起采用新的[软件许可条款](LICENSE)。

## 启动

在项目根目录运行以下命令。打开 `.env`，设置 `PASSWORD` 为站长密码，按需修改 `USERNAME`。以域名提供服务时，将 `SITE_BASE` 设为浏览器使用的 HTTPS 源站地址。

```sh
cp .env.example .env
${EDITOR:-vi} .env
docker compose up -d --build
```

访问 `http://localhost:3000`，用 `.env` 中的站长账号登录。Compose 使用名为 `lune-data` 的持久卷。设置 `LUNE_PORT` 可以更改宿主机端口。

也可直接使用已构建镜像。在 `.env` 中加入 `LUNE_IMAGE=ghcr.io/ca-x/lune:0.3.2`，运行 `docker compose pull` 和 `docker compose up -d --no-build`。镜像支持 Linux amd64 和 arm64。

懒猫微服适配包、安装说明和版本记录见[月白懒猫适配仓库](https://github.com/lazycat-contrib/lune-lzcapp)。

### 懒猫登录与本地账号

懒猫适配包从平台注入 OIDC 发行者、客户端 ID 和密钥。在登录页选择「使用懒猫微服登录」后进入授权。首次安装并允许注册时，首位通过 OIDC 创建的用户获得管理员角色。后续用户按普通成员注册。已有站点保留原有角色。部署时设置的本地站长账号可从 `/login?method=local` 登录；主动退出后也会回到此页。

已有普通账号的用户可以先用密码登录，进入「个人资料 → 账号设置」绑定或解除外部身份。绑定时需到身份提供方完成授权。自行对接平台时，设置 `LUNE_OIDC_ISSUER`、`LUNE_OIDC_CLIENT_ID` 和 `LUNE_OIDC_CLIENT_SECRET`，在身份提供方登记 `SITE_BASE/api/auth/oidc/callback/lazycat`。`LUNE_OIDC_AUTO_LOGIN=true` 开启自动跳转。使用私有 CA 时，把其根证书加入月白运行环境的系统信任库。

### 运行二进制文件

源码构建使用稳定版 Rust 和 Node.js 24。Cargo 会安装锁定的 Web 依赖、构建 React，再将前端嵌入程序。发布包解压后可直接运行 `./lune`，使用同目录的 `.env` 或进程环境变量。

```sh
cargo build --release --locked
./target/release/lune
```

## 第一次添加片源

1. 打开账户菜单，进入「站点管理 → 播放源 → 配置」。
2. 展开「从订阅导入影视源」，填入返回 JSON 或 Base58 编码 JSON 的 HTTP(S) 地址，点击「读取订阅」。也可以展开「添加单个影视源或直播源」，添加苹果 CMS JSON 接口或 M3U 播放列表。
3. 检查配置草稿，点击「保存配置」，回到片库。勾选自动更新后，服务会定期检查订阅。管理员手动加入的源会保留。

片源由站点所有者提供。聚合搜索逐源返回结果，单个慢源或故障源不会阻塞已返回的影片。播放器支持 HLS、渐进式视频和浏览器可解码的 FLV/MPEG-TS；播放失败时可重试或换源。直播页可按频道打开 XMLTV 节目单。换源会按剧集名称或集号匹配，同一集可以接着原进度播放。无法确认对应关系时，可自行选集，从头开始。返回搜索页时会恢复结果、筛选和浏览位置。

登录页默认显示随应用提供的《地出》。在「外观」中可选月光、潮汐或琥珀配色，每套都支持浅色、深色和跟随系统。偏好保存在当前浏览器，同一浏览器打开的其他标签页会同步切换。

### 管理个人插件

站点管理的「播放源」包含「配置」和「检查」。配置可单独或批量启用、停用当前账号的影视源、Emby 媒体库和 IPTV 订阅。普通用户可从账户菜单打开「播放源」调整自己的选择，范围受站点权限约束。

在账户菜单打开「插件」。豆瓣与番组计划分别提供数据和图片加速开关。智能选源默认开启，NAS 和磁力播放器需手动开启。可在「外观」分组启用「必应每日壁纸」，在此浏览器的登录页图片框显示当日图片。

### 管理儿童账号

站长在「插件」启用「家长控制」，点击设置添加儿童账号。编辑账号时，可分别保存账号、观看时间、内容与搜索。家长在「管理策略」设置周内与周末每日额度，以及可观看或禁播的时段。在「时间表」查看整周安排。登录页默认进入儿童入口，孩子选昵称、输密码后进入独立片库。右上角可以切换到「大人登录」。

儿童片库提供影视搜索、点播、个人收藏和观看历史。站点已标记的 18+ 片源及成人分类会被过滤，儿童账号无法访问磁力搜索或插件管理。播放器显示当天的剩余时长，暂停时停止计时。每日额度按服务器本地日期重置，关闭插件或重设密码会让受影响的儿童退出。

### 浏览 NAS 和豆瓣片单

开启「局域网媒体库」后，从导航进入 NAS。站长添加 WebDAV 或 SMB 共享，填写地址、用户名和密码，测试连接后扫描。SMB 地址形如 `smb://nas.example/media/Movies`，月白通过 Rust `smb` 库直接读取共享。SMB 需要可读取该共享的 NAS 账号；支持匿名访问的 WebDAV 可以留空凭据。也可把宿主机已有的媒体目录以只读卷挂入容器，并将 `LUNE_NAS_ROOT` 指向容器里的绝对路径。扫描成功后，开启插件的成员可以按文件夹浏览、搜索和播放浏览器支持的文件。

开启豆瓣片单后，可选择首页显示的电影、剧集、动漫、综艺并调整顺序。在「豆瓣资料加速」的线路设置选择「自动」，服务端会在当前线路暂时失败时尝试备用线路。站长可以在 NAS 影片详情中校正匹配。资料服务暂时不可用时仍可直接播放 NAS 文件。

### 搜索资源、磁力播放和远程下载

- 在「插件」中启用「资源搜索」，再从账户菜单打开磁力搜索。插件设置可逐项选择引擎。成人引擎需要当前账号确认已年满 18 岁。打开「磁力播放」后，先读取种子元数据，再选择视频。服务器须连接到有该文件的 peers，视频格式由浏览器解码。
- 在「插件」中启用 Dropbox 或 123 云盘，打开设置添加账号。同一渠道可添加多个账号。连接通过验证后，首页会显示渠道和可用账号数。在「发现」打开该渠道，选择账号、浏览目录并播放视频。
- 在「远程下载」添加 qBittorrent Web UI 实例。站长可以添加多台服务器、逐台测试凭据，并选择哪些实例向成员开放。搜索结果会自动发现当前账号可用的下载目标。只有一台时，点下载直接创建任务；多台时，先选实例再提交。远程下载页也可直接粘贴磁力链接。
- Docker 镜像和 Linux 发行包都附带 `lune-qbittorrent`。从源码构建时，运行 `cargo build --release --locked --manifest-path plugins/qbittorrent/Cargo.toml --target-dir target`，并把它放在 `lune` 同一目录。适配器及所用 `qbittorrent_api` 修改版按 AGPL-3.0-only 分发，发行包内附有对应源码。

在「插件 → 智能选源 → 设置」可开启「并行准备候选片源」。桌面遇到慢源时最多同时准备四个候选，播放使用最终选中的一路。要从多条线路保存同一版 HLS 点播，打开「播放器设置 → 视频下载 → 检查可用格式」，勾选「通过已验证分段镜像下载」，再保存到设备。这个选项要求站长为该集配置完整的镜像清单和每段 SHA-256。 [镜像配置](docs/PLAYBACK-ACCESS.md#已验证的-hls-镜像)

## 部署设置

| 设置 | 用途 |
| --- | --- |
| `USERNAME`、`PASSWORD` | 站长账号和必填部署密码。可在「个人资料 → 账号设置」修改登录密码，同一部署值重启会保留修改。更换 `PASSWORD` 会在下次启动时重设密码并撤销站长的全部会话。 |
| `HOST`、`PORT` | 二进制默认监听 `0.0.0.0:3000`。 |
| `DATA_DIR` | 默认 `data`。首次启动时创建 `lune.sqlite3`。容器内默认 `/app/data`。 |
| `DATABASE_URL` | 可指定 PostgreSQL，例如 `postgresql://lune@db/lune`。数据库和连接用户须事先建立。 |
| `REDIS_URL`、`KVROCKS_URL` | 可选的目录缓存。支持 `redis://` 和启用证书校验的 `rediss://`。两个地址都设置时优先使用 `REDIS_URL`。 |
| `REDIS_KEY_PREFIX` | 本站的缓存键前缀，默认 `lune`。账号、会话、收藏和观看记录仍由 SQL 保存。 |
| `CONFIG_FILE` | 首次初始化时读取的 JSON 文件。日常设置通过站点管理保存到数据库。 |
| `SITE_BASE` | 公开 HTTPS 源站地址，用于安全会话与外部登录回调。 |
| `NEXT_PUBLIC_SITE_NAME`、`ANNOUNCEMENT` | 初始化站点名和公告。 |
| `NEXT_PUBLIC_SEARCH_MAX_PAGE`、`NEXT_PUBLIC_FLUID_SEARCH` | 初始化搜索页数和流式搜索偏好。 |

反向代理应保留 `Host`，转发 `/api/watch-room/` 下的 WebSocket Upgrade，关闭 `/api/search/ws` 的响应缓冲，并允许媒体 Range 请求。Fly.io 和 Render 模板随仓库提供，部署时填写站长凭证、设置域名并挂载数据盘。SQLite 使用本机持久文件系统。推荐单个活动服务进程；观影房、媒体签名和部分登录流程含有进程内状态。

### 启用 Redis 协议缓存

Redis、Valkey 和 Apache Kvrocks 共用一个缓存接口，部署时选择其中一种即可。已有缓存服务时，在 `.env` 填写对应地址并重建月白容器。要使用 Compose 附带的 Valkey，在 `.env` 同时设置 `COMPOSE_PROFILES=cache` 和 `REDIS_URL=redis://cache:6379/0`，然后运行 `docker compose up -d`。这个服务仅在 Compose 内网监听，不需要对外开放端口。使用外部 Redis 时，可用 `rediss://` 和服务商提供的认证信息连接。

缓存覆盖片库、搜索、直播清单和节目单。Redis 暂时断开时，月白使用进程内缓存和上游数据；同一数据库重启后仍能使用远端尚未过期的结果。「站点管理」中的缓存页显示本进程占用和远端命中，支持按类清除。独立站点可共用 Redis。

## 备份和迁移

站长在「备份与恢复」输入独立的备份密码，下载加密快照，保存到另一块磁盘。恢复会替换数据库中的应用数据，并使现有会话失效。可在空实例中导入，先核对账号、头像、昵称、收藏、最近观看和权限，再切换访问。恢复保留目标站长当前使用的登录密码。支持月白备份及可识别的 LunaTV 加密 `.dat`。迁移 SQLite 与 PostgreSQL 时，先停止源站的写入，再导出最终快照。旧备份仍可能含有后来删除的数据。

站长可开启「远程备份与恢复」，在同一管理页添加 WebDAV 或 S3 兼容目标，设置独立的归档密码和执行间隔。测试连接后可以立即备份，或启用计划。恢复时选择远端对象，核对文件名、时间和大小后确认。另行保管归档密码和远端连接资料，以便在新实例上恢复。

## 开发和构建

```sh
cargo test --locked
cargo build --locked
cargo build --locked --manifest-path plugins/qbittorrent/Cargo.toml
python3 scripts/smoke.py target/debug/lune
python3 scripts/data-review.py target/debug/lune
# Python 环境安装 Playwright 和 Chromium，系统安装带 libx264 的 ffmpeg 后
bash scripts/test-browser.sh
```

开发 Web 时可运行 `cd web && npm ci && npm run dev`，Vite 将 API 转给本机 3000 端口的 Rust 服务。`Test Lune` 在主分支和 PR 上运行格式检查、前端构建与单测、Rust 单测。Chromium、数据库和缓存的集成回归在本地运行。推送 `v*` 标签后，`Release Lune` 自动构建 Linux amd64 和 arm64，发布 GHCR 镜像及带 SHA-256 校验文件的 GitHub Release。

实现对照、可选集成和运行边界见[移植与验收](docs/PORTING.md)。数据库、缓存、恢复与并发测试见[数据一致性审查](docs/DATA.md)。
