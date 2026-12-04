import IdentityDialog from "./IdentityDialog";
import { useId, useRef, useState } from "react";
import { Checkbox, CheckboxGroup, Label } from "react-aria-components";
import { Check } from "lucide-react";
import {
  ApiError,
  api,
  client,
  message,
  post,
  useApi,
  type Session,
  type Site,
} from "./api";
import { useText } from "./preferences";
import { refreshPluginCatalog } from "./plugins";
import { ListSkeleton } from "./ListSkeleton";
import { Button, Problem, TextInput, Waiting } from "./ui";

const USERS = "/api/admin/user";
const CONFIG = "/api/admin/config_file";
const SITE = "/api/server-config";
const SOURCES = "/api/admin/playback-sources";

type Rules = {
  enabledApis?: string[];
  enabledEmbySources?: string[];
  showAdultContent?: boolean;
};
type Group = Rules & { name: string };
type Member = Rules & {
  username: string;
  loginName: string;
  role: string;
  banned: boolean;
  tags?: string[];
  sourceRulesRevision: string;
};
type Directory = { users: Member[]; tags: Group[] };
type Option = {
  key: string;
  name: string;
  disabled?: boolean;
  adult?: boolean;
  detail?: string;
};
type Sources = { cms: Option[]; emby: Option[] };
type SourceKeys = { cms: string[]; emby: string[] };
type Config = {
  UserConfig?: Record<string, unknown>;
  SiteConfig?: { DefaultUserTags?: string[] };
};
type T = ReturnType<typeof useText>;
type Save = (
  write: () => Promise<unknown>,
  success: string,
  reportError?: (reason: string) => void,
) => Promise<boolean>;

function manageable(me: Session, user: Member) {
  return (
    me.username !== user.username &&
    (user.role === "user" || (me.role === "owner" && user.role === "admin"))
  );
}
function canEditRules(me: Session, user: Member) {
  return (
    manageable(me, user) ||
    (me.role === "owner" && user.role === "owner" && me.username === user.username)
  );
}
function same(a?: string[], b?: string[]) {
  return (
    JSON.stringify([...(a ?? [])].sort()) ===
    JSON.stringify([...(b ?? [])].sort())
  );
}
function sameRules(a: Rules, b: Rules) {
  return (
    a.showAdultContent === b.showAdultContent &&
    same(a.enabledApis, b.enabledApis) &&
    same(a.enabledEmbySources, b.enabledEmbySources)
  );
}
function sourceKeys(rules?: Rules): SourceKeys {
  return { cms: rules?.enabledApis ?? [], emby: rules?.enabledEmbySources ?? [] };
}
function changed(t: T) {
  return Error(
    t(
      "设置已更改，请核对最新值后重试。",
      "Settings changed. Review the latest values and try again.",
    ),
  );
}
async function currentMember(
  me: Session,
  name: string,
  t: T,
  allowed = manageable,
) {
  const { users } = await api<Directory>(USERS);
  const user = users.find((u) => u.username === name && allowed(me, u));
  if (!user) throw changed(t);
  return user;
}

function Choice({
  value,
  label,
  detail,
}: {
  value: string;
  label: string;
  detail?: string;
}) {
  const description = useId();
  return (
    <Checkbox
      className="perm-choice"
      value={value}
      aria-label={label}
      aria-describedby={detail ? description : undefined}
    >
      {({ isSelected }) => (
        <>
          <span aria-hidden="true" className="perm-box">
            {isSelected && <Check size={14} />}
          </span>
          <span>
            {label}
            {detail && <small id={description}>{detail}</small>}
          </span>
        </>
      )}
    </Checkbox>
  );
}

