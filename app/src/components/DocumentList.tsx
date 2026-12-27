import { AlertTriangle, CheckCircle2, Cloud, FileText, Lock } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { formatBytes, type LibraryDocument } from '../lib/cerneApi';
import { getCachedCover, invalidateCachedCover, loadCoverLazy } from '../lib/coverCache';

interface DocumentListProps {
  documents: LibraryDocument[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  onContextMenu: (e: React.MouseEvent, doc: LibraryDocument) => void;
  viewMode: 'list' | 'grid';
  resetKey?: string;
}

const COVER_ACCENT: Record<LibraryDocument['format'], string> = {
  PDF: 'from-warn/20 via-surface-card to-surface-panel',
  EPUB: 'from-accent/20 via-surface-card to-surface-panel',
  DOCX: 'from-vault/20 via-surface-card to-surface-panel',
  ODT: 'from-vault/15 via-surface-card to-surface-panel',
  XLSX: 'from-accent/25 via-surface-card to-surface-panel',
  ODS: 'from-accent/20 via-surface-card to-surface-panel',
  XLS: 'from-accent/15 via-surface-card to-surface-panel',
  HTML: 'from-warn/15 via-surface-card to-surface-panel',
  MD: 'from-accent/10 via-surface-card to-surface-panel',
  TXT: 'from-ink-muted/10 via-surface-card to-surface-panel',
};

function BookCover({ doc }: { doc: LibraryDocument }) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [lazyCover, setLazyCover] = useState<string | null>(() => {
    if (doc.coverUrl) return doc.coverUrl;
    if (doc.hasCover) return getCachedCover(doc.id) ?? null;
    return null;
  });

  const [brokenImg, setBrokenImg] = useState(false);

  useEffect(() => {
    setBrokenImg(false);
    if (doc.coverUrl) {
      setLazyCover(doc.coverUrl);
      return;
    }
    if (!doc.hasCover) {
      setLazyCover(null);
      return;
    }
    const cached = getCachedCover(doc.id);
    if (cached !== undefined) {
      setLazyCover(cached);
      return;
    }
    const el = containerRef.current;
    if (!el || typeof IntersectionObserver === 'undefined') {
      let active = true;
      void loadCoverLazy(doc.id).then((url) => {
        if (active) setLazyCover(url);
      });
      return () => {
        active = false;
      };
    }
    let cancelled = false;
    const observer = new IntersectionObserver(
      (entries) => {
        if (!entries.some((e) => e.isIntersecting)) return;
        observer.disconnect();
        void loadCoverLazy(doc.id).then((url) => {
          if (!cancelled) setLazyCover(url);
        });
      },
      { rootMargin: '200px' },
    );
    observer.observe(el);
    return () => {
      cancelled = true;
      observer.disconnect();
    };
  }, [doc.id, doc.coverUrl, doc.hasCover]);

  const effectiveCover = doc.coverUrl ?? lazyCover;

  if (effectiveCover && !brokenImg) {
    return (
      <div
        ref={containerRef}
        className="relative aspect-[2/3] w-full overflow-hidden rounded-lg bg-surface-panel"
      >
        <img
          src={effectiveCover}
          alt={`Capa de ${doc.title}`}
          loading="lazy"
          onError={() => {
            invalidateCachedCover(doc.id);
            setBrokenImg(true);
          }}
          className="cerne-fade-in h-full w-full object-cover transition-transform duration-300 group-hover:scale-[1.03]"
        />
        {doc.zone === 'vault' && (
          <Lock className="absolute right-2 top-2 h-3.5 w-3.5 rounded bg-black/50 p-0.5 text-vault" />
        )}
      </div>
    );
  }

  return (
    <div
      ref={containerRef}
      className={`relative flex aspect-[2/3] w-full flex-col justify-between overflow-hidden rounded-lg border border-surface-border bg-gradient-to-br p-3.5 ${COVER_ACCENT[doc.format]}`}
    >
      <div className="flex items-center justify-between text-[10px] font-medium tracking-wider text-ink-muted">
        <span>{doc.format}</span>
        {doc.zone === 'vault' && <Lock className="h-3 w-3 text-vault" />}
        {doc.conflict && <AlertTriangle className="h-3 w-3 text-warn" />}
      </div>

      <div className="my-auto text-center">
        <p className="line-clamp-4 font-serif text-sm font-semibold leading-snug text-ink-primary">
          {doc.title}
        </p>
        {doc.author && (
          <p className="mt-1.5 line-clamp-1 text-[11px] text-ink-muted">{doc.author}</p>
        )}
      </div>

      <div className="h-0.5 w-full overflow-hidden rounded-full bg-surface-border/70">
        {doc.readingPercent > 0 && (
          <div
            className="h-full rounded-full bg-accent"
            style={{ width: `${doc.readingPercent}%` }}
          />
        )}
      </div>
    </div>
  );
}

const INITIAL_VISIBLE = 60;
const VISIBLE_STEP = 60;

