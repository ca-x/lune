import { currentLang, text, type Lang } from "./preferences";

export function localizedOidcName(name: string, lang: Lang = currentLang()) {
  return lang === "zh" && name.toLowerCase() === "lazycat" ? "懒猫微服" : name;
}

export function localizedSiteName(name?: string, lang: Lang = currentLang()) {
  if (
    typeof name === "string" &&
    name.trim() &&
    !/^(?:lune|月白(?:\s+lune)?)$/i.test(name.trim())
  )
    return name;
  return lang === "zh" ? "月白" : "LUNE";
}

type Pair = readonly [zh: string, en: string];
type Message = readonly [zh: string, en: string, ...aliases: string[]];
const pairs: Message[] = [
  ["当前版本的账号名额已满。", "This edition has reached its account limit.", "LICENSE_USER_LIMIT"],
  ["当前版本的儿童账号名额已满。", "This edition has reached its child account limit.", "LICENSE_CHILD_LIMIT"],
  ["请先设置站长的本地密码，再停用或变更当前登录提供商。", "Set the site owner’s local password before changing the current login provider.", "OWNER_RECOVERY_REQUIRED"],
  ["个人订阅需要旗舰版。", "Personal subscriptions require Ultimate.", "LICENSE_ULTIMATE_REQUIRED"],
  ["授权与当前域名不匹配。", "The current hostname is outside the license.", "LICENSE_DOMAIN_MISMATCH"],
  ["请输入当前密码", "Enter your current password"],
  ["当前密码不正确", "Current password is incorrect"],
  ["新密码须与当前密码不同", "Choose a password different from your current one"],
  ["昵称最多 40 个字符，不能包含控制字符", "Use up to 40 characters without control characters for your nickname"],
  ["头像文件最多 1 MiB", "Choose an image of 1 MiB or less"],
  ["请选择完整的 PNG 或 JPEG 图片，最长边不超过 1024 像素", "Choose a valid PNG or JPEG up to 1024 × 1024 pixels"],
  ["图片处理中，请稍后重试", "Image processing is busy. Try again shortly."],
  ["用户名或密码无效", "Invalid username or password"],
  ["这个关键词暂时不能搜索", "This keyword is blocked"],
  ["这个账号名已被使用", "This username is already in use"],
  ["这个昵称已被使用", "This display name is already in use"],
  ["儿童账号不存在", "Child account not found"],
  ["每日观看时长需要在 0 到 1440 分钟之间", "Choose a daily limit between 0 and 1,440 minutes"],
  ["每组最多设置 80 个关键词，每个不超过 80 个字符", "Use up to 80 terms in each list, with up to 80 characters per term"],
  ["策略名称需要 1 到 40 个字符", "Use 1 to 40 characters for the policy name"],
  ["时间策略不存在", "Time policy not found"],
  ["这个策略名称已被使用", "This policy name is already in use"],
  ["请选择已存在的时间策略", "Choose an existing time policy"],
  ["请先为使用此策略的儿童更换时间策略", "Reassign any children using this policy before deleting it"],
  ["今天的观看时间用完了", "Today's viewing time is up"],
  [
    "用户名只能包含字母、数字和下划线，长度3-20位",
    "Use 3–20 letters, numbers or underscores for the username",
  ],
  [
    "密码至少 6 个字符，最多 1024 字节",
    "Use at least 6 characters and at most 1,024 bytes for the password",
  ],
  ["两次输入的密码不一致", "Passwords do not match"],
  ["用户名已被使用", "Username already taken"],
  ["该登录用户名已被使用", "This sign-in username is already taken"],
  ["自助改名机会已使用", "You have already changed your username"],
  ["请输入新的登录用户名", "Enter a new sign-in username"],
  ["备份中的账号不支持自定义登录用户名", "The backup assigns a custom username to an ineligible account"],
  ["备份中的登录用户名记录无效", "The backup contains an invalid sign-in username record"],
  ["用户名已被注册", "Username already registered"],
  ["用户名已存在", "Username already exists"],
  ["用户不存在", "Account does not exist"],
  ["请输入邀请码", "Enter an invitation code"],
  [
    "邀请码不存在、已用尽或已失效",
    "Invitation code is invalid, expired or fully used",
  ],
  ["邀请码不存在", "Invitation code not found"],
  [
    "不能通过此接口操作站长或自己",
    "This action is unavailable for the owner or your own account",
  ],
  ["缺少密码", "Enter a password"],
  ["缺少新密码", "Enter a new password"],
  ["备份格式或密码错误", "Invalid backup or encryption password"],
  ["LunaTV 备份格式或密码错误", "Invalid LunaTV backup or encryption password"],
  ["备份文件过大", "Backup file is too large"],
  ["备份版本或站长账号冲突", "Backup version or owner account does not match"],
  [
    "请输入备份密码，最多 1024 字节",
    "Enter a backup password of at most 1,024 bytes",
  ],
  ["缺少备份文件", "Choose a backup file"],
  [
    "使用次数范围 1–1000，有效期 1 小时至 1 年",
    "Choose 1 to 1,000 uses and an expiry between one hour and one year",
  ],
  [
    "请通过环境变量修改站长密码",
    "Change the owner’s password in the server environment",
  ],
  ["登录请求繁忙，请稍后重试", "Too many sign-in attempts. Try again later."],
  ["备份中含重复用户", "The backup contains duplicate accounts"],
  ["缺少用户数据", "Account data is missing from the backup"],
  ["用户记录无效", "The backup contains an invalid account"],
  ["备份文件读取失败", "Could not read the backup file"],
  ["无效的备份表单", "Choose a backup file and enter its encryption password"],
  [
    "加密失败或备份过大",
    "Could not encrypt the backup. Check that it is smaller than 32 MiB.",
  ],
  ["登录用户已切换", "Your account has changed"],
  [
    "登录用户已切换，请用原账号同步进度",
    "Switch back to the original account to sync progress",
  ],
  [
    "记录已删除或已恢复备份，请重新打开影片",
    "Reopen this title. Its record was deleted or a backup was restored.",
  ],
  [
    "已有更新的播放统计，请重新计算",
    "Playback statistics have changed. Refresh them and try again.",
  ],
  [
    "相同事件包含不同的统计值",
    "Playback statistics conflict with a previous update",
  ],
  [
    "请求标识已用于其他记录",
    "This request has already updated a different record",
  ],
  ["用户组操作无效", "Invalid group action"],
  ["无效用户组名称", "Invalid group name"],
  ["无效名称", "Invalid name"],
  ["名称过多", "Too many names"],
  ["需要名称列表", "Enter a list of names"],
  ["集数必须从 1 开始", "Episode numbers start at 1"],
  ["无效的跳过片段", "Invalid skip interval"],
  ["记录过大", "This record is too large"],
  ["版本无效", "Invalid revision"],
  ["搜索词太长", "Shorten the search term and try again"],
  ["搜索关键词不能为空", "Enter a search term"],
  ["未找到结果", "No results found"],
  ["暂无可播放剧集", "No playable episodes are available"],
  ["未启用该资源站", "This source is unavailable"],
  ["未找到匹配的视频源", "No matching video source was found"],
  ["频道信息未找到", "Channel not found"],
  ["节目单暂时无法读取", "The programme guide is unavailable"],
  ["上游返回了无效数据", "The source returned invalid data"],
  ["资源站响应失败", "The source did not respond"],
  ["资源站请求超时", "The source took too long to respond"],
  ["资源站请求繁忙", "The source is busy. Try again later."],
  ["资源站地址无效", "Invalid source URL"],
  [
    "播放地址已过期，请重新打开影片",
    "This playback link has expired. Reopen the title.",
  ],
  ["该媒体地址不可访问", "This media address is unavailable"],
  ["媒体源请求失败", "The media source did not respond"],
  ["未找到源", "Source not found", "source not found"],
  ["需要管理员权限", "Administrator access is required"],
  ["需要站长权限", "Owner access is required"],
  ["读取配置失败", "Could not read the site configuration"],
  [
    "请选择有效的媒体配置",
    "Choose a valid media configuration",
    "expected a media configuration",
  ],
  [
    "站点设置须为 JSON 对象",
    "Site settings must be a JSON object",
    "expected site settings",
    "expected site configuration",
  ],
  [
    "配置文件的 JSON 无效",
    "Invalid configuration JSON",
    "invalid configFile JSON",
  ],
  [
    "自定义分类须为数组",
    "Custom categories must be an array",
    "custom_category must be an array",
  ],
  [
    "配置已更改，请重新加载再保存",
    "Reload the updated configuration before saving",
    "Configuration changed since it was opened",
  ],
  [
    "配置内容必须是 JSON 对象。",
    "Configuration must be a JSON object.",
    "Configuration must be a JSON object",
  ],
  [
    "自动更新需要 HTTP(S) 订阅地址",
    "Automatic updates require an HTTP(S) subscription URL",
    "automatic updates require an HTTP(S) subscription URL",
  ],
  [
    "缓存时间必须是非负整数",
    "Cache time must be a nonnegative integer",
    "cache_time must be a non-negative integer",
  ],
  [
    "订阅请求失败",
    "Could not fetch the subscription",
    "subscription request failed",
  ],
  ["订阅地址无效", "Invalid subscription URL", "invalid subscription URL"],
  ["请输入公开的 HTTP 或 HTTPS 订阅地址。", "Enter a public HTTP or HTTPS subscription URL"],
  ["请输入有效的订阅名称。", "Enter a valid subscription name"],
  ["这个订阅中没有可用的公开 CMS 片源。", "No public CMS sources found in this subscription"],
  ["这个订阅包含的片源过多。", "This subscription contains too many CMS sources"],
  ["订阅数据过大。", "Subscription data is too large"],
  ["已经添加过这个订阅。", "This subscription has already been added"],
  ["个人订阅数量已达上限。", "Personal subscription limit reached"],
  ["订阅不存在。", "Subscription not found"],
  ["订阅已在其他窗口更新，可重试刷新。", "Subscription was already refreshed"],
  ["订阅请求超时，请重试。", "Subscription request timed out"],
  ["订阅设置已更改，请核对后重试。", "Personal subscription settings changed"],
  ["需要旗舰版授权。", "An Ultimate license is required.", "LICENSE_ULTIMATE_REQUIRED"],
  ["请填写至少一个订阅地址", "Enter at least one subscription URL", "at least one subscription URL is required"],
  ["用户账号已变更，请关闭后重新打开管理窗口", "The member account changed. Close and reopen this dialog", "Member account changed"],
  [
    "订阅下载中断",
    "The subscription download was interrupted",
    "subscription download interrupted",
  ],
  [
    "订阅内容太大",
    "The subscription is too large",
    "subscription is too large",
  ],
  [
    "订阅内容须为 UTF-8 编码",
    "Use UTF-8 for the subscription",
    "invalid subscription encoding",
  ],
  [
    "Base58 订阅无效",
    "Invalid Base58 subscription",
    "invalid Base58 subscription",
  ],
  [
    "Base58 订阅过大，请使用 JSON",
    "This Base58 subscription is too large. Use JSON instead.",
    "Base58 subscription is too large; serve it as JSON",
  ],
  ["订阅 JSON 无效", "Invalid subscription JSON", "invalid subscription JSON"],
  [
    "订阅缺少媒体配置",
    "The subscription contains no media sources",
    "subscription has no media configuration",
  ],
  [
    "订阅须为 JSON 对象",
    "The subscription must be a JSON object",
    "expected a subscription object",
  ],
  [
    "源标识缺失或重复",
    "The source key is missing or already in use",
    "source key already exists or is missing",
  ],
  ["缓存类型无效", "Invalid cache type", "无效的缓存类型"],
  [
    "搜索接口返回错误",
    "The search provider returned an error",
    "上游搜索接口返回错误",
  ],
  [
    "媒体服务器请求失败",
    "The media server did not respond",
    "Media server request failed",
  ],
  ["操作失败", "Operation failed"],
  ["服务器返回的数据无效，请重试", "Invalid server response"],
  ["请求已取消", "Request cancelled"],
  [
    "无法连接服务器，请检查网络",
    "Check your connection and try again",
    "Failed to fetch",
    "Load failed",
    "NetworkError when attempting to fetch resource.",
    "Network request failed",
  ],
];

