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
  DOCX: 'bg-vault-soft text-vault',
  MD: 'bg-surface-hover text-ink-secondary',
  TXT: 'bg-surface-hover text-ink-muted',
};

const COVER_ACCENT: Record<LibraryDocument['format'], string> = {
  PDF: 'from-warn/25 via-surface-card to-surface-panel',
  EPUB: 'from-accent/25 via-surface-card to-surface-panel',
  DOCX: 'from-vault/25 via-surface-card to-surface-panel',
  MD: 'from-accent/15 via-surface-card to-surface-panel',
  TXT: 'from-ink-muted/15 via-surface-card to-surface-panel',
};

function BookCover({ doc }: { doc: LibraryDocument }) {
  if (doc.coverUrl) {
    return (
      <div className="relative aspect-[2/3] w-full overflow-hidden rounded-lg border border-surface-border bg-surface-panel">
        <img
          src={doc.coverUrl}
          alt={`Capa de ${doc.title}`}
          className="h-full w-full object-cover"
        />
        {doc.zone === 'vault' && (
          <span className="absolute right-2 top-2 rounded-full bg-black/60 p-1 text-vault backdrop-blur-sm">
            <Lock className="h-3 w-3" />
          </span>
        )}
      </div>
    );
  }

  return (
    <div
      className={`relative flex aspect-[2/3] w-full flex-col justify-between overflow-hidden rounded-lg border border-surface-border bg-gradient-to-br p-3.5 ${COVER_ACCENT[doc.format]}`}
    >
      <div className="flex items-center justify-between gap-1">
        <span
          className={`rounded px-1.5 py-0.5 text-[10px] font-semibold tracking-wide ${FORMAT_BADGE[doc.format]}`}
        >
          {doc.format}
        </span>
        {doc.zone === 'vault' && <Lock className="h-3.5 w-3.5 text-vault" />}
      </div>

      <div className="my-auto py-2 text-center">
        <div className="mx-auto mb-2 h-0.5 w-8 rounded-full bg-ink-muted/30" />
        <p className="line-clamp-4 font-serif text-sm font-semibold leading-snug text-ink-primary">
          {doc.title}
        </p>
        {doc.author && (
          <p className="mt-1.5 line-clamp-1 text-[11px] text-ink-secondary">{doc.author}</p>
        )}
        <div className="mx-auto mt-2 h-0.5 w-8 rounded-full bg-ink-muted/30" />
      </div>

      <div className="flex items-center justify-between text-[10px] text-ink-muted">
        <span>{doc.format === 'EPUB' ? 'Capa padrão' : 'Prévia'}</span>
        {doc.conflict && <AlertTriangle className="h-3.5 w-3.5 text-warn" />}
      </div>
    </div>
  );
}

export function DocumentList({ documents, selectedId, onSelect, viewMode }: DocumentListProps) {
  if (documents.length === 0) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center p-12 text-center">
        <FileText className="mb-3 h-10 w-10 text-ink-muted opacity-50" />
        <p className="text-sm font-medium text-ink-primary">Nenhum documento encontrado</p>
        <p className="mt-1 text-xs text-ink-muted">
          Tente ajustar a busca, o tipo selecionado ou crie uma nova nota.
        </p>
      </div>
    );
  }

  if (viewMode === 'grid') {
    return (
      <div className="grid grid-cols-2 gap-4 p-5 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5">
        {documents.map((doc) => {
          const selected = doc.id === selectedId;
          return (
            <button
              key={doc.id}
              onClick={() => onSelect(doc.id)}
              className={`flex flex-col rounded-xl border p-2.5 text-left transition ${
                selected
                  ? 'border-accent bg-accent-soft/35 shadow-sm'
                  : 'border-surface-border bg-surface-card hover:bg-surface-hover'
              }`}
            >
              <BookCover doc={doc} />
              <div className="mt-2.5 min-w-0 flex-1">
                <h3 className="truncate text-xs font-semibold text-ink-primary">{doc.title}</h3>
                <div className="mt-1 flex items-center justify-between text-[10px] text-ink-muted">
                  <span>{formatBytes(doc.sizeBytes)}</span>
                  <span className="flex items-center gap-1">
                    {doc.downloaded ? (
                      <CheckCircle2 className="h-3 w-3 text-accent" />
                    ) : (
                      <Cloud className="h-3 w-3 text-ink-muted" />
                    )}
                    {doc.readingPercent > 0 ? `${doc.readingPercent}%` : doc.updatedAt}
                  </span>
                </div>
                {doc.readingPercent > 0 && (
                  <div className="mt-1.5 h-1 w-full overflow-hidden rounded-full bg-surface-border">
                    <div
                      className="h-full rounded-full bg-accent"
                      style={{ width: `${doc.readingPercent}%` }}
                    />
                  </div>
                )}
              </div>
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
