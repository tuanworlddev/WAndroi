import { Check, Info, X } from "lucide-react";
import { useApp } from "../store";

const KIND_STYLES = {
  success: "border-emerald-200 dark:border-emerald-900",
  error: "border-red-200 dark:border-red-900",
  info: "border-gray-200 dark:border-gray-700",
};

const KIND_ICON = {
  success: <Check className="size-3.5 text-emerald-500" />,
  error: <X className="size-3.5 text-red-500" />,
  info: <Info className="size-3.5 text-gray-400" />,
};

export default function Toaster() {
  const { toasts, dismissToast } = useApp();
  if (toasts.length === 0) return null;

  return (
    <div className="pointer-events-none fixed right-4 bottom-4 z-[100] flex w-80 flex-col gap-2">
      {toasts.map((t) => (
        <button
          key={t.id}
          onClick={() => dismissToast(t.id)}
          className={`pointer-events-auto flex items-start gap-2.5 rounded-xl border bg-white px-3.5 py-2.5 text-left text-sm shadow-lg dark:bg-gray-900 ${KIND_STYLES[t.kind]} ${
            t.leaving ? "animate-toast-out" : "animate-toast-in"
          }`}
        >
          <span className="mt-0.5 shrink-0 text-xs">{KIND_ICON[t.kind]}</span>
          <span className="min-w-0 break-words text-gray-700 dark:text-gray-200">
            {t.message}
          </span>
        </button>
      ))}
    </div>
  );
}
