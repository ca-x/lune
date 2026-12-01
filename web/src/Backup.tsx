import { useRef, useState, type FormEvent } from "react";
import { Download, Upload } from "lucide-react";
import { Button, TextInput, Problem } from "./ui";
import { useText } from "./preferences";
import { client, message } from "./api";
import IdentityDialog from "./IdentityDialog";
import RemoteBackups from "./RemoteBackups";
import { usePluginEnabled } from "./plugins";

export default function Backup() {
  const remote = usePluginEnabled("remote-backup");
  const t = useText();
  const [restore, setRestore] = useState(false),
    [busy, setBusy] = useState(false);
  const [error, setError] = useState(""),
    [notice, setNotice] = useState("");
  const lock = useRef(false);
  async function run(e: FormEvent<HTMLFormElement>, importing: boolean) {
    e.preventDefault();
    if (lock.current) return;
    lock.current = true;
    const form = e.currentTarget,
      data = new FormData(form);
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const res = await fetch(
        `/api/admin/data_migration/${importing ? "import" : "export"}`,
        {
          method: "POST",
          credentials: "same-origin",
          body: importing
            ? data
            : JSON.stringify({ password: data.get("password") }),
          headers: importing
            ? undefined
            : { "Content-Type": "application/json" },
        },
      );
      if (!res.ok) {
        const problem = await res.json().catch(() => null);
        throw Error(
          problem?.error ||
            t("操作失败，请重试。", "The request failed. Try again."),
        );
      }
      if (importing) {
        client.clear();
        window.location.replace("/login");
        return;
      }
      const href = URL.createObjectURL(await res.blob()),
        a = document.createElement("a");
      a.href = href;
      a.download = `lune-${new Date().toISOString().slice(0, 10)}.backup`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(href), 60_000);
      setNotice(t("备份已下载", "Backup downloaded"));
      form.reset();
    } catch (err) {
      setError(message(err));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }
  function dismiss() {
    setRestore(false);
    setError("");
  }
  return (
    <section className="identity-backup admin-section">
      <section className="identity-block">
        <h2>{t("导出备份", "Export a backup")}</h2>
        <p>
          {t(
            "下载站点数据的加密副本。请保存好密码，恢复时需要使用它。",
            "Download an encrypted copy of your site data. Keep the password for when you restore it.",
          )}
        </p>
        <form className="identity-export" onSubmit={(e) => run(e, false)}>
          <label>
            {t("加密密码", "Encryption password")}
            <TextInput
              type="password"
              name="password"
              required
              autoComplete="new-password"
            />
          </label>
          <Button className="primary" type="submit" disabled={busy}>
            <Download size={16} aria-hidden />
            {busy && !restore
              ? t("正在导出…", "Exporting…")
              : t("下载备份", "Download backup")}
          </Button>
        </form>
        {!restore && error && <Problem>{error}</Problem>}
        {notice && <p role="status">{notice}</p>}
      </section>
      <section className="identity-block">
        <h2>{t("恢复站点数据", "Restore site data")}</h2>
        <p>
          {t(
            "使用已有备份替换当前数据。恢复后，所有账号都需要重新登录。",
            "Replace the current data with a backup. Everyone will need to sign in again.",
          )}
        </p>
        <Button
          className="secondary"
          disabled={busy}
          onPress={() => {
            setError("");
            setNotice("");
            setRestore(true);
          }}
        >
          <Upload size={16} aria-hidden />
          {t("选择备份文件", "Choose a backup")}
        </Button>
      </section>
      {remote === true && <RemoteBackups />}
      {restore && (
        <IdentityDialog
          title={t("恢复备份", "Restore a backup")}
          onDismiss={dismiss}
          busy={busy}
        >
          <form onSubmit={(e) => run(e, true)}>
            <label>
              {t("备份文件", "Backup file")}
              <input type="file" required name="file" />
            </label>
            <label>
              {t("解密密码", "Decryption password")}
              <TextInput
                type="password"
                name="password"
                required
                autoComplete="off"
              />
            </label>
            <label className="identity-check">
              <input type="checkbox" required />
              {t(
                "我确认替换当前站点数据，并让所有账号退出登录。",
                "Replace the current site data and sign everyone out.",
              )}
            </label>
            {error && <Problem>{error}</Problem>}
            <footer>
              <Button className="secondary" onPress={dismiss} disabled={busy}>
                {t("取消", "Cancel")}
              </Button>
              <Button type="submit" className="identity-danger" disabled={busy}>
                {busy
                  ? t("正在恢复…", "Restoring…")
                  : t("替换并恢复", "Replace and restore")}
              </Button>
            </footer>
          </form>
        </IdentityDialog>
      )}
    </section>
  );
}
