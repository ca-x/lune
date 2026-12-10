# HLS 去广告对照与视图设置

同一份非凡影视《铁拳教育》第 1 集 HLS 媒体清单原有 800 个分片和 5 个 `EXT-X-DISCONTINUITY`。对照按清单中的分片 URI、顺序和 `EXTINF` 时长计数。原清单的 SHA-256 为 `127e898c48235d3c95dd291fa787b15ba45fa1b69e1801e434cb8d84fe098c63`。

| 实现 | 保留分片 | 保留断点 | 移除时长 |
| --- | ---: | ---: | ---: |
| MoonTVPlus 默认规则 | 800 | 0 | 0 秒 |
| 101movies 公开站部署的过滤器 | 791 | 3 | 37 秒 |
| DecoTV 默认规则 | 791 | 0 | 37 秒 |
| LUNE 已验证的首播输出 | 791 | 3 | 37 秒 |

101movies 和 LUNE 的输出一致，删除零基索引 `[89, 94)` 和 `[424, 428)`。两个区间在原片的起点是 `05:56.356` 和 `28:17.142`。《七月返归》西瓜资源 HD国语版约 `10:00` 的问题还需要该版本的清单。已有 `full` 和 `jin18` 检查记录中未取得这个版本。本次对照只覆盖《铁拳教育》的两处插播。 [LUNE 首播与规则库](HLS_AD_LEARNING.md)

## 识别依据