function Choices({
  label,
  options,
  selected,
  saved,
  onChange,
  hint,
}: {
  label: string;
  options: Option[];
  selected: string[];
  saved?: string[];
  onChange: (keys: string[]) => void;
  hint: string;
}) {
  const t = useText(),
    description = useId(),
    [filter, setFilter] = useState("");
  // Keep legacy or currently unavailable keys editable. A filtered list is never the save payload.
  const known = new Set(options.map((o) => o.key));
  const rows: Option[] = [
    ...options,
    ...(saved ?? [])
      .filter((k) => !known.has(k))
      .map((key) => ({
        key,
        name: t("已保存的标识", "Saved key"),
        disabled: false,
      })),
  ];
  const searchable = rows.length > 8;
  const term = searchable ? filter.trim().toLocaleLowerCase() : "";
  const visible = rows.filter((o) =>
    `${o.name} ${o.key}`.toLocaleLowerCase().includes(term),
  );
  return (
    <div className="perm-field">
      {searchable && (
        <label>
          {t("筛选", "Filter")} · {label}
          <TextInput
            type="search"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
          />
        </label>
      )}
      <CheckboxGroup
        className="perm-choices"
        aria-describedby={description}
        value={selected}
        onChange={onChange}
      >
        <Label>{label}</Label>
        {visible.map(({ key, name, disabled, adult, detail }) => (
          <Choice
            key={key}
            value={key}
            detail={adult ? t("成人内容 · 18+", "Adult content · 18+") : detail}
            label={`${name === key ? key : `${name} · ${key}`}${disabled ? t("（已停用）", " (disabled)") : ""}`}
          />
        ))}
      </CheckboxGroup>
      {!visible.length && (
        <small>
          {term
            ? t("无匹配项", "No matches")
            : t("暂无可选项", "No options available")}
        </small>
      )}
      <small id={description}>{hint}</small>
    </div>
  );
}

type Adult = "inherit" | "allow" | "hide";
function adultValue(rules: Rules): Adult {
  return rules.showAdultContent == null
    ? "inherit"
    : rules.showAdultContent
      ? "allow"
      : "hide";
}
function RuleFields({
  sources,
  keys,
  setKeys,
  saved,
  adult,
  setAdult,
  group,
}: {
  sources: Sources;
  keys: SourceKeys;
  saved: SourceKeys;
  setKeys: (v: SourceKeys) => void;
  adult: Adult;
  setAdult: (v: Adult) => void;
  group?: boolean;
}) {
  const t = useText();
  const hint = group
    ? t("成员继承各组该类别所选源的并集。各组均留空时，此类别不设组限制。", "Members inherit the combined selections for this category. An empty selection adds no restriction.")
    : t("勾选后只开放该类别的所选源。清空勾选可恢复继承。", "Select the sources available in this category. Clear the selection to inherit group access.");
  return (
    <>
      <label>
        {t("成人内容", "Adult content")}
        <select
          value={adult}
          onChange={(e) => setAdult(e.target.value as Adult)}
        >
          <option value="inherit">
              {group
                ? t("继承站点设置", "Use site setting")
                : t("继承用户组或站点设置", "Use group or site setting")}
          </option>
          <option value="hide">{t("隐藏", "Hide")}</option>
          <option value="allow">{t("允许", "Allow")}</option>
        </select>
      </label>
      {(["cms", "emby"] as const).map((kind) =>
        (sources[kind].length > 0 || saved[kind].length > 0) && (
          <Choices
            key={kind}
            label={kind === "cms" ? t("CMS 播放源", "CMS playback sources") : t("Emby 服务器", "Emby servers")}
            options={sources[kind]}
            selected={keys[kind]}
            saved={saved[kind]}
            onChange={(value) => setKeys({ ...keys, [kind]: value })}
            hint={hint}
          />
        ),
      )}
    </>
  );
}

function MemberRules({
  user,
  me,
  sources,
  save,
}: {
  user: Member;
  me: Session;
  sources: Sources;
  save: Save;
}) {
  const t = useText(),
    [keys, setKeys] = useState(() => sourceKeys(user)),
    [adult, setAdult] = useState(adultValue(user));
  const dirty = !same(keys.cms, user.enabledApis) ||
    !same(keys.emby, user.enabledEmbySources) || adult !== adultValue(user);
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        if (!dirty) return;
        void save(
          () => post(USERS, {
            action: "updateUserApis",
            expectedUser: me.username,
            targetUsername: user.username,
            expectedRulesRevision: user.sourceRulesRevision,
            enabledApis: keys.cms,
            ...(same(keys.emby, user.enabledEmbySources) ? {} : { enabledEmbySources: keys.emby }),
            ...(adult !== adultValue(user)
              ? { showAdultContent: adult === "inherit" ? null : adult === "allow" }
              : {}),
          }),
          t("已保存来源与内容规则", "Source and content rules saved"),
        );
      }}
    >
      <RuleFields
        sources={sources}
        keys={keys}
        setKeys={setKeys}
        saved={sourceKeys(user)}
        adult={adult}
        setAdult={setAdult}
      />
      <Button type="submit" className="secondary" disabled={!dirty}>
        {t("保存来源与内容", "Save source and content rules")}
      </Button>
    </form>
  );
}

