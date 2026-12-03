import { useId, useLayoutEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import { useText } from "./preferences";
import "./identity.css";

export default function IdentityDialog({
  title,
  onDismiss,
  busy = false,
  className,
  children,
}: {
  title: string;
  onDismiss: () => void;
  busy?: boolean;
  className?: string;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null),
    heading = useId(),
    t = useText();
  useLayoutEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close();
  }, []);
  return createPortal(
    <dialog
      ref={ref}
      className={className ? `identity-dialog ${className}` : "identity-dialog"}
      aria-labelledby={heading}
      aria-busy={busy}
      onCancel={(e) => {
        e.preventDefault();
        if (!busy) onDismiss();
      }}
    >
      <header>
        <h2 id={heading}>{title}</h2>
        <button
          type="button"
          className="icon-btn"
          aria-label={t("关闭", "Close")}
          disabled={busy}
          onClick={onDismiss}
        >
          <X size={19} aria-hidden />
        </button>
      </header>
      {children}
    </dialog>,
    document.body,
  );
}
