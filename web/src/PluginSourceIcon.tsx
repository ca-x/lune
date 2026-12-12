import { Puzzle } from "lucide-react";
import { useText } from "./preferences";

export function PluginSourceIcon() {
  const t = useText();
  const label = t("由插件提供", "Provided by a plugin");
  return <span className="source-plugin-icon" role="img" aria-label={label} title={label}>
    <Puzzle size={15} aria-hidden="true" />
  </span>;
}