- MoonTVPlus 给 hls.js 的 manifest 和 level 请求包装加载器。默认规则匹配 `EXTINF` 下一行的 URI 关键词，并移除所有含 `EXT-X-DISCONTINUITY` 的行。在三个分片的夹具中，只有 `CUE-OUT/IN` 时保留三段，给第二段加 `/ads/` 后保留两段。它也支持按版本缓存后台配置的 JavaScript，再用 `new Function` 执行。确定的源站路径可以做成声明式规则。清单中的断点还承载合法的编码和时间轴变化，需要保留相关边界。 [MoonTVPlus 默认规则与加载器](https://github.com/mtvpls/MoonTVPlus/blob/a9f0879791e895b24bf1f8baca0b8ae1cca4fac9/src/lib/hls-ad-filter.client.ts) · [RFC 8216](https://www.rfc-editor.org/rfc/rfc8216.html#section-4.3.2.3)
- 101movies 的公开源码在代理重写分片地址前调用过滤器，也用 hls.js 的播放清单加载器处理直连，并跳过已由自家代理处理的响应。公开源码把清单原样返回，构建脚本可注入私有实现。对照运行了公开站下载的浏览器 JS 中的过滤函数，其 SHA-256 为 `83369e69cd3c074da881fdd81a27f3e897e646bcf828ca5f74a005b12348e750`。 [公开函数](https://github.com/dexterchock/101movies/blob/aa2682975941f15a302278c5f97041542de46959/src/m3u8Filter.ts#L7) · [构建脚本](https://github.com/dexterchock/101movies/blob/aa2682975941f15a302278c5f97041542de46959/scripts/prepare-adfilter.mjs#L31) · [服务端重写](https://github.com/dexterchock/101movies/blob/aa2682975941f15a302278c5f97041542de46959/functions/_shared/vodProxy.ts#L436) · [播放器加载器](https://github.com/dexterchock/101movies/blob/aa2682975941f15a302278c5f97041542de46959/src/components/HlsPlayer.ts#L141) · [已部署的浏览器 JS](https://101movies.cc/assets/index-D6yEAACI.js)
- 部署的 101movies 识别 cue 和广告路径，也观察断点间的短分片组、URI 目录、文件名序列、加密变化和时长节奏。《铁拳教育》的两处插播均先命中同目录、同为 32 位十六进制文件名的短组分支。跳过该分支复跑，其余规则仍删除同样 9 段。目录、名称和时长适合用来挑选候选。LUNE 可以继续用已有的媒体边界检查决定是否删除，避免把正片短章按同形误剪。 [已部署的浏览器 JS](https://101movies.cc/assets/index-D6yEAACI.js) · [LUNE 规则库](HLS_AD_LEARNING.md)
- DecoTV 根据 URI 子串和断点间的短分片组识别广告。默认把最长组视为正片，其他组达到 3–120 秒且不超过 15 个分片时可以删除，重写后清除剩余的断点。对照夹具中的 24 秒正常场景和 URI 含 `macau` 的纪录片分片均被规则删除。LUNE 继续通过时间轴和编码边界复核自动识别，已确认的广告域名可通过对应片源的手写规则处理。 [DecoTV 过滤函数](https://github.com/Decohererk/DecoTV/blob/6fe7bc209ea79eafed31693666c4b197995c02aa/src/lib/ad-filter.ts) · [RFC 8216](https://www.rfc-editor.org/rfc/rfc8216.html#section-4.3.2.3)

## 术语与实现点

| 术语 | 在 LUNE 中指什么 | 用它描述验收条件 |
| --- | --- | --- |
| 清单断点（discontinuity） | `EXT-X-DISCONTINUITY` 表示相邻分片的时间戳序列、轨道或格式变化。 | 剪掉广告后保留解码和时间轴所需的断点。 [RFC 8216](https://www.rfc-editor.org/rfc/rfc8216.html#section-4.3.2.3) |
| 显示时间戳（PTS） | 媒体数据告诉播放器何时显示一帧的时间值。 | 用插播前后的 PTS 复核正片能否接续。 [FFmpeg](https://ffmpeg.org/ffmpeg-all.html) |
| 广告插入标记（cue） | `CUE-OUT` 和 `CUE-IN` 可以声明插播区间。 | 分开测试有 cue 和没有 cue 的清单。 [AWS MediaPackage](https://docs.aws.amazon.com/mediapackage/latest/userguide/ext-x-cue-ad-marker.html) |
| 内容指纹（content fingerprint） | 从媒体数据算出可供下次查找同一片段的特征。 | 复用已确认片段的指纹，在遇到相同广告时缩短判断。 [LUNE 规则库](HLS_AD_LEARNING.md) |
| 播放清单加载器（playlist loader） | hls.js 读 m3u8 的入口，`pLoader` 可以替换它。 | 在排队下载媒体分片前处理清单。 [hls.js API](https://github.com/video-dev/hls.js/blob/master/docs/API.md#ploader) |
| 海报宽高比（aspect ratio） | 海报墙的图块按固定比例预留高度。 | 图片加载前后占位一致，窄屏保留可点的海报。 [MDN](https://developer.mozilla.org/en-US/docs/Web/CSS/Reference/Properties/aspect-ratio) |
| 单选组（radio group） | 同一项布局设置内只选一个模式，片库与播放器各有一组。 | 用键盘分别切换两项设置。 [WAI ARIA APG](https://www.w3.org/WAI/ARIA/apg/patterns/radio/) |
| 可展开详情（disclosure widget） | 简洁播放先收起影片资料，用户可按需打开。 | 用原生 `details` 和 `summary` 保留触控与键盘展开。 [HTML 标准](https://html.spec.whatwg.org/multipage/interactive-elements.html#the-details-element) |
| 保留组件状态（state preservation） | 同一播放器实例跨布局切换继续播放。 | 切换前后媒体节点、播放位置和暂停状态一致。 [React](https://react.dev/learn/preserving-and-resetting-state#same-component-at-the-same-position-preserves-state) |

## 两个相邻领域

- 广播拼接用 splice point 描述切入和切回位置。可以借用成对边界和连续性检查。未知来源的点播清单可能缺少广播系统提供的插播元数据。 [RFC 8216 的 SCTE-35 映射](https://www.rfc-editor.org/rfc/rfc8216.html#section-4.3.2.7.1)
- 音频检索用 fingerprint 找到已知内容。LUNE 同样可以复用已确认的证据，但当前分片前缀哈希需要字节匹配，转码后会改变。是否为广告还要结合当前播放的上下文。 [Chromaprint](https://acoustid.org/chromaprint) · [LUNE 规则库](HLS_AD_LEARNING.md)

## 可验收的描述

首播用 m3u8 清单选出候选，再复核媒体拼接点。已有规则库负责复用确认过的指纹。已知广告路径可以为片源设置手动规则，用关键词或正则匹配分片的完整 URL。回归时覆盖无广告清单、合法短断点、只有一处插播、规则开关和命中旧指纹的场景，记录误剪、漏剪和首播准备时间。片库与播放页各自保存布局偏好，切换简洁播放时复用视频节点。 [播放器浏览器回归](../web/src/player-tools/playback.browser.py)
