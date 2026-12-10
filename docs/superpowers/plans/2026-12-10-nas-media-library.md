# NAS 片库、音轨和元数据实施计划

1. 在 `mediascrape` 中对照 MetaTube SDK Go、GuessIt、anitopy 和 MoviePilot 的源码与用例补齐解析、候选查询、跨源 ID、缓存与限速。Cargo feature 独立控制功能。自定义 API 地址由调用方提供。验证 MSRV、最小构建、单项功能和打包后发布 crates.io。
2. NAS 默认打开浏览页。海报墙、文件列表和目录树共用来源与目录。连接管理从齿轮进入。SMB 支持分别填写共享与子目录，也可以粘贴完整地址。新增连接可在保存后扫描。
3. NAS 用 `mediascrape` 解析文件名与豆瓣候选。沿用 LUNE 的账号权限、镜像线路、自动回退和手动匹配优先级。海报请求随卡片可见性触发。
4. 多音轨沿用现有播放器。优先使用浏览器原生音轨，其他浏览器通过支持 Range 的 NAS 运输层和 FFmpeg 选择音轨。验证不同音轨的实际音频内容、快进、暂停、全屏、失败回退和真实 SMB。
5. 前端构建、Rust 测试、NAS 合约与浏览器回归通过后发布 LUNE `v0.3.46`，派发 `lazycat-contrib/lune-lzcapp` 的 `sync-upstream.yml` 并核对商店回执。
