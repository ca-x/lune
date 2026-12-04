import IdentityDialog from "./IdentityDialog";
import { useId, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Checkbox, CheckboxGroup, TabPanel } from "react-aria-components";
import { Check, ListFilter, Plus, UserRound, UserRoundPlus, UsersRound } from "lucide-react";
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
import SettingsTabs from "./SettingsTabs";
import "./permissions.css";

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
  oidcSourceDefaults?: Rules;
};
type OidcDefaults = Rules & { sourceScope: "all" | "selected"; tags: string[] };
type Directory = {
  users: Member[];
  tags: Group[];
  groupLimit: number | null;
  oidcDefaults?: OidcDefaults;
  oidcDefaultsRevision?: string;
};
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
function groupOptions(groups: Group[], t: T): Option[] {
  return groups.map((group) => {
    const count = (group.enabledApis?.length ?? 0) + (group.enabledEmbySources?.length ?? 0);
    const sources = count
      ? t(`${count} 个来源`, `${count} ${count === 1 ? "source" : "sources"}`)
      : t("无来源限制", "No source restriction");
    const adult = group.showAdultContent == null
      ? t("18+ 随站点设置", "18+ follows site settings")
      : group.showAdultContent ? t("允许 18+", "Allows 18+") : t("隐藏 18+", "Hides 18+");
    return { key: group.name, name: group.name, detail: `${sources} · ${adult}` };
  });
}
function same(a?: string[], b?: string[]) {
  return (
    JSON.stringify([...(a ?? [])].sort()) ===
    JSON.stringify([...(b ?? [])].sort())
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
) {
  const { users } = await api<Directory>(USERS);
  const user = users.find((u) => u.username === name && manageable(me, u));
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
  describedBy,
  bulk = false,
}: {
  label: string;
  options: Option[];
  selected: string[];
  saved?: string[];
  onChange: (keys: string[]) => void;
  hint?: string;
  describedBy?: string;
  bulk?: boolean;
}) {
  const t = useText(),
    heading = useId(),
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
  const selectedKeys = new Set(selected);
  const visibleKeys = new Set(visible.map(({ key }) => key));
  const selectedShown = visible.filter(({ key }) => selectedKeys.has(key)).length;
  return (
    <div className="perm-field">
      <div className="perm-choice-heading">
        <h3 id={heading}>{label}</h3>
        {bulk && <small aria-live="polite">{t(`已选 ${selected.length} 项`, `${selected.length} selected`)}</small>}
      </div>
      {hint && <small id={description}>{hint}</small>}
      {searchable && (
        <label className="perm-filter">
          <ListFilter size={17} aria-hidden />
          <span className="sr-only">{t(`筛选${label}`, `Filter ${label}`)}</span>
          <TextInput
            type="search"
            placeholder={t("搜索名称或标识", "Search names or keys")}
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Enter") e.preventDefault(); }}
          />
        </label>
      )}
      {bulk && rows.length > 0 && <div className="perm-bulk">
        <Button type="button" className="secondary" aria-disabled={selectedShown === visible.length}
          onPress={() => { if (selectedShown < visible.length) onChange([...new Set([...selected, ...visibleKeys])]); }}>
          {term ? t("全选筛选结果", "Select shown") : t("全选", "Select all")}
        </Button>
        <Button type="button" className="secondary" aria-disabled={selectedShown === 0}
          onPress={() => { if (selectedShown > 0) onChange(selected.filter((key) => !visibleKeys.has(key))); }}>
          {term ? t("清除筛选结果", "Clear shown") : t("清除选择", "Clear selection")}
        </Button>
      </div>}
      {visible.length > 0 && (
      <CheckboxGroup
        className="perm-choices"
        aria-labelledby={heading}
        aria-describedby={hint ? description : describedBy}
        value={selected}
        onChange={onChange}
      >
        {visible.map(({ key, name, disabled, adult, detail }) => (
          <Choice
            key={key}
            value={key}
            detail={[name === key ? undefined : key, adult ? t("成人内容 · 18+", "Adult content · 18+") : detail].filter(Boolean).join(" · ")}
            label={`${name}${disabled ? t("（已停用）", " (disabled)") : ""}`}
          />
        ))}
      </CheckboxGroup>
      )}
      {!visible.length && (
        <small>
          {term
            ? t("无匹配项", "No matches")
            : t("暂无可选项", "No options available")}
        </small>
      )}
    </div>
  );
}