export function DocumentList({
  documents,
  selectedId,
  onSelect,
  onContextMenu,
  viewMode,
  resetKey,
}: DocumentListProps) {
  const [visibleCount, setVisibleCount] = useState(INITIAL_VISIBLE);
  const sentinelRef = useRef<HTMLDivElement | null>(null);

  // Reseta a janela visível ao trocar filtro, pasta, busca ou ordenação.
  useEffect(() => {
    setVisibleCount(INITIAL_VISIBLE);
  }, [resetKey]);

  useEffect(() => {
    if (visibleCount >= documents.length) return;
    const el = sentinelRef.current;
    if (!el || typeof IntersectionObserver === 'undefined') return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          setVisibleCount((c) => Math.min(documents.length, c + VISIBLE_STEP));
        }
      },
      { rootMargin: '320px' },
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, [visibleCount, documents.length, viewMode]);

  if (documents.length === 0) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center p-12 text-center">
        <FileText className="mb-3 h-8 w-8 text-ink-muted opacity-40" />
        <p className="text-sm text-ink-secondary">Nenhum item encontrado</p>
      </div>
    );
  }

  const visibleDocs = documents.slice(0, visibleCount);
  const hasMore = visibleCount < documents.length;

  if (viewMode === 'grid') {
    return (
      <>
        <div className="grid grid-cols-2 gap-5 p-6 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5">
          {visibleDocs.map((doc) => {
            const selected = doc.id === selectedId;
            return (
              <button
                key={doc.id}
                draggable
                onDragStart={(e) => {
                  e.dataTransfer.setData('application/x-cerne-doc', doc.id);
                  e.dataTransfer.effectAllowed = 'move';
                }}
                onContextMenu={(e) => {
                  e.preventDefault();
                  onContextMenu(e, doc);
                }}
                onClick={() => onSelect(doc.id)}
                className={`group flex flex-col rounded-xl p-1.5 text-left transition-all duration-200 hover:-translate-y-0.5 hover:shadow-md ${
                  selected ? 'ring-2 ring-accent/70' : 'hover:bg-surface-hover/60'
                }`}
              >
                <BookCover doc={doc} />
                <span className="mt-2 truncate px-0.5 text-xs font-medium text-ink-primary">
                  {doc.title}
                </span>
              </button>
            );
          })}
        </div>
        {hasMore && (
          <div ref={sentinelRef} className="pb-8 pt-2 text-center">
            <button
              type="button"
              onClick={() => setVisibleCount((c) => Math.min(documents.length, c + VISIBLE_STEP))}
              className="rounded-lg border border-surface-border bg-surface-card px-4 py-1.5 text-xs text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
            >
              Mostrar mais ({documents.length - visibleCount} restantes)
            </button>
          </div>
        )}
      </>
    );
  }

  return (
    <div className="divide-y divide-surface-border/60">
      {visibleDocs.map((doc) => {
        const selected = doc.id === selectedId;
        return (
          <button
            key={doc.id}
            draggable
            onDragStart={(e) => {
              e.dataTransfer.setData('application/x-cerne-doc', doc.id);
              e.dataTransfer.effectAllowed = 'move';
            }}
            onContextMenu={(e) => {
              e.preventDefault();
              onContextMenu(e, doc);
            }}
            onClick={() => onSelect(doc.id)}
            className={`flex w-full items-center gap-4 px-6 py-3 text-left transition ${
              selected ? 'bg-accent-soft/45' : 'hover:bg-surface-hover/60'
            }`}
          >
            <span className="w-10 shrink-0 text-[10px] font-semibold tracking-wider text-ink-muted">
              {doc.format}
            </span>

            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2">
                <span className="truncate text-sm text-ink-primary">{doc.title}</span>
                {doc.zone === 'vault' && <Lock className="h-3 w-3 shrink-0 text-vault" />}
                {doc.conflict && <AlertTriangle className="h-3 w-3 shrink-0 text-warn" />}
              </div>
              <div className="truncate text-[11px] text-ink-muted">
                {doc.author ? `${doc.author} · ` : ''}
                {doc.logicalPath}
              </div>
            </div>

            {doc.readingPercent > 0 && (
              <span className="hidden text-[11px] text-ink-muted sm:inline">
                {doc.readingPercent}%
              </span>
            )}
            <span className="hidden w-16 text-right text-[11px] text-ink-muted md:inline">
              {formatBytes(doc.sizeBytes)}
            </span>
            <span className="w-4 shrink-0 text-right">
              {doc.downloaded ? (
                <CheckCircle2 className="h-3.5 w-3.5 text-accent/80" />
              ) : (
                <Cloud className="h-3.5 w-3.5 text-ink-muted/60" />
              )}
            </span>
          </button>
        );
      })}
      {hasMore && (
        <div ref={sentinelRef} className="py-4 text-center">
          <button
            type="button"
            onClick={() => setVisibleCount((c) => Math.min(documents.length, c + VISIBLE_STEP))}
            className="rounded-lg border border-surface-border bg-surface-card px-4 py-1.5 text-xs text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
          >
            Mostrar mais ({documents.length - visibleCount} restantes)
          </button>
        </div>
      )}
    </div>
  );
}
