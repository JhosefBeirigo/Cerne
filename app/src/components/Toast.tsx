import { Undo2, X } from 'lucide-react';
import { memo, useEffect, useRef, useState } from 'react';

export interface ToastMessage {
  id: number;
  text: string;
  onUndo?: () => void;
}

type ToastListener = (msg: ToastMessage | null) => void;
const listeners = new Set<ToastListener>();
let toastSeq = 0;

/** Emite um toast sem causar re-render do componente `App` inteiro. */
export function emitToast(text: string, onUndo?: () => void): void {
  const msg: ToastMessage = { id: ++toastSeq, text, onUndo };
  for (const fn of listeners) fn(msg);
}

interface ToastProps {
  toast: ToastMessage | null;
  onDismiss: () => void;
}

export function Toast({ toast, onDismiss }: ToastProps) {
  if (!toast) return null;

  return (
    <div
      role="status"
      aria-live="polite"
      className="fixed bottom-5 right-5 z-50 flex items-center gap-3 rounded-xl border border-surface-border bg-surface-card px-4 py-2.5 text-xs text-ink-primary shadow-2xl"
    >
      <span>{toast.text}</span>
      {toast.onUndo && (
        <button
          onClick={() => {
            toast.onUndo?.();
            onDismiss();
          }}
          className="flex items-center gap-1 rounded-md bg-accent-soft px-2 py-1 font-medium text-accent transition hover:opacity-90"
        >
          <Undo2 className="h-3 w-3" />
          Desfazer
        </button>
      )}
      <button
        onClick={onDismiss}
        className="rounded p-0.5 text-ink-muted hover:bg-surface-hover hover:text-ink-primary"
        aria-label="Fechar aviso"
      >
        <X className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}

export const ToastHost = memo(function ToastHost() {
  const [toast, setToast] = useState<ToastMessage | null>(null);
  const timerRef = useRef<number | null>(null);

  useEffect(() => {
    const onMsg: ToastListener = (msg) => {
      setToast(msg);
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
      if (msg) {
        timerRef.current = window.setTimeout(() => {
          setToast((cur) => (cur?.id === msg.id ? null : cur));
          timerRef.current = null;
        }, 4500);
      }
    };
    listeners.add(onMsg);
    return () => {
      listeners.delete(onMsg);
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, []);

  return <Toast toast={toast} onDismiss={() => setToast(null)} />;
});
