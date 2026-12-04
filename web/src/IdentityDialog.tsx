import { useId, useLayoutEffect, useRef, type PointerEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import { useText } from "./preferences";
import "./identity.css";

export default function IdentityDialog({
  title,
  onDismiss,
  busy = false,
  className,
  headerActions,
  dismissOnBackdrop = false,
  children,
}: {
  title: string;
  onDismiss: () => void;
  busy?: boolean;
  className?: string;
  headerActions?: ReactNode;
  dismissOnBackdrop?: boolean;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null),
    backdropPress = useRef<number>(null),
    heading = useId(),
    t = useText();
  useLayoutEffect(() => {
    const dialog = ref.current!;
    if (dismissOnBackdrop) dialog.setAttribute("closedby", "any");
    dialog.showModal();
    return () => dialog.close();
  }, [dismissOnBackdrop]);
  function outside(event: PointerEvent<HTMLDialogElement>) {
    const { left, right, top, bottom } = event.currentTarget.getBoundingClientRect();
    return event.clientX < left || event.clientX > right || event.clientY < top || event.clientY > bottom;
  }
  const close = (
    <button
      ref={headerActions ? (node) => { if (node) node.autofocus = true; } : undefined}
      type="button"
      className="icon-btn"
      aria-label={t("关闭", "Close")}
      disabled={busy}
      onClick={onDismiss}
    >
      <X size={19} aria-hidden />
    </button>
  );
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
      onPointerDown={dismissOnBackdrop ? (event) => {
        backdropPress.current = !("closedBy" in HTMLDialogElement.prototype) && event.isPrimary && outside(event) ? event.pointerId : null;
      } : undefined}
      onPointerUp={dismissOnBackdrop ? (event) => {
        const pressed = backdropPress.current;
        backdropPress.current = null;
        if (!busy && pressed === event.pointerId && outside(event)) onDismiss();
      } : undefined}
    >
      <header>
        <h2 id={heading}>{title}</h2>
        {headerActions ? <div className="identity-dialog-actions">{headerActions}{close}</div> : close}
      </header>
      {children}
    </dialog>,
    document.body,
  );
}