const statuses: Record<number, Pair> = {
  400: ["请检查输入内容后重试", "Check your entries and try again"],
  401: ["请重新登录", "Sign in again"],
  403: ["需要更高权限", "You do not have access to this action"],
  404: ["找不到请求的内容", "The requested item was not found"],
  408: ["请求超时，请重试", "The request timed out. Try again."],
  409: [
    "内容已更改，请刷新后重试",
    "The item has changed. Refresh it and try again.",
  ],
  410: ["内容已过期，请重新打开", "This item has expired. Open it again."],
  413: ["提交的数据过大", "The submitted data is too large"],
  429: ["请求过于频繁，请稍后重试", "Too many requests. Try again later."],
  500: ["服务器处理请求失败", "The server could not complete the request"],
  502: ["上游服务暂时不可用", "The provider is unavailable"],
  503: ["服务繁忙，请稍后重试", "The service is busy. Try again later."],
};
statuses[412] = statuses[409];
statuses[422] = statuses[400];
statuses[504] = statuses[408];
const lookup = new Map<string, Pair>();
for (const [zh, en, ...aliases] of [...pairs, ...Object.values(statuses)]) {
  for (const value of [zh, en, ...aliases]) lookup.set(value, [zh, en]);
}
lookup.set("Unauthorized", statuses[401]);
lookup.set("Forbidden", statuses[403]);
lookup.set("Internal server error", statuses[500]);

