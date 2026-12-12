import { useState } from "react";
import { Link } from "react-router-dom";
import { ArrowUpRight, RotateCcw } from "lucide-react";
import PluginPage from "./PluginPage";
import { usePlugins } from "./plugins";
import { customAddress, modes, useProviderRoutes, type Group } from "./providerRoutes";
import { useText } from "./preferences";
import "./local-routes.css";

function RouteField({ group, announce }: {
  group: Group;
  announce: (status: "saved" | "error") => void;
}) {
  const t = useText();
  const routes = useProviderRoutes();
  const { list } = usePlugins();
  const id = group.replace(/(Data|Image)$/, suffix => `-${suffix.toLowerCase()}`);
  const plugin = list.data?.plugins.find(item => item.id === id);
  const provider = group.startsWith("douban") ? t("豆瓣", "Douban") : "Bangumi";
  const title = group.endsWith("Image")
    ? t(`${provider}图片代理`, `${provider} image proxy`)
    : t(`${provider}数据代理`, `${provider} data proxy`);
  const site = routes.site[group];
  const choice = routes.choices[group];
  async function invoke(method: string, params: unknown) {
    if (method !== "route.save" || !plugin?.enabled) throw new Error("Route unavailable");
    let next;
    if (params !== null) {
      if (!params || typeof params !== "object" || !("mode" in params) || typeof params.mode !== "string" ||
          !(modes[group].includes(params.mode) || params.mode === site)) throw new Error("Invalid route");
      if (params.mode === "custom") {
        const address = "address" in params && typeof params.address === "string" && customAddress(params.address, group);
        if (!address) return { invalid: true };
        next = { mode: params.mode, address };
      } else next = { mode: params.mode };
    }
    try {
      routes.save(group, next);
      announce("saved");
    } catch {
      announce("error");
      throw new Error("Local storage unavailable");
    }
  }
  return <section className="local-route-field" data-group={group} aria-label={title}>
    {plugin?.enabled && plugin.page ? <PluginPage plugin={plugin} user={routes.username} title={title}
      state={{ group, site, choice, modes: modes[group] }} onCall={invoke} /> : <>
      <strong>{title}</strong>
      <p className="local-route-official">
        {plugin?.enabled === false
          ? t("加速插件已关闭，当前使用官方直连。", "Acceleration is off. Using the official route.")
          : t("正在使用官方直连，尚未确认加速状态。", "Using the official route until acceleration is confirmed.")}{" "}
        <Link className="text-action" to="/plugins">{t("管理插件", "Manage plugins")}</Link>
      </p>
    </>}
  </section>;
}

export default function LocalRoutes() {
  const t = useText(), routes = useProviderRoutes();
  const [status, setStatus] = useState<"saved" | "reset" | "error">();
  const [reset, setReset] = useState(0);
  return (
    <section className="local-routes" aria-labelledby="routes-heading">
      <header>
        <div>
          <h2 id="routes-heading">{t("数据与图片线路", "Data and image routes")}</h2>
          <p>{t("仅用于当前账号和浏览器，可分别调整发现内容和海报的加载方式。",
            "Choose how Discover loads listings and posters for this account in this browser.")}</p>
        </div>
        <button className="secondary" onClick={() => {
          try {
            routes.save();
            setReset(n => n + 1);
            setStatus("reset");
          } catch {
            setStatus("error");
          }
        }}>
          <RotateCcw size={16} aria-hidden />
          {t("恢复默认", "Restore defaults")}
        </button>
      </header>
      {(["douban", "bangumi"] as const).map(provider => (
        <section key={provider} className="local-route-provider">
          <header>
            <h3>{provider === "douban" ? t("豆瓣", "Douban") : "Bangumi"}</h3>
            <Link className="text-action" to={`/discover?provider=${provider}`}>
              {t("前往发现", "Open in Discover")}
              <ArrowUpRight size={15} aria-hidden />
            </Link>
          </header>
          <div className="local-route-grid">
            {(["Data", "Image"] as const).map(kind => (
              <RouteField key={`${kind}:${reset}`} group={`${provider}${kind}`} announce={setStatus} />
            ))}
          </div>
        </section>
      ))}
      <p role="status">
        {status === "saved" ? t("已保存本机线路。", "Route saved on this device.")
          : status === "reset" ? t("四组线路已跟随站点默认设置。", "All four routes now follow the site defaults.")
          : status === "error" ? t("浏览器无法保存设置，请检查本地存储权限。", "Your browser could not save the change. Check local storage permissions.") : ""}
      </p>
    </section>
  );
}
