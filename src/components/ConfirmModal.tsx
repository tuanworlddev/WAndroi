import { useEffect, useState } from "react";
import { AlertTriangle, X } from "lucide-react";
import { Button, Spinner } from "./ui";

/** Reusable confirmation popup (replaces ugly inline confirmations). */
export default function ConfirmModal({
  title,
  message,
  confirmLabel = "Confirm",
  danger = false,
  busy = false,
  onConfirm,
  onClose,
}: {
  title: string;
  message: React.ReactNode;
  confirmLabel?: string;
  danger?: boolean;
  busy?: boolean;
  onConfirm: () => void;
  onClose: () => void;
}) {
  const [show, setShow] = useState(false);
  useEffect(() => setShow(true), []);
  // Play the exit transition, then unmount.
  const close = () => {
    setShow(false);
    setTimeout(onClose, 150);
  };
  return (
    <div
      className={`fixed inset-0 z-50 flex items-center justify-center bg-black/40 p-4 transition-opacity duration-150 ${
        show ? "opacity-100" : "opacity-0"
      }`}
      onClick={close}
    >
      <div
        className={`w-full max-w-sm rounded-lg bg-white p-5 shadow-xl transition-all duration-150 dark:bg-gray-900 ${
          show ? "scale-100 opacity-100" : "scale-95 opacity-0"
        }`}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-2 flex items-center justify-between">
          <h2 className="flex items-center gap-2 text-base font-semibold">
            {danger && <AlertTriangle className="size-4 text-red-500" />}
            {title}
          </h2>
          <button
            onClick={close}
            className="text-gray-400 transition-colors hover:text-gray-600"
          >
            <X className="size-4" />
          </button>
        </div>
        <div className="mb-4 text-sm text-gray-600 dark:text-gray-300">
          {message}
        </div>
        <div className="flex justify-end gap-2">
          <Button onClick={close} disabled={busy}>
            Cancel
          </Button>
          <Button
            variant={danger ? "danger" : "primary"}
            onClick={onConfirm}
            disabled={busy}
          >
            {busy ? <Spinner /> : null}
            {confirmLabel}
          </Button>
        </div>
      </div>
    </div>
  );
}
