import { AlertTriangle } from 'lucide-react';
import { memo, useEffect, useState } from 'react';

export interface ConfirmOptions {
  title: string;
  message: string;
  confirmLabel?: string;
  cancelLabel?: string;
  destructive?: boolean;
}

interface PendingConfirm extends ConfirmOptions {
  resolve: (value: boolean) => void;
}

type ConfirmListener = (req: PendingConfirm | null) => void;
const listeners = new Set<ConfirmListener>();

/** Exibe um diálogo temático de confirmação (substitui `window.confirm`) sem re-renderizar `App`. */
export function confirmAction(options: ConfirmOptions): Promise<boolean> {
  if (listeners.size === 0) {
    return Promise.resolve(
      typeof window !== 'undefined' && typeof window.confirm === 'function'
        ? window.confirm(options.message)
        : false,
    );
  }
  return new Promise<boolean>((resolve) => {
    const req: PendingConfirm = { ...options, resolve };
    for (const fn of listeners) fn(req);
  });
}

export const ConfirmHost = memo(function ConfirmHost() {
  const [pending, setPending] = useState<PendingConfirm | null>(null);

  useEffect(() => {
    const onReq: ConfirmListener = (req) => {
      setPending((prev) => {
        if (prev) prev.resolve(false);
        return req;
      });
    };
    listeners.add(onReq);
    return () => {
      listeners.delete(onReq);
    };
  }, []);

  useEffect(() => {
    if (!pending) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        pending.resolve(false);
        setPending(null);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [pending]);

  if (!pending) return null;

  const close = (result: boolean) => {
    pending.resolve(result);
    setPending(null);
  };

  return (
    <div
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="cerne-confirm-title"
      className="cerne-fade-in fixed inset-0 z-[80] flex items-end justify-center bg-black/55 p-0 sm:items-center sm:p-4"
      onClick={() => close(false)}
    >
      <div
        className="w-full max-w-sm rounded-t-2xl border border-surface-border bg-surface-card p-5 shadow-2xl sm:rounded-2xl"
        style={{ paddingBottom: 'max(1.25rem, env(safe-area-inset-bottom))' }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-start gap-3">
          {pending.destructive && (
            <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-warn-soft text-warn">
              <AlertTriangle className="h-4 w-4" />
            </div>
          )}
          <div className="min-w-0 flex-1">
            <h2 id="cerne-confirm-title" className="text-sm font-semibold text-ink-primary">
              {pending.title}
            </h2>
            <p className="mt-1.5 whitespace-pre-line text-xs leading-relaxed text-ink-secondary">
              {pending.message}
            </p>
          </div>
        </div>
        <div className="mt-5 flex items-center justify-end gap-2">
          <button
            type="button"
            autoFocus={Boolean(pending.destructive)}
            onClick={() => close(false)}
            className="min-h-[40px] rounded-lg border border-surface-border px-3.5 py-2 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary sm:min-h-0 sm:py-1.5"
          >
            {pending.cancelLabel ?? 'Cancelar'}
          </button>
          <button
            type="button"
            autoFocus={!pending.destructive}
            onClick={() => close(true)}
            className={`min-h-[40px] rounded-lg px-4 py-2 text-xs font-semibold transition hover:opacity-90 sm:min-h-0 sm:py-1.5 ${
              pending.destructive
                ? 'bg-warn text-white'
                : 'bg-accent text-accent-ink'
            }`}
          >
            {pending.confirmLabel ?? 'Confirmar'}
          </button>
        </div>
      </div>
    </div>
  );
});
