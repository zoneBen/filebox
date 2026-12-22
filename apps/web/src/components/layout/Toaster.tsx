import { useEffect } from "react";

import { useUiStore, type Toast } from "../../stores/ui";
import { XIcon } from "../ui/Icons";

function ToastItem({ toast }: { toast: Toast }) {
  const dismissToast = useUiStore((state) => state.dismissToast);

  useEffect(() => {
    const timer = setTimeout(() => dismissToast(toast.id), 5000);
    return () => clearTimeout(timer);
  }, [toast.id, dismissToast]);

  return (
    <div className={`toast toast-${toast.level}`} role={toast.level === "error" ? "alert" : "status"}>
      <span className="toast-bar" aria-hidden="true" />
      <div className="toast-copy">
        <div className="toast-title">{toast.title}</div>
        {toast.message ? <div className="toast-message">{toast.message}</div> : null}
      </div>
      <button
        type="button"
        className="toast-close"
        aria-label="Dismiss notification"
        onClick={() => dismissToast(toast.id)}
      >
        <XIcon size={14} />
      </button>
    </div>
  );
}

export function Toaster() {
  const toasts = useUiStore((state) => state.toasts);
  if (toasts.length === 0) {
    return null;
  }
  return (
    <div className="toaster" aria-live="polite">
      {toasts.map((toast) => (
        <ToastItem key={toast.id} toast={toast} />
      ))}
    </div>
  );
}
