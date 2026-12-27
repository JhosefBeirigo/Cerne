import { AlertTriangle, Check, Copy, X } from 'lucide-react';
import type { LibraryDocument } from '../lib/cerneApi';

export type ConflictResolution = 'keep_local' | 'keep_remote' | 'keep_both';

interface ConflictModalProps {
  document: LibraryDocument | null;
  onClose: () => void;
  onResolve: (docId: string, resolution: ConflictResolution) => void;
}

export function ConflictModal({ document, onClose, onResolve }: ConflictModalProps) {
  if (!document || !document.conflict) return null;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-sm"
      onClick={onClose}
    >
      <div
        className="w-full max-w-2xl rounded-2xl border border-surface-border bg-surface-card p-6 shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-start justify-between gap-4">
          <div className="flex items-center gap-2.5">
            <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-warn-soft text-warn">
              <AlertTriangle className="h-4 w-4" />
            </div>
            <div>
              <h2 className="text-base font-semibold text-ink-primary">
                Resolver conflito — {document.title}
              </h2>
              <p className="text-xs text-ink-muted">
                Tipo: {document.conflict} · Ambas as versões foram preservadas offline.
              </p>
            </div>
          </div>
          <button
            onClick={onClose}
            className="rounded-md p-1 text-ink-muted hover:bg-surface-hover hover:text-ink-primary"
            aria-label="Fechar"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="mt-5 grid grid-cols-1 gap-3 sm:grid-cols-2">
          <div className="rounded-xl border border-surface-border bg-surface-bg p-4">
            <div className="flex items-center justify-between text-[11px] font-semibold uppercase tracking-wider text-accent">
              <span>Versão Local</span>
              <span>{document.updatedAt}</span>
            </div>
            <p className="mt-2 font-mono text-[11px] text-ink-muted">{document.logicalPath}</p>
            <p className="mt-3 text-xs leading-relaxed text-ink-secondary">{document.excerpt}</p>
          </div>

          <div className="rounded-xl border border-surface-border bg-surface-bg p-4">
            <div className="flex items-center justify-between text-[11px] font-semibold uppercase tracking-wider text-vault">
              <span>Versão Remota (Drive)</span>
              <span>Outro dispositivo</span>
            </div>
            <p className="mt-2 font-mono text-[11px] text-ink-muted">{document.logicalPath}</p>
            <p className="mt-3 text-xs leading-relaxed text-ink-secondary">
              {document.conflictRemoteExcerpt ??
                `${document.excerpt}\n\n[Alteração concorrente sincronizada de outro dispositivo.]`}
            </p>
          </div>
        </div>

        <div className="mt-5 flex flex-wrap items-center justify-end gap-2">
          <button
            onClick={() => {
              onResolve(document.id, 'keep_local');
              onClose();
            }}
            className="flex items-center gap-1.5 rounded-lg border border-surface-border px-3 py-2 text-xs font-medium text-ink-primary transition hover:bg-surface-hover"
          >
            <Check className="h-3.5 w-3.5 text-accent" />
            Manter local
          </button>
          <button
            onClick={() => {
              onResolve(document.id, 'keep_remote');
              onClose();
            }}
            className="flex items-center gap-1.5 rounded-lg border border-surface-border px-3 py-2 text-xs font-medium text-ink-primary transition hover:bg-surface-hover"
          >
            <Check className="h-3.5 w-3.5 text-vault" />
            Manter remota
          </button>
          <button
            onClick={() => {
              onResolve(document.id, 'keep_both');
              onClose();
            }}
            className="flex items-center gap-1.5 rounded-lg bg-accent px-3.5 py-2 text-xs font-semibold text-accent-ink transition hover:opacity-90"
          >
            <Copy className="h-3.5 w-3.5" />
            Manter ambas
          </button>
        </div>
      </div>
    </div>
  );
}
