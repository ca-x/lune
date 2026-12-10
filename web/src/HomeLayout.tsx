import { useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Settings2 } from "lucide-react";
import { Link } from "react-router-dom";
import { api, client, message, query, type Session } from "./api";
import { cloudDriveDestination, cloudDriveNames, useCloudDriveChannels } from "./cloudDriveChannels";
import { HomeSectionChoices } from "./HomeSectionChoices";
import IdentityDialog from "./IdentityDialog";
import { usePluginEnabled, usePlugins } from "./plugins";
import { useText } from "./preferences";
import { Button, Problem } from "./ui";
import "./home-douban.css";

const labels = {
  spotlight: ["片库焦点海报", "Featured posters"],
  douban: ["豆瓣推荐", "Douban picks"],
  continue: ["继续观看", "Continue watching"],
  collections: ["自定义分类", "Custom collections"],
  catalog: ["影视片源", "Video sources"],
} as const;
export type HomeSection = keyof typeof labels;
export const defaultHomeLayout = Object.keys(labels) as HomeSection[];
type Layout = { sections: HomeSection[]; defaults: HomeSection[] };
const endpoint = "/api/home/layout";
const keyFor = (user: string) => [endpoint, user];
const urlFor = (user: string) => query(endpoint, { expectedUser: user });

export function useHomeLayout(home: boolean) {
  const { user } = usePlugins();
  const layout = useQuery({
    queryKey: keyFor(user),
    queryFn: ({ signal }) => api<Layout>(urlFor(user), { signal }),
    enabled: home,
    retry: false,
    refetchOnWindowFocus: true,
  });
  return { user, layout };
}

export function HomeLayoutControls({
  user,
  layout,
  retry,
}: {
  user: string;
  layout?: Layout;
  retry?: () => void;
}) {
  const t = useText();
  const nas = usePluginEnabled("nas-library");
  const channels = useCloudDriveChannels().filter(({ accounts }) => accounts.length > 0);
  const [draft, setDraft] = useState<HomeSection[]>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const saving = useRef(false);
  function close() {
    setDraft(undefined);
    setError("");
  }
  async function save(reset = false) {
    if (saving.current || !draft) return;
    saving.current = true;
    setBusy(true);
    setError("");
    try {
      const data = await api<Layout>(urlFor(user), {
        method: "PUT",
        body: JSON.stringify(reset ? { reset: true } : { sections: draft }),
      });
      if (client.getQueryData<Session>(["/api/session"])?.username === user) {
        await client.cancelQueries({ queryKey: keyFor(user), exact: true });
        client.setQueryData(keyFor(user), data);
        close();
      }
    } catch (err) {
      setError(message(err));
    } finally {
      saving.current = false;
      setBusy(false);
    }
  }
  const title = t("自定义首页", "Customize home");
  return (
    <>
      <div className="library-layout-toolbar">
        {(nas || channels.length > 0) && <nav className="library-destinations" aria-label={t("我的影库", "My libraries")}>
          {nas && <Link to="/nas">{t("局域网媒体库", "NAS library")}</Link>}
          {channels.map(({ kind, accounts }) => (
            <Link className="library-cloud-channel" key={kind} to={cloudDriveDestination(kind)}>
              <span>{t(...cloudDriveNames[kind])}</span>
              <span>{t(`${accounts.length} 个账号`, accounts.length === 1 ? "1 account" : `${accounts.length} accounts`)}</span>
            </Link>
          ))}
        </nav>}
        <Button
          className="secondary library-layout-button"
          aria-label={title}
          aria-haspopup="dialog"
          disabled={!layout}
          onPress={() => setDraft(layout?.sections)}
        >
          <Settings2 size={16} aria-hidden />
          <span className="library-layout-label">{title}</span>
        </Button>
      </div>
      {retry && (
        <Problem retry={retry}>
          {t(
            "无法读取首页布局，暂时显示默认分区。",
            "Could not load your home layout. The default sections are shown.",
          )}
        </Problem>
      )}
      {draft && (
        <IdentityDialog title={title} busy={busy} onDismiss={close}>
          <fieldset
            className="douban-editor"
            aria-label={t(
              "显示及排列首页分区",
              "Show and arrange home sections",
            )}
            disabled={busy}
          >
            <HomeSectionChoices
              items={defaultHomeLayout}
              selected={draft}
              label={(id) => t(labels[id][0], labels[id][1])}
              change={setDraft}
            />
            {error && <Problem>{error}</Problem>}
            <div className="douban-actions">
              <Button className="primary" onPress={() => void save()}>
                {t("保存", "Save")}
              </Button>
              <Button className="secondary" onPress={() => void save(true)}>
                {t("恢复默认", "Restore defaults")}
              </Button>
              <Button className="secondary" onPress={close}>
                {t("取消", "Cancel")}
              </Button>
            </div>
          </fieldset>
        </IdentityDialog>
      )}
    </>
  );
}