function Memberships({
  user,
  me,
  groups,
  save,
}: {
  user: Member;
  me: Session;
  groups: Group[];
  save: Save;
}) {
  const t = useText(),
    [tags, setTags] = useState(user.tags ?? []);
  const dirty = !same(tags, user.tags);
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        if (!dirty) return;
        void save(
          async () => {
            const latest = await api<Directory>(USERS);
            const target = latest.users.find(
              (u) => u.username === user.username && canEditRules(me, u),
            );
            if (
              !target ||
              target.role !== user.role ||
              !same(target.tags, user.tags) ||
              tags.some((name) => {
                if (user.tags?.includes(name)) return false;
                const original = groups.find((g) => g.name === name);
                const current = latest.tags.find((g) => g.name === name);
                return !original || !current || !sameRules(original, current);
              })
            )
              throw changed(t);
            return post(USERS, {
              action: "updateUserGroups",
              targetUsername: user.username,
              userGroups: tags,
            });
          },
          t("已保存所属用户组", "Memberships saved"),
        );
      }}
    >
      <Choices
        label={t("所属用户组", "Group membership")}
        options={groups.map((g) => {
          const count = (g.enabledApis?.length ?? 0) + (g.enabledEmbySources?.length ?? 0);
          const sources = count
            ? t(`${count} 个来源`, `${count} source${count === 1 ? "" : "s"}`)
            : t("无来源限制", "No source restriction");
          const adult =
            g.showAdultContent == null
              ? t("成人内容随站点设置", "Site adult setting")
              : g.showAdultContent
                ? t("允许成人内容", "Adult content allowed")
                : t("隐藏成人内容", "Adult content hidden");
          return { key: g.name, name: g.name, detail: `${sources} · ${adult}` };
        })}
        selected={tags}
        saved={user.tags}
        onChange={setTags}
        hint={t(
          "可以加入多个组。取消所有选择将移除此用户的组规则。",
          "A member can belong to several groups. Clearing the selection removes group rules for this member.",
        )}
      />
      <Button type="submit" className="secondary" disabled={!dirty}>
        {t("保存所属组", "Save memberships")}
      </Button>
    </form>
  );
}

function AccountActions({
  user,
  me,
  save,
  busy,
}: {
  user: Member;
  me: Session;
  save: Save;
  busy: boolean;
}) {
  const t = useText(),
    [mode, setMode] = useState<"ban" | "reset" | null>(null),
    [error, setError] = useState("");
  const ban = user.banned
    ? t("解封账号", "Restore account")
    : t("封禁账号", "Suspend account");
  function dismiss() {
    setMode(null);
    setError("");
  }
  return (
    <div className="inline-actions">
      <Button className="secondary" onPress={() => setMode("ban")}>
        {ban}
      </Button>
      {me.role === "owner" && (
        <Button className="secondary" onPress={() => setMode("reset")}>
          {t("重置密码", "Reset password")}
        </Button>
      )}
      {mode && (
        <IdentityDialog
          title={`${mode === "reset" ? t("重置密码", "Reset password") : ban} · ${user.loginName}`}
          onDismiss={dismiss}
          busy={busy}
        >
          <form
            onSubmit={async (e) => {
              e.preventDefault();
              setError("");
              const form = e.currentTarget,
                data = new FormData(form),
                secret = String(data.get("secret") ?? "");
              if (mode === "reset") {
                if (me.role !== "owner") return;
                if (
                  Array.from(secret).length < 6 ||
                  new TextEncoder().encode(secret).length > 1024 ||
                  secret !== data.get("repeat")
                ) {
                  setError(
                    t(
                      "请两次输入相同的新密码，至少 6 个字符且不超过 1024 字节。",
                      "Enter the same new password twice, at least 6 characters and at most 1,024 bytes.",
                    ),
                  );
                  return;
                }
              }
              const ok = await save(
                async () => {
                  const latest = await currentMember(me, user.username, t);
                  if (
                    latest.role !== user.role ||
                    latest.banned !== user.banned
                  )
                    throw changed(t);
                  return post(
                    USERS,
                    mode === "reset"
                      ? {
                          action: "changePassword",
                          targetUsername: user.username,
                          targetPassword: secret,
                        }
                      : {
                          action: user.banned ? "unban" : "ban",
                          targetUsername: user.username,
                        },
                  );
                },
                mode === "reset"
                  ? t("密码已重置", "Password reset")
                  : t("账号状态已更新", "Account status updated"),
                setError,
              );
              if (ok) {
                form.reset();
                setMode(null);
              }
            }}
          >
            <p>
              {mode === "ban" && !user.banned
                ? t(
                    "该账号将立即退出登录，解封前无法再登录。",
                    "This account will be signed out immediately and cannot sign in until restored.",
                  )
                : mode === "ban"
                  ? t(
                      "该账号可以重新登录。",
                      "This account will be able to sign in again.",
                    )
                  : t(
                      "重置后，该账号需使用新密码重新登录。",
                      "This account must sign in again with its new password.",
                    )}
            </p>
            {mode === "reset" && (
              <>
                <label>
                  {t("新密码", "New password")}
                  <TextInput
                    type="password"
                    name="secret"
                    autoComplete="new-password"
                    required
                  />
                </label>
                <label>
                  {t("确认新密码", "Confirm new password")}
                  <TextInput
                    type="password"
                    name="repeat"
                    autoComplete="new-password"
                    required
                  />
                </label>
              </>
            )}
            {error && <Problem>{error}</Problem>}
            <footer>
              <Button className="secondary" onPress={dismiss} disabled={busy}>
                {t("取消", "Cancel")}
              </Button>
              <Button
                type="submit"
                className={
                  mode === "ban" && !user.banned ? "identity-danger" : "primary"
                }
                disabled={busy}
              >
                {mode === "reset"
                  ? t("确认重置", "Confirm reset")
                  : user.banned
                    ? t("确认解封", "Confirm restore")
                    : t("确认封禁", "Confirm suspension")}
              </Button>
            </footer>
          </form>
        </IdentityDialog>
      )}
    </div>
  );
}

