import { useSyncExternalStore, type ComponentProps, type ReactNode } from "react";
import { Tab, TabList, Tabs } from "react-aria-components";
import type { LucideIcon } from "lucide-react";
import "./settings-tabs.css";

const mobile = "(max-width: 40rem)";
function subscribe(onChange: () => void) {
  const viewport = matchMedia(mobile);
  viewport.addEventListener("change", onChange);
  return () => viewport.removeEventListener("change", onChange);
}
const isMobile = () => matchMedia(mobile).matches;

type Props = Pick<ComponentProps<typeof Tabs>, "defaultSelectedKey" | "selectedKey" | "onSelectionChange" | "keyboardActivation"> & {
  label: string;
  items: ReadonlyArray<{ id: string; label: string; icon: LucideIcon }>;
  children: ReactNode;
  compact?: boolean;
};

export default function SettingsTabs({ label, items, children, compact, ...selection }: Props) {
  const narrow = useSyncExternalStore(subscribe, isMobile, () => false);
  const orientation = narrow || compact ? "horizontal" : "vertical";
  return (
    <Tabs className="settings-tabs" orientation={orientation} {...selection}>
      <TabList className="settings-tab-list" aria-label={label}>
        {items.map(({ id, label, icon: Icon }) => (
          <Tab key={id} id={id} className="settings-tab">
            <Icon size={18} aria-hidden="true" />
            <span>{label}</span>
          </Tab>
        ))}
      </TabList>
      {children}
    </Tabs>
  );
}
