# 月白插件页面：开发、部署与回滚

适用于 LUNE 0.5.0 的 Web 宿主接口 v1。只使用内置功能的站点**无需下载页面包**。内置页面随程序提供；站长需要单独更新或定制页面时才配置 `LUNE_PLUGIN_PAGES`。私有插件的页面随签名插件发布，不放在这个目录里。

| 想做什么 | 从哪里开始 |
| --- | --- |
| 调整已有内置插件的界面 | [覆盖内置页面](#覆盖内置页面)，保留该插件的状态和调用约定 |
| 编写普通 HTML、保存当前账号偏好 | [页面示例](#页面示例)和[宿主接口](#宿主接口) |
| 更新私有插件的页面和逻辑 | [签名插件](#签名插件)，发布同一仓库的更高版本 |
| 增加一项宿主资源或跨语言能力 | [扩展边界](#扩展边界)，先约定权限、参数和返回值 |

## 覆盖内置页面

源码位于 `src/plugins/builtins/<id>/index.html`。发行附件 `lune-plugin-pages.tar.gz` 的根目录就是各插件 ID，例如 `smart-source/index.html`、`nas-library/index.html`，不需要再剥一层目录。页面包不含私有插件二进制或站点数据。

1. 从可信的同版本发行渠道取得附件并核对发布校验值。先检查清单，再用非特权账号解压至空目录。以下为 Linux 示例，假设部署账号可写 `/opt/lune/pages`，服务账号只有读权限。

   ```sh
   tar -tzf lune-plugin-pages.tar.gz
   base=/opt/lune/pages
   release="$base/0.5.0-1"
   mkdir -p "$base"
   mkdir "$release" && tar --no-same-owner -xzf lune-plugin-pages.tar.gz -C "$release"
   test -s "$release/smart-source/index.html"
   ln -s "$release" "$base/current.next" && mv -Tf "$base/current.next" "$base/current"
   ```

2. 将 `LUNE_PLUGIN_PAGES=/opt/lune/pages/current` 写入服务运行环境，首次设置、更改或取消环境变量时重启服务。容器部署可将**整个父目录**只读挂载到容器的相同绝对路径，让 `current` 链接目标在容器内也可见。不要只挂载解析后的旧版本目录。
3. 用目标账号重新加载 Web 页面，让浏览器重新请求插件列表或管理页。更新同一路径下的文件无需重启服务；已打开的 iframe 不会自动热替换。集群需要让每个实例读取同一版本。

**信任边界。** `LUNE_PLUGIN_PAGES` 是管理员可信目录，不验签。页面可能接收用户输入并请求获准的写操作。只允许部署账号写入目录及链接目标，不要指向用户上传区、NAS 共享目录或可被不可信进程替换的文件。不要在页面里写密钥。无论是否启用插件，获得页面的浏览器都能查看其源码。

**查找规则。** 允许使用的已安装市场插件页面优先。内置覆盖只适用于程序已内嵌相应页面的 ID。宿主先查 `<id>/index.html`；`pan123` 共享 `dropbox`，`xiaoya` 共享 `openlist`，`douban-image`、`bangumi-data`、`bangumi-image` 共享 `douban-data`。仅当别名的独立文件不存在时才查共享目录。选中的文件不存在、不可读、不是普通文件、非 UTF-8、全为空白或超过 65,536 字节时回退到程序内嵌版。**语法错误、运行时异常或接口不兼容不会触发回退。** 新建任意目录不会注册新插件、路由或权限。

**升级和回滚。** 将新包解到另一个版本目录，测试后用上述 `ln -s` 和 `mv -Tf` 切换 `current`。回滚时将 `release` 指回保留的旧目录并重复切换。只改一个页面时，也可在同目录准备和验证临时文件，再用 `mv` 原子替换。移除覆盖文件会恢复共享页或内嵌页。只部署确有必要的覆盖文件，避免升级主程序后旧页面继续遮住新版。页面回滚不会撤销已写入的偏好、下载任务、账号变更或服务端数据迁移；有不兼容变更时先备份并约定恢复方案。

## 页面示例

以下是一个完整的 `index.html`，不依赖 React、构建工具或外部资源。可以在测试站覆盖 `smart-source/index.html`，用已开启智能选源的账号打开「插件 → 智能选源 → 设置」。它只演示独立偏好的存取，**不会修改真实的选源策略**。验证后移除覆盖文件。

```html
<style>
  form { display: grid; gap: .75rem; padding: 1rem }
  output { color: var(--muted) }
</style>
<form>
  <label>显示名称 <input maxlength="64" disabled></label>
  <button class="primary" disabled>保存</button>
  <button type="button" class="secondary">重新读取</button>
  <output role="status"></output>
</form>
<script>
  const form = document.querySelector('form');
  const nameInput = form.querySelector('input');
  const save = form.querySelector('.primary');
  const reload = form.querySelector('.secondary');
  const status = form.querySelector('output');
  let current;
  async function sync(write) {
    nameInput.disabled = save.disabled = reload.disabled = true;
    try {
      current = write
        ? await lune.call('settings.write', {
            revision: current.revision,
            values: { ...current.values, displayName: nameInput.value }
          })
        : await lune.call('settings.read');
      nameInput.value = current.values.displayName ?? '';
      status.textContent = write ? '已保存' : '已读取';
      nameInput.disabled = save.disabled = false;
    } catch (error) {
      status.textContent = `${error.message}。请先复制未保存的内容，再重新读取。`;
    } finally {
      reload.disabled = false;
    }
  }
  form.onsubmit = event => {
    event.preventDefault();
    if (!save.disabled) sync(true);
  };
  reload.onclick = () => sync(false);
  sync(false);
</script>
```

## 宿主接口

### HTML 运行环境

- 宿主将页面放入 `srcdoc` iframe，沙箱为 `allow-scripts allow-forms`，没有 `allow-same-origin`。页面不能读取宿主 DOM、Cookie 或宿主的 `localStorage`。不依赖弹窗、顶层跳转或跨域访问。
- CSS 与脚本应内联，图片仅用 `data:`。CSP 默认拒绝资源加载，禁止外部脚本、网络请求、子框架、`<base>` 和真实表单提交。表单用 `preventDefault()`；不要把用户数据拼入 HTML 或脚本，优先用 `textContent`。
- `window.lune.lang` 为 `zh` 或 `en`。宿主同步 `color-scheme` 和 `--bg`、`--panel`、`--soft`、`--text`、`--muted`、`--line`、`--accent`、`--accent-fill`、`--on-accent`、`--focus`、`--issue`。可使用 `.primary`、`.secondary` 和默认表单样式，也可以自行定义。页面高度跟随 `body`，限制为 1–32,000 CSS 像素。长列表应分页或滚动。
- 数据通过 `MessageChannel` 传递，页面只需使用 `lune.call(method, params)`，返回 Promise。失败时捕获 `Error`；当前桥接层传递错误消息，不保证 HTTP 状态码可在页面直接读取。单次调用等待上限为 180 秒，超时不保证服务器已取消操作，写入超时先重新读取再决定是否重试。
- 对于有专用状态的页面，脚本初始化时注册 `window.addEventListener('lune:state', event => render(event.detail))`。宿主会推送初始状态和后续变化；未提供状态的页面不会收到此事件。不要让轮询更新覆盖未提交表单。切换账号、语言或页面内容会重建 iframe。

### 通用方法 v1

| `lune.call` 方法 | 参数 | 成功返回 |
| --- | --- | --- |
| `host.info` | 无 | `{api: 1, version: "0.5.0", plugin: "smart-source"}`，版本和 ID 取自实际宿主 |
| `settings.read` | 无 | `{revision, values}`，尚未保存时为 `{revision: 0, values: {}}` |
| `settings.write` | `{revision, values}` | 递增版本号后的 `{revision, values}` |

配置以**当前账号 + 插件 ID** 隔离，存入 `plugin_settings`，纳入站点备份校验。`values` 必须是 JSON 对象。写入是按版本比较后的**整体替换**，不是逐键合并；要保留其他键就先读取再展开，删除键则在新对象中省略它。版本号须小于 `2^53`。两个标签页同时写同一版本时只有一个成功，另一个返回 HTTP 409。保留未提交内容，让用户重新读取并确认合并，不要直接重放过期写入。这里不是密码保险库；不要把令牌、连接密码等秘密放进普通偏好。

桥接层为上述三个方法发送同会话的 `POST /api/plugins/{id}/host/v1`，JSON 请求体示例：

```json
{"expectedUser":"alice","command":{"method":"settings.write","revision":0,"values":{"displayName":"客厅"}}}
```

整个请求体上限 **64 KiB**，包括外层字段、键名及 JSON 转义，不能把 64 KiB 全用作值。宿主绑定当前用户和插件 ID；`command` 不接受任意账号、路径或未知字段。服务端检查会话、账号、插件可用性和启用状态；账号切换返回 409，儿童、被停用账号或未获授权的请求不能使用此接口。家长控制只允许站长。不要把页面是否存在当作授权依据。

### 专用能力

常规页面随 `GET /api/plugins` 的条目 `page` 返回。下载实例管理、`xiaoya` 和 NAS 连接管理页仅向站长提供。`douban-catalog`、`ai-recommend` 的站点管理页通过站长专用 `GET /api/plugins/{id}/admin-page` 读取。儿童账号不接收插件页面。

专用能力由对应页面的宿主适配器逐项授权，**不是**通用 `host/v1` 命令。示例：

| 页面 | 状态和调用示例 | 契约实现 |
| --- | --- | --- |
| 智能选源 | 状态含 `parallel`、`mirrors`、`mode`、`support`；`playback.preference` 接收 `{key:"parallel", value:true}`，沿用浏览器偏好 | `web/src/PluginsPage.tsx` |
| NAS 连接 | 列表含 `hasPassword` 而非已存密码；`nas.test`、`nas.save`、`nas.scan` 等使用受限连接操作 | `web/src/nas/Connections.tsx` |
| 媒体缓存 | 接收使用量与任务；`cache.play`、`cache.pause`、`cache.pin` 等按当前任务校验 | `web/src/CacheManager.tsx` |
| Dropbox、123 云盘 | 只接收账号 ID、显示名等；授权、更新和移除走 `drive.*` | `web/src/CloudDriveConnections.tsx` |

更换页面不会自动改变这些契约，也不会将已有业务数据迁入通用 KV。添加能力时同时更新参数校验、服务端授权与回归测试。宿主不提供任意 URL 代理、文件读写、直接 SQL 或其他用户的配置读取。

## 签名插件

私有发行仓库将 `plugins/<id>/index.html` 放在该插件清单旁，生成目录时将页面内容写到 `plugins.json` 的 `plugins[].page` 字符串。字段可省略以兼容旧发行包；提供时必须是非空白 UTF-8，单页不超过 **64 KiB**。目录 API 为 **2**，最多 64 项，整个 `plugins.json` 在转义和编码后不得超过 **256 KiB**。当前私有构建面向 Linux x86_64 和 aarch64，每个二进制不超过 **16 MiB**。

发行流程应先生成最终目录，再签名。宿主校验 `plugin-key.json` 与 `plugin-key.json.sig`，用认证过的仓库密钥校验 `plugins.json` 与 `plugins.json.sig`，并验证目标平台二进制的 SHA-256。修改已签名目录中的 HTML、重新排版 JSON 或替换二进制都会破坏校验。私有页面不通过 `LUNE_PLUGIN_PAGES` 覆盖，目录签名也不等于原生代码沙箱。

站长在市场安装或更新后，使用满足授权条件的账号重新加载插件页面。**即使只改页面也应提升插件版本并重新签名发布**。已安装插件不允许通过更新切换仓库或降级；要回退行为，请从原仓库把上一版兼容页面和逻辑作为更高版本重新发布。不要编辑本地安装文件、绕过签名或将私有代码复制到内置页面包。

## 扩展边界

[Rutis](https://github.com/arcships/rutis) 管理月白内置 Rust 服务的注册和生命周期。浏览器页面使用标准 HTML 与 JSON 形状的消息，不直接持有 Rutis `Ctx`。市场原生模块使用独立的 C ABI v2，目前只识别 `content-source`、`hls-ad-filter`、`parental-control` 等宿主已实现的能力，按平台和授权加载。**页面接口 v1、目录 API 2、原生 ABI v2 是三件不同的事。**

语言无关的请求/响应约定为未来绑定预留了边界。当前没有面向任意语言的通用 Rutis 插件加载器、独立 RPC SDK 或无需登录的资源接口。仅放入 HTML、生成另一种语言的库或填写新 ID 都不会自动获得月白的资源。新增服务需要实现宿主注册、访问控制、能力适配和版本协商；只改现有页面则不需要重新构建 Rust 服务。

## 验证清单

- 在测试站用两账号、两标签页验证隔离、并发写冲突、禁用和重新登录。检查页面收到的状态不含已有密码或令牌。确认窄屏、键盘操作、明暗主题、中英文和长文本均可用。
- 检查开发者工具中插件列表或管理页返回的 `page`。若仍是旧版，检查进程环境、容器内路径、文件权限、UTF-8 字节数、别名和浏览器缓存。若内容已更新但页面空白，检查 iframe 控制台、CSP 和调用方法，再回滚文件。
- 仓库内 `web/src/plugin-pages.browser.py` 可用测试二进制验证同进程换页、KV 保存、沙箱及回滚；需要 Playwright 和 Chromium。例如：

  ```sh
  uv run --with playwright python web/src/plugin-pages.browser.py target/debug/lune --dist web/dist --chromium /path/to/chromium
  ```

实现入口：`src/plugins/pages.rs`、`web/src/PluginPage.tsx`、`web/src/plugin-page.js`、`src/plugin_market.rs` 和 `src/plugin_market/runtime.rs`。