function groupMembers(users: Member[], name: string) {
  return users.filter((u) => u.tags?.includes(name)).map((u) => u.username);
}

function GroupEditor({
  group,
  directory,
  sources,
  save,
  busy,
  onSelect,
}: {
  group?: Group;
  directory: Directory;
  sources: Sources;
  save: Save;
  busy: boolean;
  onSelect: (id: string) => void;
}) {
  const t = useText(),
    [name, setName] = useState(group?.name ?? ""),
    [keys, setKeys] = useState(() => sourceKeys(group));
  const [adult, setAdult] = useState<Adult>(group ? adultValue(group) : "hide"),
    [deleting, setDeleting] = useState(false),
    [error, setError] = useState("");
  const id = group?.name ?? name.trim();
  const extended =
    group &&
    Object.keys(group).some(
      (k) => !["name", "enabledApis", "enabledEmbySources", "showAdultContent"].includes(k),
    );
  const duplicate = !group && directory.tags.some((g) => g.name === id);
  const tooLong = new TextEncoder().encode(id).length > 256;
  const members = groupMembers(directory.users, id);
  const dirty = !group || !same(keys.cms, group.enabledApis) ||
    !same(keys.emby, group.enabledEmbySources) || adult !== adultValue(group);
  async function submit(remove: boolean) {
    if (
      !id ||
      duplicate ||
      tooLong ||
      (!remove && (!dirty || extended))
    )
      return;
    const ok = await save(
      async () => {
        const fresh = await api<Directory>(USERS);
        const matches = fresh.tags.filter((g) => g.name === id);
        if (
          group
            ? matches.length !== 1 ||
              JSON.stringify(matches[0]) !== JSON.stringify(group)
            : matches.length > 0
        )
          throw changed(t);
        if (remove) {
          if (!group || !same(members, groupMembers(fresh.users, id)))
            throw changed(t);
          const cfg = await api<Config>(CONFIG, { cache: "no-store" });
          const defaults = cfg.SiteConfig?.DefaultUserTags;
          if (
            defaults != null &&
            (!Array.isArray(defaults) || defaults.includes(id))
          ) {
            throw Error(
              t(
                "请先在站点配置中检查默认用户组并移除此组。",
                "Review the default groups in site configuration and remove this group there first.",
              ),
            );
          }
        }
        return post(USERS, {
          action: "userGroup",
          groupAction: remove ? "delete" : group ? "edit" : "add",
          groupName: id,
          expectedGroup: group,
          ...(!remove && {
            enabledApis: keys.cms,
            ...(same(keys.emby, group?.enabledEmbySources) ? {} : { enabledEmbySources: keys.emby }),
            showAdultContent: adult === "inherit" ? null : adult === "allow",
          }),
        });
      },
      remove
        ? t("已删除用户组", "Group deleted")
        : t("已保存用户组", "Group saved"),
      remove ? setError : undefined,
    );
    if (ok) onSelect(remove ? "" : `group:${id}`);
  }
  return (
    <div className="perm-form">
      {extended ? (
        <p>
          {t(
            "此组含有附加字段，请在站点配置中编辑，以保留这些字段。",
            "Edit this group in site configuration to preserve its additional fields.",
          )}
        </p>
      ) : (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void submit(false);
          }}
        >
          {!group && (
            <label>
              {t("组名", "Group name")}
              <TextInput
                required
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </label>
          )}
          {duplicate && (
            <small role="alert">
              {t("组名已存在。", "This group name already exists.")}
            </small>
          )}
          {tooLong && (
            <small role="alert">
              {t(
                "组名不能超过 256 字节。",
                "Group names may contain up to 256 bytes.",
              )}
            </small>
          )}
          <RuleFields
            sources={sources}
            keys={keys}
            setKeys={setKeys}
            saved={sourceKeys(group)}
            adult={adult}
            setAdult={setAdult}
            group
          />
          <Button
            className="secondary"
            type="submit"
            disabled={
              !id || duplicate || tooLong || !dirty
            }
          >
            {group
              ? t("保存用户组", "Save group")
              : t("创建用户组", "Create group")}
          </Button>
        </form>
      )}
      {group && (
        <Button
          className="text-action perm-delete"
          onPress={() => {
            setError("");
            setDeleting(true);
          }}
        >
          {t("删除用户组", "Delete group")}
        </Button>
      )}
      {deleting && (
        <IdentityDialog
          title={t(`删除用户组「${id}」？`, `Delete group “${id}”?`)}
          onDismiss={() => setDeleting(false)}
          busy={busy}
        >
          <p>
            {t(
              `此组有 ${members.length} 个成员。删除后，这些成员可访问的来源和成人内容可能改变。`,
              `This group has ${members.length} ${members.length === 1 ? "member" : "members"}. Deleting it can change their source and adult content access.`,
            )}
          </p>
          {error && <Problem>{error}</Problem>}
          <footer>
            <Button
              className="secondary"
              disabled={busy}
              onPress={() => setDeleting(false)}
            >
              {t("取消", "Cancel")}
            </Button>
            <Button
              className="identity-danger"
              disabled={busy}
              onPress={() => void submit(true)}
            >
              {t("确认删除用户组", "Confirm group deletion")}
            </Button>
          </footer>
        </IdentityDialog>
      )}
    </div>
  );
}

