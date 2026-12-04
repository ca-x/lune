import { useId, useState, type FormEvent } from "react";
import { Link } from "react-router-dom";
import { ArrowUpRight, RotateCcw } from "lucide-react";
import {
  customAddress,
  modes,
  useProviderRoutes,
  type Group,
} from "./providerRoutes";
import { useText } from "./preferences";
import "./local-routes.css";

type Text = (zh: string, en: string) => string;
function routeName(group: Group, mode: string, t: Text) {
  const image = group.endsWith("Image");
  switch (mode) {
    case "auto":
      return t("自动（失败时换线）", "Automatic (switch on failure)");
    case "direct":
      if (group === "bangumiData")
        return t(
          "服务端转发（Bangumi 官方 API）",
          "Server relay · official Bangumi API",
        );
      return image
        ? t("直连（浏览器请求原图）", "Direct · browser loads the image")
        : t("直连（服务器请求豆瓣）", "Direct · server connects to Douban");
    case "server":
      return image
        ? t(
            "服务器代理（由服务器请求图片）",
            "Server proxy · server loads the image",
          )
        : t(
            "服务端转发（Bangumi 官方 API）",
            "Server relay · official Bangumi API",
          );
    case "cors-proxy-zwei":
      return "Cors Proxy By Zwei";
    case "cmliussss-cdn-tencent":
      return t(
        "豆瓣 CDN By CMLiussss（腾讯云）",
        "CMLiussss CDN · Tencent Cloud",
      );
    case "cmliussss-cdn-ali":
      return t(
        "豆瓣 CDN By CMLiussss（阿里云）",
        "CMLiussss CDN · Alibaba Cloud",
      );
    case "cmliussss-unified":
      return t(
        "豆瓣 CDN By CMLiussss（统一域名）",
        "CMLiussss CDN · Unified domain",
      );
    case "img3":
      return t("豆瓣官方精品 CDN（阿里云）", "Douban img3 CDN · Alibaba Cloud");
    case "baidu":
      return t("百度图片代理", "Baidu image proxy");
    case "cmliussss":
      return image
        ? t("Bangumi 图片 CDN By CMLiussss", "Bangumi image CDN by CMLiussss")
        : t(
            "Bangumi 反代 By CMLiussss（解决服务器被墙）",
            "Bangumi reverse proxy by CMLiussss",
          );
    case "corsapi":
      return t("Cloudflare Worker 代理 By Smone", "Cloudflare Worker by Smone");
    case "sakura":
      return t("桜色镜像站（bangumi.lol）", "Sakura mirror · bangumi.lol");
    case "cors-anywhere":
      return "Cors Anywhere";
    default:
      return t("自定义代理", "Custom proxy");
  }
}
function RouteField({
  group,
  announce,
}: {
  group: Group;
  announce: (status: "saved" | "error") => void;
}) {
  const t = useText(),
    routes = useProviderRoutes(),
    id = useId();
  const image = group.endsWith("Image"),
    bangumi = group.startsWith("bangumi");
  const provider = bangumi ? "Bangumi" : t("豆瓣", "Douban");
  const label = image
    ? t(`${provider}图片代理`, `${provider} image proxy`)
    : t(`${provider}数据代理`, `${provider} data proxy`);
  const choice = routes.choices[group],
    site = routes.site[group];
  const [editing, setEditing] = useState(false),
    [address, setAddress] = useState(choice?.address || ""),
    [invalid, setInvalid] = useState(false);
  const mode = editing ? "custom" : choice?.mode || site;
  const autoHint = mode === "auto" && routes.acceleration[group] === true;
  function save(mode?: string, url?: string) {
    try {
      routes.save(
        group,
        mode ? { mode, ...(url ? { address: url } : {}) } : undefined,
      );
      setEditing(false);
      setInvalid(false);
      announce("saved");
    } catch {
      announce("error");
    }
  }
  function edit() {
    setAddress(choice?.address || "");
    setEditing(true);
    setInvalid(false);
  }
  function submit(e: FormEvent) {
    e.preventDefault();
    const url = customAddress(address, group);
    if (!url) {
      setInvalid(true);
      return;
    }
    save("custom", url);
  }
  return (
    <section className="local-route-field" aria-labelledby={id}>
      <div className="local-route-title">
        <label id={id} htmlFor={`${id}-mode`}>
          {label}
        </label>
        <span>
          {choice
            ? t("个人线路", "Personal route")
            : t("站点默认", "Site default")}
        </span>
      </div>
      {routes.acceleration[group] !== true && (
        <p className="local-route-official">
          {routes.acceleration[group] === false
            ? t(
                "加速插件已关闭，当前使用官方直连。",
                "Acceleration is off. Using the official route.",
              )
            : t(
                "正在使用官方直连，尚未确认加速状态。",
                "Using the official route until acceleration is confirmed.",
              )}{" "}
          <Link className="text-action" to="/plugins">
            {t("管理插件", "Manage plugins")}
          </Link>
        </p>
      )}
      <select
        id={`${id}-mode`}
        name={group}
        value={mode}
        aria-describedby={autoHint ? `${id}-auto` : undefined}
        onChange={(e) =>
          e.target.value === "custom" ? edit() : save(e.target.value)
        }
      >
        {!modes[group].includes(mode) && (
          <option value={mode}>{routeName(group, mode, t)}</option>
        )}
        {modes[group].map((value) => (
          <option key={value} value={value}>
            {routeName(group, value, t)}
          </option>
        ))}
      </select>
      {autoHint && (
        <small id={`${id}-auto`}>
          {image
            ? t(
                `服务器优先加载${provider}原图，线路暂时不可用或图片无效时尝试备用线路。`,
                `The server loads the original ${provider} image first and tries backup routes if the route is temporarily unavailable or the image is invalid.`,
              )
            : t(
                `优先连接${provider}官方，线路暂时不可用或响应无效时尝试备用线路。`,
                `Connect to ${provider} first and try backup routes if the route is temporarily unavailable or the response is invalid.`,
              )}
        </small>
      )}
      {editing ? (
        <form onSubmit={submit} noValidate>
          <label htmlFor={`${id}-url`}>
            {group === "bangumiData"
              ? t("API 基地址", "API base URL")
              : t("代理前缀", "Proxy prefix")}
          </label>
          <input
            id={`${id}-url`}
            type="url"
            autoFocus
            dir="ltr"
            autoCapitalize="none"
            spellCheck={false}
            autoComplete="off"
            value={address}
            aria-invalid={invalid}
            aria-describedby={`${id}-hint`}
            placeholder={
              group === "bangumiData"
                ? "https://proxy.example/api"
                : "https://proxy.example/?url="
            }
            onChange={(e) => {
              setAddress(e.target.value);
              setInvalid(false);
            }}
          />
          <small id={`${id}-hint`}>
            {group === "bangumiData"
              ? t(
                  "使用兼容 Bangumi 的 API 基地址，或以 ?url= 结尾的代理前缀。",
                  "Enter a Bangumi API base URL or a proxy prefix ending in ?url=.",
                )
              : t(
                  "浏览器会在前缀后拼接编码后的原始网址。",
                  "Your browser appends the encoded original URL to this prefix.",
                )}
          </small>
          {invalid && (
            <p role="alert">
              {t(
                "请输入其他站点的 HTTPS 地址，移除登录信息和片段。本机调试可用 HTTP。",
                "Enter an HTTPS URL on a different origin without login details or a fragment. Localhost also supports HTTP.",
              )}
            </p>
          )}
          <div className="local-route-actions">
            <button type="submit" className="primary">
              {t("保存地址", "Save address")}
            </button>
            <button
              type="button"
              className="secondary"
              onClick={() => setEditing(false)}
            >
              {t("取消", "Cancel")}
            </button>
          </div>
        </form>
      ) : (
        <div className="local-route-actions">
          {mode === "custom" && (
            <button type="button" className="text-action" onClick={edit}>
              {choice
                ? t("编辑地址", "Edit address")
                : t("使用个人地址", "Use a personal address")}
            </button>
          )}
          {!choice && mode !== "custom" && (
            <button
              type="button"
              className="text-action"
              onClick={() => save(mode)}
            >
              {t("固定此线路", "Use only this route")}
            </button>
          )}
          {choice && (
            <button
              type="button"
              className="text-action"
              onClick={() => save()}
            >
              {t("跟随站点", "Use site default")}
            </button>
          )}
        </div>
      )}
    </section>
  );
}
export default function LocalRoutes() {
  const t = useText(),
    routes = useProviderRoutes();
  const [status, setStatus] = useState<"saved" | "reset" | "error">(),
    [reset, setReset] = useState(0);
  return (
    <section className="local-routes" aria-labelledby="routes-heading">
      <header>
        <div>
          <h2 id="routes-heading">
            {t("数据与图片线路", "Data and image routes")}
          </h2>
          <p>
            {t(
              "仅用于当前账号和浏览器，可分别调整发现内容和海报的加载方式。",
              "Choose how Discover loads listings and posters for this account in this browser.",
            )}
          </p>
        </div>
        <button
          className="secondary"
          onClick={() => {
            try {
              routes.save();
              setReset((n) => n + 1);
              setStatus("reset");
            } catch {
              setStatus("error");
            }
          }}
        >
          <RotateCcw size={16} aria-hidden />
          {t("恢复默认", "Restore defaults")}
        </button>
      </header>
      {(["douban", "bangumi"] as const).map((p) => (
        <section key={p} className="local-route-provider">
          <header>
            <h3>{p === "douban" ? t("豆瓣", "Douban") : "Bangumi"}</h3>
            <Link className="text-action" to={`/discover?provider=${p}`}>
              {t("前往发现", "Open in Discover")}
              <ArrowUpRight size={15} aria-hidden />
            </Link>
          </header>
          <div className="local-route-grid">
            {(["Data", "Image"] as const).map((k) => {
              const g = `${p}${k}` as Group;
              return (
                <RouteField
                  key={`${g}:${reset}`}
                  group={g}
                  announce={setStatus}
                />
              );
            })}
          </div>
        </section>
      ))}
      <p role="status">
        {status === "saved"
          ? t("已保存本机线路。", "Route saved on this device.")
          : status === "reset"
            ? t(
                "四组线路已跟随站点默认设置。",
                "All four routes now follow the site defaults.",
              )
            : status === "error"
              ? t(
                  "浏览器无法保存设置，请检查本地存储权限。",
                  "Your browser could not save the change. Check local storage permissions.",
                )
              : ""}
      </p>
    </section>
  );
}
