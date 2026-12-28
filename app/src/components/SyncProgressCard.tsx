import { CheckCircle2, CloudUpload, Loader2, XCircle } from 'lucide-react';

export interface SyncProgressEvent {
  provider: string;
  phase: 'preparing' | 'uploading' | 'checking' | 'done' | 'error' | string;
  current: number;
  total: number;
  succeeded: number;
  skipped: number;
  failed: number;
  filename: string;
  done: boolean;
}

function phaseLabel(p: SyncProgressEvent): string {
  switch (p.phase) {
    case 'preparing':
      return `Preparando envio (${p.provider})…`;
    case 'uploading':
      return `Enviando para ${p.provider}…`;
    case 'checking':
      return `Verificando alterações (${p.provider})…`;
    case 'error':
      return `Sincronização concluída com erro (${p.provider})`;
    case 'done':
      return p.total === 0
        ? `Tudo em dia (${p.provider})`
        : `Sincronização concluída (${p.provider})`;
    default:
      return `Sincronizando (${p.provider})…`;
  }
}

export function SyncProgressCard({
  progress,
  compact = false,
}: {
  progress: SyncProgressEvent;
  compact?: boolean;
}) {
  const total = Math.max(0, progress.total);
  const doneCount = Math.min(total, Math.max(0, progress.current));
  const remaining = Math.max(0, total - doneCount);
  const pct =
    total > 0
      ? Math.round((doneCount / total) * 100)
      : progress.done
        ? 100
        : 0;

  if (compact) {
    return (
      <div className="pointer-events-none rounded-full border border-surface-border/80 bg-surface-panel/90 px-2.5 py-1 text-[10px] shadow-md backdrop-blur-sm">
        <div className="flex items-center gap-1.5">
          {progress.phase === 'error' ? (
            <XCircle className="h-3 w-3 shrink-0 text-warn" />
          ) : progress.done ? (
            <CheckCircle2 className="h-3 w-3 shrink-0 text-accent" />
          ) : progress.phase === 'uploading' ? (
            <CloudUpload className="h-3 w-3 shrink-0 text-accent" />
          ) : (
            <Loader2 className="h-3 w-3 shrink-0 animate-spin text-accent" />
          )}
          <span className="max-w-[140px] truncate font-medium text-ink-primary">
            {progress.provider}
          </span>
          {total > 0 && (
            <span className="shrink-0 tabular-nums text-ink-secondary">
              {doneCount}/{total}
            </span>
          )}
        </div>
        {total > 0 && !progress.done && (
          <div className="mt-1 h-0.5 w-full overflow-hidden rounded-full bg-surface-bg">
            <div
              className={`h-full rounded-full transition-all duration-150 ${
                progress.failed > 0 || progress.phase === 'error' ? 'bg-warn' : 'bg-accent'
              }`}
              style={{ width: `${pct}%` }}
            />
          </div>
        )}
      </div>
    );
  }

  return (
    <div className="rounded-lg border border-surface-border bg-surface-panel/70 p-2.5 text-[11px]">
      <div className="flex items-center justify-between gap-2">
        <span className="flex min-w-0 items-center gap-1.5 font-medium text-ink-primary">
          {progress.phase === 'error' ? (
            <XCircle className="h-3.5 w-3.5 shrink-0 text-warn" />
          ) : progress.done ? (
            <CheckCircle2 className="h-3.5 w-3.5 shrink-0 text-accent" />
          ) : progress.phase === 'uploading' ? (
            <CloudUpload className="h-3.5 w-3.5 shrink-0 text-accent" />
          ) : (
            <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-accent" />
          )}
          <span className="truncate">{phaseLabel(progress)}</span>
        </span>
        {total > 0 && (
          <span className="shrink-0 tabular-nums font-semibold text-ink-secondary">
            {doneCount}/{total} ({pct}%)
          </span>
        )}
      </div>

      {total > 0 && (
        <div className="mt-1.5 h-1.5 w-full overflow-hidden rounded-full bg-surface-bg">
          <div
            className={`h-full rounded-full transition-all duration-150 ${
              progress.failed > 0 || progress.phase === 'error'
                ? 'bg-warn'
                : 'bg-accent'
            }`}
            style={{ width: `${pct}%` }}
          />
        </div>
      )}

      {progress.filename && !progress.done && (
        <div className="mt-1 truncate text-[10px] text-ink-muted" title={progress.filename}>
          {progress.filename}
        </div>
      )}

      <div className="mt-1.5 flex flex-wrap items-center gap-x-2.5 gap-y-0.5 text-[10px] tabular-nums text-ink-muted">
        <span className="text-accent">Já foram: {progress.succeeded}</span>
        {total > 0 && !progress.done && <span>Faltam: {remaining}</span>}
        {progress.skipped > 0 && <span>Ignorados: {progress.skipped}</span>}
        {progress.failed > 0 && <span className="text-warn">Falhas: {progress.failed}</span>}
      </div>
    </div>
  );
}