function Groups({
  directory,
  sources,
  save,
  busy,
}: {
  directory: Directory;
  sources: Sources;
  save: Save;
  busy: boolean;
}) {
  const t = useText(),
    [selected, setSelected] = useState("");
  const group = directory.tags.find((g) => `group:${g.name}` === selected);
  return (
    <section>
      <h2>{t("用户组规则", "Group rules")}</h2>
      <label>
        {t("选择用户组", "Select group")}
        <select
          value={selected === "new" || group ? selected : ""}
          onChange={(e) => setSelected(e.target.value)}
        >
          <option value="">{t("请选择", "Select…")}</option>
          <option value="new">{t("新建用户组", "New group")}</option>
          {directory.tags.map((g) => (
            <option key={g.name} value={`group:${g.name}`}>
              {g.name}
            </option>
          ))}
        </select>
      </label>
      {(selected === "new" || group) && (
        <GroupEditor
          key={JSON.stringify(group) ?? "new"}
          busy={busy}
          group={group}
          directory={directory}
          sources={sources}
          save={save}
          onSelect={setSelected}
        />
      )}
    </section>
  );
}

function Registration({ site, save }: { site: Site; save: Save }) {
  const t = useText(),
    initialAllow = site.AllowRegister ?? true,
    initialInvite = site.RequireInviteCode ?? false;
  const [allow, setAllow] = useState(initialAllow),
    [invite, setInvite] = useState(initialInvite);
  const inviteChanged = allow && invite !== initialInvite;
  const dirty = allow !== initialAllow || inviteChanged;
  return (
    <section>
      <h2>{t("注册与邀请", "Registration and invitations")}</h2>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (!dirty) return;
          void save(
            async () => {
              const response = await fetch(CONFIG, {
                credentials: "same-origin",
                cache: "no-store",
              });
              if (!response.ok)
                throw Error(
                  t(
                    `无法读取站点配置（${response.status}）`,
                    `Could not read site configuration (${response.status})`,
                  ),
                );
              const version = response.headers.get("etag");
              // The complete config may include imported 64-bit integers. Avoid rounding those on a full PUT.
              const cfg: Config = JSON.parse(
                await response.text(),
                (_key, value: unknown) => {
                  if (
                    typeof value === "number" &&
                    (!Number.isFinite(value) ||
                      (Number.isInteger(value) && !Number.isSafeInteger(value)))
                  ) {
                    throw Error(
                      t(
                        "配置中含有浏览器无法精确保留的数值，本次保存已取消。",
                        "The configuration contains a number this browser cannot preserve exactly. Changes were not saved.",
                      ),
                    );
                  }
                  return value;
                },
              );
              if (
                !version ||
                version === "*" ||
                typeof cfg !== "object" ||
                !cfg ||
                Array.isArray(cfg)
              )
                throw changed(t);
              const users = cfg.UserConfig;
              if (
                users !== undefined &&
                (!users || Array.isArray(users) || typeof users !== "object")
              )
                throw changed(t);
              if (
                (users?.AllowRegister ?? true) !== initialAllow ||
                (users?.RequireInviteCode ?? false) !== initialInvite
              )
                throw changed(t);
              await api(CONFIG, {
                method: "PUT",
                headers: { "If-Match": version },
                body: JSON.stringify({
                  ...cfg,
                  UserConfig: {
                    ...users,
                    ...(allow !== initialAllow && { AllowRegister: allow }),
                    ...(inviteChanged && {
                      RequireInviteCode: invite,
                    }),
                  },
                }),
              });
            },
            t("已保存注册设置", "Registration settings saved"),
          );
        }}
      >
        <Toggle
          label={t("开放注册", "Allow registration")}
          checked={allow}
          set={setAllow}
        />
        <Toggle
          label={t("注册需要邀请码", "Require an invitation code")}
          checked={allow ? invite : initialInvite}
          set={setInvite}
          disabled={!allow}
        />
        <Button type="submit" className="secondary" disabled={!dirty}>
          {t("保存注册设置", "Save registration settings")}
        </Button>
      </form>
    </section>
  );
}

