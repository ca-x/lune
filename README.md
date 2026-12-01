# 月白

[English](README_EN.md)

月白是一个自托管影视聚合服务器。把自己的影视源、直播订阅和 Emby 片库接到同一个站点，家里的电脑和手机便可以用同一账号收藏、选集和续播。Rust 程序内嵌 React 网页，默认把账号、配置和观看记录保存在 SQLite。运行时只需一个可执行文件和可写的数据目录。

![月白中文版桌面界面](docs/screenshots/desktop-zh.webp)

<details open>
<summary>手机版</summary>
<img src="docs/screenshots/mobile-zh.webp" width="300" alt="月白中文版手机界面">
</details>

配图使用本地演示片库，海报和摄影短片取材自 [NASA 影像档案](https://images.nasa.gov/)。

## 启动

在项目根目录运行以下命令。打开 `.env`，设置 `PASSWORD` 为站长密码，按需修改 `USERNAME`。以域名提供服务时，将 `SITE_BASE` 设为浏览器使用的 HTTPS 源站地址。

```sh
cp .env.example .env
${EDITOR:-vi} .env
docker compose up -d --build
```

访问 `http://localhost:3000`，用 `.env` 中的站长账号登录。Compose 使用名为 `lune-data` 的持久卷。设置 `LUNE_PORT` 可以更改宿主机端口。

也可直接使用已构建镜像。在 `.env` 中加入 `LUNE_IMAGE=ghcr.io/ca-x/lune:0.1.0`，运行 `docker compose pull` 和 `docker compose up -d --no-build`。镜像支持 Linux amd64 和 arm64。

懒猫微服适配包、安装说明和版本记录见[月白懒猫适配仓库](https://github.com/lazycat-contrib/lune-lzcapp)。

### 单文件运行

源码构建使用稳定版 Rust 和 Node.js 24。Cargo 会安装锁定的 Web 依赖、构建 React，再将前端嵌入程序。发布包解压后可直接运行 `./lune`，使用同目录的 `.env` 或进程环境变量。

```sh
cargo build --release --locked
./target/release/lune
```

## 第一次添加片源

1. 打开账户菜单，进入「站点管理 → 站点配置」。
2. 展开「从订阅导入影视源」，填入返回 JSON 或 Base58 编码 JSON 的 HTTP(S) 地址，点击「读取订阅」。也可以展开「添加单个影视源或直播源」，添加苹果 CMS JSON 接口或 M3U 播放列表。
3. 检查配置草稿，点击「保存配置」，回到片库。勾选自动更新后，服务会定期检查订阅。管理员手动加入的源会保留。

片源由站点所有者提供。聚合搜索逐源返回结果，单个慢源或故障源不会阻塞已返回的影片。播放器支持 HLS、渐进式视频和浏览器可解码的 FLV/MPEG-TS；播放失败时可重试或换源。直播页可按频道打开 XMLTV 节目单。换源会按剧集名称或集号匹配，同一集可以接着原进度播放。无法确认对应关系时，可自行选集，从头开始。返回搜索页时会恢复结果、筛选和浏览位置。

在「外观」中可选月光、潮汐或琥珀配色，每套都支持浅色、深色和跟随系统。偏好保存在当前浏览器，同一浏览器打开的其他标签页会同步切换。

## 部署设置

| 设置 | 用途 |
| --- | --- |
| `USERNAME`、`PASSWORD` | 站长账号和必填密码。启动时读取；同一站长更换密码后，旧会话失效。 |
| `HOST`、`PORT` | 二进制默认监听 `0.0.0.0:3000`。 |
| `DATA_DIR` | 默认 `data`。首次启动时创建 `lune.sqlite3`。容器内默认 `/app/data`。 |
| `DATABASE_URL` | 可指定 PostgreSQL，例如 `postgresql://lune@db/lune`。数据库和连接用户须事先建立。 |
| `CONFIG_FILE` | 首次初始化时读取的 JSON 文件。日常设置通过站点管理保存到数据库。 |
| `SITE_BASE` | 公开 HTTPS 源站地址，用于安全会话与外部登录回调。 |
| `NEXT_PUBLIC_SITE_NAME`、`ANNOUNCEMENT` | 初始化站点名和公告。 |
| `NEXT_PUBLIC_SEARCH_MAX_PAGE`、`NEXT_PUBLIC_FLUID_SEARCH` | 初始化搜索页数和流式搜索偏好。 |

反向代理应保留 `Host`，转发 `/api/watch-room/` 下的 WebSocket Upgrade，关闭 `/api/search/ws` 的响应缓冲，并允许媒体 Range 请求。Fly.io 和 Render 模板随仓库提供，部署时填写站长凭证、设置域名并挂载数据盘。SQLite 使用本机持久文件系统。推荐单个活动服务进程；观影房、媒体签名和部分登录流程含有进程内状态。

## 备份和迁移

站长在「备份与恢复」输入独立的备份密码，下载加密快照，保存到另一块磁盘。恢复会替换数据库中的应用数据，并使现有会话失效。可在空实例中导入，先核对账号、收藏、最近观看和权限，再切换访问。支持 Lune 备份及可识别的 LunaTV 加密 `.dat`。迁移 SQLite 与 PostgreSQL 时，先停止源站的写入，再导出最终快照。旧备份仍可能含有后来删除的数据。

## 开发和构建

```sh
cargo test --locked
cargo build --release --locked
python3 scripts/smoke.py target/release/lune
python3 scripts/data-review.py target/release/lune
# Python 环境安装 Playwright 和 Chromium，系统安装带 libx264 的 ffmpeg 后
python3 scripts/browser-smoke.py target/release/lune
```

开发 Web 时可运行 `cd web && npm ci && npm run dev`，Vite 将 API 转给本机 3000 端口的 Rust 服务。GitHub Actions 包含格式和 Clippy 检查、测试、桌面和手机 Chromium 播放、Linux amd64/arm64 构建和 GHCR 镜像任务。推送 `v*` 标签触发带 SHA256 校验文件的 GitHub Release。

实现对照、可选集成和运行边界见[移植与验收](docs/PORTING.md)。数据库、缓存、恢复与并发测试见[数据一致性审查](docs/DATA.md)。