function MediaChoices({ sources, keys, saved, setKeys, hint, showEmpty }: {
  sources: Sources;
  keys: SourceKeys;
  saved: SourceKeys;
  setKeys: (value: SourceKeys) => void;
  hint: string;
  showEmpty?: boolean;
}) {
  const t = useText();
  const description = useId();
  const kinds = (["cms", "emby"] as const).filter((kind) => showEmpty || sources[kind].length || saved[kind].length);
  if (!kinds.length) return null;
  return <div className="perm-media-scope">
    <small id={description}>{hint}</small>
    <div className="perm-media-choices">
      {kinds.map((kind) => <Choices
      key={kind}
      label={kind === "cms" ? t("CMS 播放源", "CMS playback sources") : t("Emby 服务器", "Emby servers")}
      options={sources[kind]}
      selected={keys[kind]}
      saved={saved[kind]}
      onChange={(value) => setKeys({ ...keys, [kind]: value })}
      describedBy={description}
      bulk
      />)}
    </div>
  </div>;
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
      <MediaChoices sources={sources} keys={keys} saved={saved} setKeys={setKeys} hint={hint} />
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
      {user.oidcSourceDefaults && (
        <small>{t("该账号的 OIDC 初始来源在个人和组规则均未指定时生效。", "The initial OIDC selection applies where neither member nor group rules specify sources.")}</small>
      )}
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
          () => post(USERS, {
              action: "updateUserGroups",
              expectedUser: me.username,
              targetUsername: user.username,
              expectedRulesRevision: user.sourceRulesRevision,
              expectedGroups: groups.filter((group) => tags.includes(group.name) && !user.tags?.includes(group.name)),
              userGroups: tags,
          }),
          t("已保存所属用户组", "Memberships saved"),
        );
      }}
    >
      <Choices
        label={t("所属用户组", "Group membership")}
        options={groupOptions(groups, t)}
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
  atLimit,
  onSelect,
}: {
  group?: Group;
  directory: Directory;
  sources: Sources;
  save: Save;
  busy: boolean;
  atLimit: boolean;
  onSelect: (id: string) => void;
}) {
  const t = useText(),
    nameError = useId(),
    [name, setName] = useState(group?.name ?? ""),
    [keys, setKeys] = useState(() => sourceKeys(group));
  const [adult, setAdult] = useState<Adult>(group ? adultValue(group) : "inherit"),
    [deleting, setDeleting] = useState(false),
    [error, setError] = useState("");
  const id = group?.name ?? name.trim();
  const duplicate = !group && directory.tags.some((g) => g.name === id);
  const tooLong = new TextEncoder().encode(id).length > 256;
  const members = groupMembers(directory.users, id);
  const dirty = !group || !same(keys.cms, group.enabledApis) ||
    !same(keys.emby, group.enabledEmbySources) || adult !== adultValue(group);
  const canSave = !!id && !duplicate && !tooLong && dirty && (!!group || !atLimit);
  async function submit(remove: boolean) {
    if (remove ? !group : !canSave) return;
    const ok = await save(
      () => post(USERS, {
          action: "userGroup",
          groupAction: remove ? "delete" : group ? "edit" : "add",
          groupName: id,
          expectedGroup: group ?? null,
          ...(remove && { expectedMembers: members }),
          ...(!remove && {
            enabledApis: keys.cms,
            ...(same(keys.emby, group?.enabledEmbySources) ? {} : { enabledEmbySources: keys.emby }),
            showAdultContent: adult === "inherit" ? null : adult === "allow",
          }),
      }),
      remove
        ? t("已删除用户组", "Group deleted")
        : t("已保存用户组", "Group saved"),
      remove ? setError : undefined,
    );
    if (ok) onSelect(remove ? "" : `group:${id}`);
  }
  return (
    <div className="perm-form">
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
                autoFocus
                aria-invalid={duplicate || tooLong || undefined}
                aria-describedby={duplicate || tooLong ? nameError : undefined}
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </label>
          )}
          {(duplicate || tooLong) && (
            <small role="alert" id={nameError}>{duplicate
              ? t("组名已存在。", "This group name already exists.")
              : t("组名不能超过 256 字节。", "Group names may contain up to 256 bytes.")}</small>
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
            className="primary"
            type="submit"
            disabled={!canSave}
          >
            {group
              ? t("保存用户组", "Save group")
              : t("创建用户组", "Create group")}
          </Button>
        </form>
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
          {directory.oidcDefaults?.tags.includes(id) && <p>{t(
            "新 OIDC 用户也将不再自动加入此组。",
            "New OIDC users will no longer join this group automatically.",
          )}</p>}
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
  const groupSelector = useRef<HTMLSelectElement>(null);
  const addGroup = useRef<HTMLButtonElement>(null);
  const group = directory.tags.find((g) => `group:${g.name}` === selected);
  const limit = directory.groupLimit;
  const count = directory.tags.length;
  const atLimit = limit != null && count >= limit;
  return (
    <section className="perm-tab-body">
      <header className="perm-section-heading">
        <h2>{t("用户组规则", "Group rules")}</h2>
        <small>{limit == null ? t(`${count} 个用户组`, `${count} ${count === 1 ? "group" : "groups"}`)
          : t(`已用 ${count} / ${limit} 个名额`, `${count} of ${limit} groups used`)}</small>
      </header>
      <div className="perm-group-actions">
        {!!count && <label>
          {t("选择用户组", "Select group")}
          <select ref={groupSelector} value={group ? selected : ""} onChange={(e) => setSelected(e.target.value)}>
            <option value="">{t("选择要编辑的组", "Choose a group to edit")}</option>
            {directory.tags.map((g) => <option key={g.name} value={`group:${g.name}`}>{g.name}</option>)}
          </select>
        </label>}
        {selected === "new" ? (
          <Button type="button" className="secondary" onPress={() => setSelected("")}>{t("取消新建", "Cancel creation")}</Button>
        ) : (
          <Button ref={addGroup} type="button" className={count ? "secondary" : "primary"} disabled={atLimit} onPress={() => setSelected("new")}>
            <Plus size={16} aria-hidden />{t("新建用户组", "New group")}
          </Button>
        )}
      </div>
      {atLimit && <small>{t(
        "已达到当前授权的用户组上限。可以继续编辑或删除现有组。",
        "Your current license has reached its group limit. Existing groups can still be edited or deleted.",
      )}</small>}
      {(selected === "new" || group) && (
        <GroupEditor
          key={JSON.stringify(group) ?? "new"}
          busy={busy}
          atLimit={atLimit}
          group={group}
          directory={directory}
          sources={sources}
          save={save}
          onSelect={(next) => {
            setSelected(next);
            requestAnimationFrame(() => (groupSelector.current ?? addGroup.current)?.focus({ preventScroll: true }));
          }}
        />
      )}
    </section>
  );
}

function OidcDefaultEditor({ defaults, revision, groups, sources, save, me }: {
  defaults: OidcDefaults;
  revision: string;
  groups: Group[];
  sources: Sources;
  save: Save;
  me: Session;
}) {
  const t = useText();
  const [scope, setScope] = useState(defaults.sourceScope);
  const [keys, setKeys] = useState(() => sourceKeys(defaults));
  const [tags, setTags] = useState(defaults.tags);
  const scopeGroup = useId();
  const dirty = scope !== defaults.sourceScope || !same(tags, defaults.tags) ||
    (scope === "selected" && (!same(keys.cms, defaults.enabledApis) || !same(keys.emby, defaults.enabledEmbySources)));
  return (
    <section className="perm-tab-body">
      <header>
        <h2>{t("OIDC 新用户权限", "Access for new OIDC users")}</h2>
        <p>{t("设置首次登录创建的账号。18+ 按站点设置和所属组生效。", "Set access for accounts created at first sign-in. The site and group rules determine 18+ access.")}</p>
      </header>
      <form onSubmit={(event) => {
        event.preventDefault();
        if (!dirty) return;
        void save(() => post(USERS, {
          action: "updateOidcDefaults",
          expectedUser: me.username,
          expectedOidcDefaultsRevision: revision,
          expectedGroups: groups.filter((group) => tags.includes(group.name)),
          oidcDefaults: { sourceScope: scope, enabledApis: keys.cms, enabledEmbySources: keys.emby, tags },
        }), t("已保存 OIDC 默认权限", "Default OIDC access saved"));
      }}>
        <fieldset className="perm-scope">
          <legend>{t("播放源范围", "Playback source access")}</legend>
          <label><input name={scopeGroup} type="radio" checked={scope === "all"} onChange={() => setScope("all")} />
            <span><strong>{t("全部站点播放源", "All site sources")}</strong><small>{t("自动包含以后新增的站点源。", "Includes site sources added later.")}</small></span>
          </label>
          <label><input name={scopeGroup} type="radio" checked={scope === "selected"} onChange={() => setScope("selected")} />
            <span><strong>{t("指定播放源", "Selected sources")}</strong><small>{t("只开放勾选的来源。", "Grants access to the checked sources.")}</small></span>
          </label>
        </fieldset>
        {scope === "selected" && <MediaChoices
          sources={sources} keys={keys} saved={sourceKeys(defaults)} setKeys={setKeys} showEmpty
          hint={t("留空将关闭这类来源的默认访问。", "An empty selection starts with no access to this source type.")}
        />}
        {(groups.length > 0 || defaults.tags.length > 0) && <Choices
          label={t("自动加入用户组", "Default group membership")}
          options={groupOptions(groups, t)} selected={tags} saved={defaults.tags} onChange={setTags}
          hint={t("如果所选用户组已有播放源范围，则优先使用组规则。", "Source rules from the assigned groups take precedence over this initial selection.")}
        />}
        <Button type="submit" className="primary" disabled={!dirty}>{t("保存 OIDC 默认权限", "Save default OIDC access")}</Button>
      </form>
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
  const users = useQuery({
    queryKey: [USERS],
    queryFn: ({ signal }) => api<Directory>(USERS, { signal, cache: "no-store" }),
    staleTime: 0,
    refetchOnWindowFocus: true,
  }),
    sources = useApi<Sources>(SOURCES),
    site = useApi<Site>(SITE, owner && !sourcesOnly);
  const [name, setName] = useState(""),
    [busy, setBusy] = useState(false),
    locked = useRef(false);
  const [notice, setNotice] = useState(""),
    [error, setError] = useState("");
  function clearFeedback() {
    setNotice("");
    setError("");
  }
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
        e instanceof ApiError && e.status === 412 ? changed(t).message
          : e instanceof ApiError && e.message === "LICENSE_GROUP_LIMIT"
            ? t("已达到当前授权的用户组上限。", "Your current license has reached its group limit.")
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
  const members = <section className="perm-tab-body">
    {!sourcesOnly && <h2>{t("用户权限", "Member access")}</h2>}
    <label>
      {t("选择用户", "Select member")}
      <select value={user?.username ?? ""} onChange={(e) => { setName(e.target.value); clearFeedback(); }}>
        <option value="">{t("选择要编辑的账号", "Choose an account to edit")}</option>
        {targets.map((u) => <option value={u.username} key={u.username}>
          {u.loginName}
          {u.role === "owner" ? t("（站长）", " (Site owner)")
            : u.role === "admin" ? t("（管理员）", " (administrator)") : ""}
          {u.banned ? t("（已封禁）", " (suspended)") : ""}
        </option>)}
      </select>
    </label>
    {!targets.length && <small>{t("暂无可管理的用户。", "No accounts available to manage.")}</small>}
    {user && (
      <div className="perm-member" key={JSON.stringify([user.username, user.role, user.banned])}>
        <MemberRules key={user.sourceRulesRevision} me={me} user={user} sources={sources.data} save={save} />
        {!sourcesOnly && <>
          <Memberships key={JSON.stringify(user.tags)} me={me} user={user} groups={directory.tags} save={save} />
          {manageable(me, user) && <AccountActions busy={busy} user={user} me={me} save={save} />}
        </>}
      </div>
    )}
  </section>;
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
        {owner && !sourcesOnly ? (
          <SettingsTabs compact label={t("权限分区", "Access sections")} defaultSelectedKey="members" onSelectionChange={clearFeedback} items={[
            { id: "members", label: t("成员", "Members"), icon: UserRound },
            { id: "groups", label: t("用户组", "Groups"), icon: UsersRound },
            { id: "defaults", label: t("新用户默认权限", "New user access"), icon: UserRoundPlus },
          ]}>
            <TabPanel id="members" shouldForceMount>{members}</TabPanel>
            <TabPanel id="groups" shouldForceMount><Groups busy={busy} directory={directory} sources={sources.data} save={save} /></TabPanel>
            <TabPanel id="defaults" className="perm-defaults-tab" shouldForceMount>
              {directory.oidcDefaults && directory.oidcDefaultsRevision && <OidcDefaultEditor
                key={directory.oidcDefaultsRevision} defaults={directory.oidcDefaults} revision={directory.oidcDefaultsRevision}
                sources={sources.data} groups={directory.tags} save={save} me={me}
              />}
              {site.isError ? <Problem retry={() => void site.refetch()}>{message(site.error)}</Problem>
                : site.data ? <Registration key={`${site.data.AllowRegister}/${site.data.RequireInviteCode}`} site={site.data} save={save} /> : <Waiting />}
            </TabPanel>
          </SettingsTabs>
        ) : members}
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
