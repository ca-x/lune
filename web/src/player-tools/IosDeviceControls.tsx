import { useEffect, useId, useRef, useState } from "react";
import { Minus, Plus } from "lucide-react";
import { callIosBridge, hasIosBridge } from "../lazycatMobile";
import type { Text } from "../PlayerTools";

const controls = [
  {
    read: "GetDeviceVolume", write: "SetDeviceVolume",
    label: ["系统音量", "System volume"],
    lower: ["降低系统音量", "Decrease system volume"],
    raise: ["提高系统音量", "Increase system volume"],
  },
  {
    read: "GetScreenBrightness", write: "SetScreenBrightness",
    label: ["屏幕亮度", "Screen brightness"],
    lower: ["降低屏幕亮度", "Decrease screen brightness"],
    raise: ["提高屏幕亮度", "Increase screen brightness"],
  },
] as const;
type Control = (typeof controls)[number];

function DeviceLevel({ control, t }: { control: Control; t: Text }) {
  const id = useId();
  const writing = useRef(false);
  const [percent, setPercent] = useState<number>();
  const [pending, setPending] = useState(false);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let active = true;
    void callIosBridge(control.read).then((value) => {
      if (active && typeof value === "number" && Number.isFinite(value) && value >= 0 && value <= 1)
        setPercent(Math.round(value * 100));
    }).catch(() => {
      // Older WebShell versions can expose a read handler without supporting it.
    });
    return () => { active = false; };
  }, [control.read]);

  if (percent === undefined) return null;
  async function change(next: number) {
    if (writing.current || next === percent) return;
    writing.current = true;
    setPending(true);
    setFailed(false);
    try {
      await callIosBridge(control.write, next / 100);
      setPercent(next);
    } catch {
      setFailed(true);
    } finally {
      writing.current = false;
      setPending(false);
    }
  }

  return <div className="pt-device-level" role="group" aria-labelledby={id}>
    <span id={id}>{t(control.label[0], control.label[1])}</span>
    <div className="pt-device-adjust">
      <button type="button" aria-label={t(control.lower[0], control.lower[1])} aria-disabled={pending || percent === 0}
        onClick={() => void change(Math.max(0, percent - 5))}><Minus size={17} aria-hidden /></button>
      <output>{percent}%</output>
      <button type="button" aria-label={t(control.raise[0], control.raise[1])} aria-disabled={pending || percent === 100}
        onClick={() => void change(Math.min(100, percent + 5))}><Plus size={17} aria-hidden /></button>
    </div>
    {failed && <p className="pt-hint pt-device-error" role="status">
      {t("未能确认设备设置。重新打开面板可读取当前值。", "Could not confirm the adjustment. Reopen the panel to read the current level.")}
    </p>}
  </div>;
}

export function IosDeviceControls({ t }: { t: Text }) {
  return controls.map((control) => hasIosBridge(control.read) && hasIosBridge(control.write) &&
    <DeviceLevel key={control.read} control={control} t={t} />);
}
