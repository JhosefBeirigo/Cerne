import { AlertTriangle, CheckCircle2, Cloud, FileText, Lock, Star } from 'lucide-react';
import { memo, useEffect, useRef, useState } from 'react';
import { formatBytes, type LibraryDocument } from '../lib/cerneApi';
import { getCachedCover, invalidateCachedCover, loadCoverLazy } from '../lib/coverCache';
import { extractSmartDocSummary } from '../lib/metadataEnricher';

interface DocumentListProps {
  documents: LibraryDocument[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  onContextMenu: (e: React.MouseEvent, doc: LibraryDocument) => void;
  viewMode: 'list' | 'grid';
  coverSize?: 'compact' | 'normal' | 'large';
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

const BookCover = memo(function BookCover({ doc }: { doc: LibraryDocument }) {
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
        className="relative aspect-[2/3] w-full overflow-hidden rounded-lg bg-surface-panel shadow-md ring-1 ring-black/10"
      >
        <img
          src={effectiveCover}
          alt={`Capa de ${doc.title}`}
          loading="lazy"
          decoding="async"
          onError={() => {
            invalidateCachedCover(doc.id);
            setBrokenImg(true);
          }}
          className="cerne-fade-in h-full w-full object-cover transition-transform duration-300 group-hover:scale-[1.03]"
        />
        {doc.favorite && (
          <Star className="absolute left-2 top-2 h-3.5 w-3.5 rounded bg-black/45 p-0.5 text-amber-300" fill="currentColor" />
        )}
        {doc.zone === 'vault' && (
          <Lock className="absolute right-2 top-2 h-3.5 w-3.5 rounded bg-black/50 p-0.5 text-vault" />
        )}
        {doc.readingPercent > 0 && (
          <div className="absolute inset-x-0 bottom-0 h-1 bg-black/35">
            <div
              className="h-full bg-accent transition-all duration-300"
              style={{ width: `${doc.readingPercent}%` }}
            />
          </div>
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
        <p className="break-words font-serif text-sm font-semibold leading-snug text-ink-primary">
          {doc.title}
        </p>
        {doc.author && (
          <p className="mt-1.5 break-words text-[11px] text-ink-muted">{doc.author}</p>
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
});

const INITIAL_VISIBLE = 60;
const VISIBLE_STEP = 60;

export function DocumentList({
  documents,
  selectedId,
  onSelect,
  onContextMenu,
  viewMode,
  coverSize = 'normal',
  resetKey,
}: DocumentListProps) {
  const [visibleCount, setVisibleCount] = useState(INITIAL_VISIBLE);
  const sentinelRef = useRef<HTMLDivElement | null>(null);
  const lpTimerRef = useRef<number | null>(null);
  const lpStartRef = useRef<{ x: number; y: number } | null>(null);
  const lpFiredRef = useRef(false);

  const cancelCardLp = () => {
    if (lpTimerRef.current !== null) {
      window.clearTimeout(lpTimerRef.current);
      lpTimerRef.current = null;
    }
    lpStartRef.current = null;
  };

  const makeCardTouchHandlers = (doc: LibraryDocument) => ({
    onTouchStart: (e: React.TouchEvent<HTMLButtonElement>) => {
      const t = e.touches[0];
      if (!t) return;
      lpFiredRef.current = false;
      cancelCardLp();
      const cx = t.clientX;
      const cy = t.clientY;
      lpStartRef.current = { x: cx, y: cy };
      lpTimerRef.current = window.setTimeout(() => {
        lpFiredRef.current = true;
        lpTimerRef.current = null;
        const synth = {
          preventDefault: () => {},
          stopPropagation: () => {},
          clientX: cx,
          clientY: cy,
        } as unknown as React.MouseEvent;
        onContextMenu(synth, doc);
      }, 500);
    },
    onTouchMove: (e: React.TouchEvent<HTMLButtonElement>) => {
      const t = e.touches[0];
      if (!t || !lpStartRef.current) return;
      if (Math.hypot(t.clientX - lpStartRef.current.x, t.clientY - lpStartRef.current.y) > 12) {
        cancelCardLp();
      }
    },
    onTouchEnd: cancelCardLp,
    onTouchCancel: cancelCardLp,
  });

  // Reseta a janela visível ao trocar filtro, pasta, busca ou ordenação.
  useEffect(() => {
    setVisibleCount(INITIAL_VISIBLE);
  }, [resetKey]);

  useEffect(() => {
    return () => {
      cancelCardLp();
    };
  }, []);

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
      <div className="flex flex-1 flex-col items-center justify-center p-10 text-center">
        <div className="mb-3 flex h-14 w-14 items-center justify-center rounded-2xl border border-surface-border bg-surface-panel">
          <FileText className="h-6 w-6 text-ink-muted opacity-60" />
        </div>
        <p className="text-sm font-medium text-ink-primary">Nenhum item por aqui</p>
        <p className="mt-1 max-w-xs text-xs text-ink-muted">
          Use o botão <strong>Importar</strong> no topo ou mude o filtro para visualizar seus arquivos.
        </p>
      </div>
    );
  }

  const visibleDocs = documents.slice(0, visibleCount);
  const hasMore = visibleCount < documents.length;

  if (viewMode === 'grid') {
    const gridCls =
      coverSize === 'compact'
        ? 'grid grid-cols-3 gap-3 p-3 sm:grid-cols-4 sm:gap-4 sm:p-5 md:grid-cols-5 lg:grid-cols-6 xl:grid-cols-8'
        : coverSize === 'large'
          ? 'grid grid-cols-2 gap-5 p-5 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4'
          : 'grid grid-cols-2 gap-4 p-4 sm:grid-cols-3 sm:gap-5 sm:p-6 lg:grid-cols-4 xl:grid-cols-5';
    return (
      <>
        <div className={gridCls}>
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
                {...makeCardTouchHandlers(doc)}
                onClick={() => {
                  if (lpFiredRef.current) {
                    lpFiredRef.current = false;
                    return;
                  }
                  onSelect(doc.id);
                }}
                className={`group flex flex-col rounded-xl p-1.5 text-left transition-all duration-200 hover:-translate-y-0.5 hover:shadow-md ${
                  selected ? 'ring-2 ring-accent/70' : 'hover:bg-surface-hover/60'
                }`}
              >
                <BookCover doc={doc} />
                <span className="mt-2 whitespace-normal break-words px-0.5 text-xs font-medium leading-snug text-ink-primary">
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
        const smart = extractSmartDocSummary(doc.title, doc.excerpt, doc.format);
        const showSmartBadge =
          smart.docType === 'Boleto' ||
          smart.docType === 'Nota Fiscal' ||
          smart.docType === 'Contrato' ||
          smart.docType === 'Relatório';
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
            {...makeCardTouchHandlers(doc)}
            onClick={() => {
              if (lpFiredRef.current) {
                lpFiredRef.current = false;
                return;
              }
              onSelect(doc.id);
            }}
            className={`flex w-full items-start gap-3 px-4 py-3 text-left transition sm:gap-4 sm:px-6 ${
              selected ? 'bg-accent-soft/45' : 'hover:bg-surface-hover/60'
            }`}
          >
            <span className="w-10 shrink-0 pt-0.5 text-[10px] font-semibold tracking-wider text-ink-muted">
              {doc.format}
            </span>

            <div className="min-w-0 flex-1">
              <div className="flex flex-wrap items-start gap-x-1.5 gap-y-0.5">
                <span className="whitespace-normal break-words text-sm leading-snug text-ink-primary">
                  {doc.title}
                </span>
                {doc.favorite && <Star className="h-3 w-3 shrink-0 text-amber-400" fill="currentColor" />}
                {showSmartBadge && (
                  <span className="hidden shrink-0 rounded bg-accent-soft px-1.5 py-0.5 text-[9px] font-semibold text-accent sm:inline">
                    {smart.docType}
                  </span>
                )}
                {doc.zone === 'vault' && <Lock className="h-3 w-3 shrink-0 text-vault" />}
                {doc.conflict && <AlertTriangle className="h-3 w-3 shrink-0 text-warn" />}
              </div>
              <div className="truncate text-[11px] text-ink-muted">
                {smart.amount ? `${smart.amount} · ` : ''}
                {smart.dueDate ? `Venc. ${smart.dueDate} · ` : ''}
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
