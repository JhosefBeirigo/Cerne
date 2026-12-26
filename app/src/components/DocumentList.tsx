import { AlertTriangle, CheckCircle2, Cloud, FileText, Lock } from 'lucide-react';
import { formatBytes, type LibraryDocument } from '../lib/cerneApi';

interface DocumentListProps {
  documents: LibraryDocument[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  viewMode: 'list' | 'grid';
}

const FORMAT_BADGE: Record<LibraryDocument['format'], string> = {
  PDF: 'bg-warn-soft text-warn',
  EPUB: 'bg-accent-soft text-accent',
  MD: 'bg-surface-hover text-ink-secondary',
  TXT: 'bg-surface-hover text-ink-muted',
};

export function DocumentList({ documents, selectedId, onSelect, viewMode }: DocumentListProps) {
  if (documents.length === 0) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center p-12 text-center">
        <FileText className="mb-3 h-10 w-10 text-ink-muted opacity-50" />
        <p className="text-sm font-medium text-ink-primary">Nenhum documento encontrado</p>
        <p className="mt-1 text-xs text-ink-muted">
          Tente ajustar o termo de busca ou importe um novo arquivo.
        </p>
      </div>
    );
  }

  if (viewMode === 'grid') {
    return (
      <div className="grid grid-cols-1 gap-3 p-5 sm:grid-cols-2 lg:grid-cols-3">
        {documents.map((doc) => {
          const selected = doc.id === selectedId;
          return (
            <button
              key={doc.id}
              onClick={() => onSelect(doc.id)}
              className={`flex flex-col rounded-xl border p-4 text-left transition ${
                selected
                  ? 'border-accent bg-accent-soft/40'
                  : 'border-surface-border bg-surface-card hover:bg-surface-hover'
              }`}
            >
              <div className="flex items-center justify-between gap-2">
                <span className={`rounded px-1.5 py-0.5 text-[10px] font-semibold ${FORMAT_BADGE[doc.format]}`}>
                  {doc.format}
                </span>
                <div className="flex items-center gap-1.5">
                  {doc.zone === 'vault' && <Lock className="h-3.5 w-3.5 text-vault" />}
                  {doc.conflict && <AlertTriangle className="h-3.5 w-3.5 text-warn" />}
                  {doc.downloaded ? (
                    <CheckCircle2 className="h-3.5 w-3.5 text-accent" />
                  ) : (
                    <Cloud className="h-3.5 w-3.5 text-ink-muted" />
                  )}
                </div>
              </div>
              <h3 className="mt-3 line-clamp-2 text-sm font-semibold text-ink-primary">{doc.title}</h3>
              <p className="mt-1 truncate text-xs text-ink-muted">{doc.logicalPath}</p>
              <div className="mt-4 flex items-center justify-between text-[11px] text-ink-muted">
                <span>{formatBytes(doc.sizeBytes)}</span>
                <span>{doc.updatedAt}</span>
              </div>
              {doc.readingPercent > 0 && (
                <div className="mt-2 h-1 w-full overflow-hidden rounded-full bg-surface-border">
                  <div
                    className="h-full rounded-full bg-accent"
                    style={{ width: `${doc.readingPercent}%` }}
                  />
                </div>
              )}
            </button>
          );
        })}
      </div>
    );
  }

  return (
    <div className="divide-y divide-surface-border">
      {documents.map((doc) => {
        const selected = doc.id === selectedId;
        return (
          <button
            key={doc.id}
            onClick={() => onSelect(doc.id)}
            className={`flex w-full items-center gap-4 px-5 py-3 text-left transition ${
              selected ? 'bg-accent-soft/45' : 'hover:bg-surface-hover'
            }`}
          >
            <span
              className={`w-12 shrink-0 rounded py-0.5 text-center text-[10px] font-semibold ${FORMAT_BADGE[doc.format]}`}
            >
              {doc.format}
            </span>

            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2">
                <span className="truncate text-sm font-medium text-ink-primary">{doc.title}</span>
                {doc.zone === 'vault' && (
                  <span className="inline-flex items-center gap-1 rounded bg-vault-soft px-1.5 py-0.5 text-[10px] font-medium text-vault">
                    <Lock className="h-2.5 w-2.5" /> Cofre
                  </span>
                )}
                {doc.conflict && (
                  <span className="inline-flex items-center gap-1 rounded bg-warn-soft px-1.5 py-0.5 text-[10px] font-medium text-warn">
                    <AlertTriangle className="h-2.5 w-2.5" /> Conflito
                  </span>
                )}
              </div>
              <div className="truncate text-xs text-ink-muted">{doc.logicalPath}</div>
            </div>

            <div className="hidden w-24 items-center gap-2 sm:flex">
              {doc.readingPercent > 0 ? (
                <>
                  <div className="h-1 flex-1 overflow-hidden rounded-full bg-surface-border">
                    <div
                      className="h-full rounded-full bg-accent"
                      style={{ width: `${doc.readingPercent}%` }}
                    />
                  </div>
                  <span className="w-8 text-right text-[11px] text-ink-muted">
                    {doc.readingPercent}%
                  </span>
                </>
              ) : (
                <span className="text-[11px] text-ink-muted">—</span>
              )}
            </div>

            <div className="hidden w-16 text-right text-xs text-ink-muted md:block">
              {formatBytes(doc.sizeBytes)}
            </div>

            <div className="w-20 text-right text-xs text-ink-muted">{doc.updatedAt}</div>

            <div className="w-5 shrink-0 text-right">
              {doc.downloaded ? (
                <CheckCircle2 className="h-4 w-4 text-accent" />
              ) : (
                <Cloud className="h-4 w-4 text-ink-muted" />
              )}
            </div>
          </button>
        );
      })}
    </div>
  );
}
