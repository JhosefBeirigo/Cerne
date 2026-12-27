import { Undo2, X } from 'lucide-react';

export interface ToastMessage {
  id: number;
  text: string;
  onUndo?: () => void;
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