function Toggle({
  label,
  checked,
  set,
  disabled,
}: {
  label: string;
  checked: boolean;
  set: (v: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <Checkbox
      className="perm-choice"
      isSelected={checked}
      onChange={set}
      isDisabled={disabled}
    >
      <span aria-hidden="true" className="perm-box">
        {checked && <Check size={14} />}
      </span>
      {label}
    </Checkbox>
  );
}

function validRules(value: Rules) {
  return (
    (value.enabledApis == null || stringList(value.enabledApis)) &&
    (value.enabledEmbySources == null || stringList(value.enabledEmbySources)) &&
    (value.showAdultContent == null ||
      typeof value.showAdultContent === "boolean")
  );
}
function stringList(value: unknown) {
  return (
    Array.isArray(value) &&
    value.every((k) => typeof k === "string") &&
    new Set(value).size === value.length
  );
}
function validDirectory(value: Directory) {
  return (
    Array.isArray(value?.users) &&
    Array.isArray(value.tags) &&
    value.users.every(
      (u) =>
        u &&
        typeof u.username === "string" &&
        typeof u.sourceRulesRevision === "string" &&
        validRules(u) &&
        (u.tags == null || stringList(u.tags)),
    ) &&
    value.tags.every((g) => g && typeof g.name === "string" && validRules(g)) &&
    new Set(value.tags.map((g) => g.name)).size === value.tags.length
  );
}

function Panel({ me, sourcesOnly }: { me: Session; sourcesOnly: boolean }) {
  const t = useText(),
    owner = me.role === "owner";
  const users = useApi<Directory>(USERS),
    sources = useApi<Sources>(SOURCES),
    site = useApi<Site>(SITE, owner && !sourcesOnly);
  const [name, setName] = useState(""),
    [busy, setBusy] = useState(false),
    locked = useRef(false);
  const [notice, setNotice] = useState(""),
    [error, setError] = useState("");
  const save: Save = async (write, success, reportError = setError) => {
    if (locked.current) return false;
    locked.current = true;
    setBusy(true);
    setNotice("");
    setError("");
    try {
      await write();
      setNotice(success);
      return true;
    } catch (e) {
      reportError(
        e instanceof ApiError && e.status === 412
          ? changed(t).message
          : message(e),
      );
      return false;
    } finally {
      try {
        await Promise.all([
          client.invalidateQueries({ queryKey: [USERS] }),
          refreshPluginCatalog(),
          ...(owner
            ? [
                client.invalidateQueries({ queryKey: [SITE] }),
                client.invalidateQueries({ queryKey: [CONFIG] }),
              ]
            : []),
        ]);
      } finally {
        locked.current = false;
        setBusy(false);
      }
    }
  };
  if (users.isError || sources.isError)
    return (
      <Problem
        retry={() => {
          void users.refetch();
          void sources.refetch();
        }}
      >
        {message(users.error ?? sources.error)}
      </Problem>
    );
  if (!users.data || !sources.data) {
    return <ListSkeleton count={sourcesOnly ? 2 : 3} label={t("正在读取用户权限…", "Loading member permissions…")} />;
  }
  const directory = users.data;
  if (!validDirectory(directory))
    return (
      <Problem>
        {t(
          "用户或组配置格式异常，请由站长在配置文件中核对。",
          "The user or group settings have an unsupported format. Ask the owner to review site configuration.",
        )}
      </Problem>
    );
  const targets = directory.users.filter((u) => canEditRules(me, u)),
    user = targets.find((u) => u.username === name);
  return (
    <section
      className={sourcesOnly ? "admin-section permissions source-permissions" : "admin-section permissions"}
      aria-label={t("访问权限", "Access permissions")}
    >
      <fieldset
        className="perm-sections"
        disabled={busy}
        aria-label={t("权限设置", "Permission settings")}
      >
        <section>
          {!sourcesOnly && <h2>{t("用户权限", "Member access")}</h2>}
          <label>
            {t("选择用户", "Select member")}
            <select
              value={user?.username ?? ""}
              onChange={(e) => {
                setName(e.target.value);
                setError("");
                setNotice("");
              }}
            >
              <option value="">{t("请选择", "Select…")}</option>
              {targets.map((u) => (
                <option value={u.username} key={u.username}>
                  {u.loginName}
                  {u.role === "owner"
                    ? t("（站长）", " (Site owner)")
                    : u.role === "admin"
                      ? t("（管理员）", " (administrator)")
                      : ""}
                  {u.banned ? t("（已封禁）", " (suspended)") : ""}
                </option>
              ))}
            </select>
          </label>
          {targets.length === 0 && (
            <small>
              {t("暂无可管理的用户。", "No accounts available to manage.")}
            </small>
          )}
          {user && (
            <div
              className="perm-member"
              key={JSON.stringify([user.username, user.role, user.banned])}
            >
              <MemberRules
                key={user.sourceRulesRevision}
                me={me}
                user={user}
                sources={sources.data}
                save={save}
              />
              {!sourcesOnly && (
                <>
                  <Memberships
                    key={JSON.stringify(user.tags)}
                    me={me}
                    user={user}
                    groups={directory.tags}
                    save={save}
                  />
                  {manageable(me, user) && (
                    <AccountActions busy={busy} user={user} me={me} save={save} />
                  )}
                </>
              )}
            </div>
          )}
        </section>
        {owner && !sourcesOnly && (
          <>
            <Groups
              busy={busy}
              directory={directory}
              sources={sources.data}
              save={save}
            />
            {site.isError ? (
              <Problem retry={() => void site.refetch()}>
                {message(site.error)}
              </Problem>
            ) : site.data ? (
              <Registration
                key={`${site.data.AllowRegister}/${site.data.RequireInviteCode}`}
                site={site.data}
                save={save}
              />
            ) : (
              <Waiting />
            )}
          </>
        )}
      </fieldset>
      <div role="status">{busy ? t("正在保存…", "Saving…") : notice}</div>
      {error && <Problem>{error}</Problem>}
    </section>
  );
}

export default function Permissions({ sourcesOnly = false }: { sourcesOnly?: boolean }) {
  const session = useApi<Session | null>("/api/session");
  if (session.isPending) return <Waiting />;
  const me = session.data;
  if (!me?.admin || (me.role !== "owner" && me.role !== "admin")) return null;
  return <Panel key={`${me.role}:${me.username}`} me={me} sourcesOnly={sourcesOnly} />;
}