function knownMessage(raw: string): string | undefined {
  const pair = lookup.get(raw);
  if (pair) return text(...pair);
  const feed = /^subscription (\d+): (.+)$/.exec(raw);
  if (feed) {
    const detail = knownMessage(feed[2]);
    return text(
      `第 ${feed[1]} 个订阅读取失败。${detail ?? ""}`,
      `Could not read subscription ${feed[1]}. ${detail ?? ""}`,
    ).trim();
  }
  // Preserve the exact configuration key so the owner can locate it in the editor.
  const source =
    /^((?:api_site|lives|live_sources)\..*) (?:needs a source key and an HTTP\(S\) |需要有效的标识和 HTTP\(S\) )(api|url)(?: 地址)?$/.exec(
      raw,
    );
  if (source)
    return text(
      `${source[1]} 需要有效的标识和 HTTP(S) ${source[2]} 地址`,
      `${source[1]} needs a source key and an HTTP(S) ${source[2]}`,
    );
  const kind =
    /^([\w.]+) (?:must be an? |必须是)(array|object|数组|对象)$/.exec(raw);
  if (kind) {
    const array = kind[2] === "array" || kind[2] === "数组";
    return text(
      `${kind[1]} 必须是${array ? "数组" : "对象"}`,
      `${kind[1]} must be an ${array ? "array" : "object"}`,
    );
  }
  const count =
    /^too many (\w+) entries$/i.exec(raw)?.[1] ??
    /^(\w+) 的条目过多$/.exec(raw)?.[1];
  if (count) return text(`${count} 的条目过多`, `Too many ${count} entries`);
  const missing = /^(?:缺少 |missing )([\w.+-]+)$/i.exec(raw);
  if (missing) return text(`缺少 ${missing[1]}`, `Missing ${missing[1]}`);
  const invalid =
    /^(?:无效的|Invalid) (loginTime|movieKey|save_time|source\+id|timestamp|watchTime)$/.exec(
      raw,
    );
  if (invalid) return text(`无效的 ${invalid[1]}`, `Invalid ${invalid[1]}`);
  const request = /^(?:请求失败|Request failed) \((\d{3})\)$/.exec(raw);
  if (request) {
    const pair = statuses[Number(request[1])];
    return pair
      ? text(...pair)
      : text(`请求失败 (${request[1]})`, `Request failed (${request[1]})`);
  }
}

export function retranslateKnownMessage(raw: string) {
  return knownMessage(raw) ?? raw;
}

export function localizedError(raw: string, status?: number) {
  const translated = knownMessage(raw);
  if (translated) return translated;
  if (status) {
    const pair = statuses[status];
    return pair
      ? text(...pair)
      : text(`请求失败 (${status})`, `Request failed (${status})`);
  }
  return raw;
}
