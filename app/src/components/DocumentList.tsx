import { AlertTriangle, CheckCircle2, Cloud, FileText, Lock, Star } from 'lucide-react';
import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { formatBytes, type LibraryDocument } from '../lib/cerneApi';
import {
  getCachedCover,
  getCoverProtocolUrl,
  invalidateCachedCover,
  loadCoverLazy,
} from '../lib/coverCache';
import { extractSmartDocSummary } from '../lib/metadataEnricher';
import { isTauriRuntime } from '../lib/tauriBridge';

interface DocumentListProps {
  documents: LibraryDocument[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  onOpen?: (id: string) => void;
  onContextMenu: (e: React.MouseEvent, doc: LibraryDocument) => void;
  viewMode: 'list' | 'grid';
  coverSize?: 'compact' | 'normal' | 'large';
  resetKey?: string;
  emptyContext?: {
    kind: 'search' | 'filter' | 'favorites' | 'trash' | 'default';
    query?: string;
    onClear?: () => void;
  };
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
  const isTauri = isTauriRuntime();
  const protocolUrl =
    isTauri && doc.hasCover && !doc.coverUrl
      ? getCoverProtocolUrl(doc.id, doc.coverVersion)
      : null;
  const [lazyCover, setLazyCover] = useState<string | null>(() => {
    if (doc.coverUrl) return doc.coverUrl;
    if (protocolUrl) return protocolUrl;
    if (doc.hasCover) return getCachedCover(doc.id, doc.coverVersion) ?? null;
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
    if (isTauri) {
      setLazyCover(getCoverProtocolUrl(doc.id, doc.coverVersion));
      return;
    }
    const cached = getCachedCover(doc.id, doc.coverVersion);
    if (cached !== undefined) {
      setLazyCover(cached);
      return;
    }
    let cancelled = false;
    void loadCoverLazy(doc.id).then((url) => {
      if (!cancelled) setLazyCover(url);
    });
    return () => {
      cancelled = true;
    };
  }, [doc.id, doc.coverUrl, doc.hasCover, doc.coverVersion, isTauri]);

  const effectiveCover = doc.coverUrl ?? lazyCover;

  if (effectiveCover && !brokenImg) {
    return (
      <div className="relative aspect-[2/3] w-full overflow-hidden rounded-lg bg-surface-panel shadow-md ring-1 ring-black/10">
        <img
          src={effectiveCover}
          alt={`Capa de ${doc.title}`}
          loading="lazy"
          decoding="async"
          onError={() => {
            invalidateCachedCover(doc.id, doc.coverVersion);
            setBrokenImg(true);
          }}
          className="cerne-fade-in h-full w-full object-cover transition-transform duration-300 group-hover:scale-[1.03]"
        />
        {doc.favorite && (
          <Star
            className="absolute left-2 top-2 h-3.5 w-3.5 rounded bg-black/45 p-0.5 text-amber-300"
            fill="currentColor"
          />
        )}
        {doc.zone === 'vault' && (
          <Lock className="absolute right-2 top-2 h-3.5 w-3.5 rounded bg-black/50 p-0.5 text-vault" />
        )}
        {doc.readingPercent > 0 && (
          <div className="absolute inset-x-0 bottom-0 h-1 bg-black/35">
            <div
              className="h-full bg-accent transition-[width] duration-300"
              style={{ width: `${doc.readingPercent}%` }}
            />
          </div>
        )}
      </div>
    );
  }

  return (
    <div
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

interface DocItemProps {
  doc: LibraryDocument;
  selected: boolean;
  onSelect: (id: string) => void;
  onOpen?: (id: string) => void;
  onContextMenu: (e: React.MouseEvent, doc: LibraryDocument) => void;
  onTouchStartDoc: (e: React.TouchEvent<HTMLButtonElement>, doc: LibraryDocument) => void;
  onTouchMoveDoc: (e: React.TouchEvent<HTMLButtonElement>) => void;
  onTouchEndDoc: () => void;
  consumeLongPress: () => boolean;
}

const GridDocCard = memo(function GridDocCard({
  doc,
  selected,
  onSelect,
  onOpen,
  onContextMenu,
  onTouchStartDoc,
  onTouchMoveDoc,
  onTouchEndDoc,
  consumeLongPress,
}: DocItemProps) {
  return (
    <button
      draggable
      onDragStart={(e) => {
        e.dataTransfer.setData('application/x-cerne-doc', doc.id);
        e.dataTransfer.effectAllowed = 'move';
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        onContextMenu(e, doc);
      }}
      onTouchStart={(e) => onTouchStartDoc(e, doc)}
      onTouchMove={onTouchMoveDoc}
      onTouchEnd={onTouchEndDoc}
      onTouchCancel={onTouchEndDoc}
      onClick={() => {
        if (consumeLongPress()) return;
        onSelect(doc.id);
      }}
      onDoubleClick={() => {
        if (!doc.deletedAt) onOpen?.(doc.id);
      }}
      style={{
        contentVisibility: 'auto',
        containIntrinsicSize: '240px',
      }}
      className={`group flex flex-col rounded-xl p-1.5 text-left transition-transform duration-200 hover:-translate-y-0.5 hover:shadow-md ${
        selected ? 'ring-2 ring-accent/70' : 'hover:bg-surface-hover/60'
      }`}
    >
      <BookCover doc={doc} />
      <span className="mt-2 line-clamp-2 min-h-[2rem] break-words px-0.5 text-xs font-medium leading-snug text-ink-primary">
        {doc.title}
      </span>
    </button>
  );
});

const ListDocRow = memo(function ListDocRow({
  doc,
  selected,
  onSelect,
  onOpen,
  onContextMenu,
  onTouchStartDoc,
  onTouchMoveDoc,
  onTouchEndDoc,
  consumeLongPress,
}: DocItemProps) {
  const smart = useMemo(
    () => extractSmartDocSummary(doc.title, doc.excerpt, doc.format),
    [doc.title, doc.excerpt, doc.format],
  );
  const showSmartBadge =
    smart.docType === 'Boleto' ||
    smart.docType === 'Nota Fiscal' ||
    smart.docType === 'Contrato' ||
    smart.docType === 'Relatório';

  return (
    <button
      draggable
      onDragStart={(e) => {
        e.dataTransfer.setData('application/x-cerne-doc', doc.id);
        e.dataTransfer.effectAllowed = 'move';
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        onContextMenu(e, doc);
      }}
      onTouchStart={(e) => onTouchStartDoc(e, doc)}
      onTouchMove={onTouchMoveDoc}
      onTouchEnd={onTouchEndDoc}
      onTouchCancel={onTouchEndDoc}
      onClick={() => {
        if (consumeLongPress()) return;
        onSelect(doc.id);
      }}
      onDoubleClick={() => {
        if (!doc.deletedAt) onOpen?.(doc.id);
      }}
      style={{
        contentVisibility: 'auto',
        containIntrinsicSize: '64px',
      }}
      className={`flex w-full items-start gap-3 px-4 py-3 text-left transition-colors sm:gap-4 sm:px-6 ${
        selected ? 'bg-accent-soft/45' : 'hover:bg-surface-hover/60'
      }`}
    >
      <span className="w-10 shrink-0 pt-0.5 text-[10px] font-semibold tracking-wider text-ink-muted">
        {doc.format}
      </span>

      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-x-1.5">
          <span className="line-clamp-1 break-words text-sm leading-snug text-ink-primary">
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
        <span className="hidden text-[11px] text-ink-muted sm:inline">{doc.readingPercent}%</span>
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
});

const VIRTUALIZE_THRESHOLD = 48;
const BASE_LIST_ROW_HEIGHT = 64;
const LIST_OVERSCAN = 8;
const GRID_OVERSCAN_ROWS = 3;

function readRootRemScale(): number {
  if (typeof window === 'undefined' || typeof document === 'undefined') return 1;
  const px = parseFloat(window.getComputedStyle(document.documentElement).fontSize);
  return Number.isFinite(px) && px > 0 ? px / 16 : 1;
}

function computeGridMetrics(
  viewportWidth: number,
  containerWidth: number,
  coverSize: 'compact' | 'normal' | 'large',
  remScale: number,
): { cols: number; rowHeight: number } {
  let cols: number;
  let gap: number;
  let pad: number;
  if (coverSize === 'compact') {
    cols =
      viewportWidth >= 1280
        ? 8
        : viewportWidth >= 1024
          ? 6
          : viewportWidth >= 768
            ? 5
            : viewportWidth >= 640
              ? 4
              : 3;
    gap = viewportWidth >= 640 ? 16 : 12;
    pad = viewportWidth >= 640 ? 20 : 12;
  } else if (coverSize === 'large') {
    cols = viewportWidth >= 1280 ? 4 : viewportWidth >= 1024 ? 3 : 2;
    gap = 20;
    pad = 20;
  } else {
    cols =
      viewportWidth >= 1280 ? 5 : viewportWidth >= 1024 ? 4 : viewportWidth >= 640 ? 3 : 2;
    gap = viewportWidth >= 640 ? 20 : 16;
    pad = viewportWidth >= 640 ? 24 : 16;
  }
  const usable = Math.max(240, containerWidth - pad * 2 - gap * (cols - 1));
  const cardW = usable / cols;
  const coverH = cardW * 1.5;
  const titleAndPadding = Math.round(54 * remScale);
  const rowHeight = Math.max(170, Math.round(coverH + titleAndPadding + gap));
  return { cols, rowHeight };
}

export const DocumentList = memo(function DocumentList({
  documents,
  selectedId,
  onSelect,
  onOpen,
  onContextMenu,
  viewMode,
  coverSize = 'normal',
  resetKey,
  emptyContext,
}: DocumentListProps) {
  const rootRef = useRef<HTMLDivElement | null>(null);
  const lpTimerRef = useRef<number | null>(null);
  const lpStartRef = useRef<{ x: number; y: number } | null>(null);
  const lpFiredRef = useRef(false);
  const onContextMenuRef = useRef(onContextMenu);
  onContextMenuRef.current = onContextMenu;

  const [scrollState, setScrollState] = useState({
    scrollTop: 0,
    viewportHeight: 800,
    containerWidth: 960,
    viewportWidth: typeof window !== 'undefined' ? window.innerWidth : 1024,
    remScale: readRootRemScale(),
  });

  const cancelCardLp = useCallback(() => {
    if (lpTimerRef.current !== null) {
      window.clearTimeout(lpTimerRef.current);
      lpTimerRef.current = null;
    }
    lpStartRef.current = null;
  }, []);

  const handleTouchStartDoc = useCallback(
    (e: React.TouchEvent<HTMLButtonElement>, doc: LibraryDocument) => {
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
        onContextMenuRef.current(synth, doc);
      }, 500);
    },
    [cancelCardLp],
  );

  const handleTouchMoveDoc = useCallback(
    (e: React.TouchEvent<HTMLButtonElement>) => {
      const t = e.touches[0];
      if (!t || !lpStartRef.current) return;
      if (Math.hypot(t.clientX - lpStartRef.current.x, t.clientY - lpStartRef.current.y) > 12) {
        cancelCardLp();
      }
    },
    [cancelCardLp],
  );

  const consumeLongPress = useCallback(() => {
    if (lpFiredRef.current) {
      lpFiredRef.current = false;
      return true;
    }
    return false;
  }, []);

  useEffect(() => {
    return () => {
      cancelCardLp();
    };
  }, [cancelCardLp]);

  // Ao trocar filtro/busca/ordenação, volta o scroll para o topo suavemente.
  useEffect(() => {
    const scroller = rootRef.current?.closest('[data-cerne-scroll-container]') as HTMLElement | null;
    if (scroller && scroller.scrollTop > 0) {
      scroller.scrollTop = 0;
    }
  }, [resetKey]);

  const shouldVirtualize = documents.length > VIRTUALIZE_THRESHOLD;

  useEffect(() => {
    if (!shouldVirtualize) return;
    const el = rootRef.current;
    if (!el) return;
    const scroller = el.closest('[data-cerne-scroll-container]') as HTMLElement | null;
    if (!scroller) return;

    let rafId: number | null = null;
    const measure = () => {
      rafId = null;
      const offsetTop =
        el.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop;
      const relScroll = Math.max(0, scroller.scrollTop - offsetTop);
      const vh = scroller.clientHeight || 800;
      const cw = el.clientWidth || scroller.clientWidth || 960;
      const vw = window.innerWidth || cw;
      const remScale = readRootRemScale();
      setScrollState((prev) =>
        Math.abs(prev.scrollTop - relScroll) < 24 &&
        prev.viewportHeight === vh &&
        prev.containerWidth === cw &&
        prev.viewportWidth === vw &&
        Math.abs(prev.remScale - remScale) < 0.01
          ? prev
          : {
              scrollTop: relScroll,
              viewportHeight: vh,
              containerWidth: cw,
              viewportWidth: vw,
              remScale,
            },
      );
    };

    const schedule = () => {
      if (rafId === null) {
        rafId = window.requestAnimationFrame(measure);
      }
    };

    measure();
    scroller.addEventListener('scroll', schedule, { passive: true });
    let ro: ResizeObserver | null = null;
    if (typeof ResizeObserver !== 'undefined') {
      ro = new ResizeObserver(schedule);
      ro.observe(scroller);
      ro.observe(el);
    }
    return () => {
      scroller.removeEventListener('scroll', schedule);
      ro?.disconnect();
      if (rafId !== null) window.cancelAnimationFrame(rafId);
    };
  }, [shouldVirtualize, viewMode, coverSize, documents.length]);

  if (documents.length === 0) {
    const kind = emptyContext?.kind ?? 'default';
    const title =
      kind === 'search'
        ? `Nenhum resultado para "${emptyContext?.query ?? ''}"`
        : kind === 'filter'
          ? 'Nenhum arquivo neste formato'
          : kind === 'favorites'
            ? 'Nenhum favorito ainda'
            : kind === 'trash'
              ? 'A lixeira está vazia'
              : 'Nenhum item por aqui';
    const subtitle =
      kind === 'search'
        ? 'Tente outro termo ou limpe a busca para ver toda a biblioteca.'
        : kind === 'filter'
          ? 'Limpe o filtro de formato para visualizar os demais documentos.'
          : kind === 'favorites'
            ? 'Marque livros ou notas com a estrela nos detalhes ou no menu do item.'
            : kind === 'trash'
              ? 'Itens excluídos aparecerão aqui antes da remoção permanente.'
              : 'Use o botão Importar no topo ou mude o filtro para visualizar seus arquivos.';
    const actionLabel =
      kind === 'search'
        ? 'Limpar busca'
        : kind === 'filter'
          ? 'Mostrar todos os formatos'
          : null;
    return (
      <div className="flex flex-1 flex-col items-center justify-center p-10 text-center">
        <div className="mb-3 flex h-14 w-14 items-center justify-center rounded-2xl border border-surface-border bg-surface-panel">
          <FileText className="h-6 w-6 text-ink-muted opacity-60" />
        </div>
        <p className="text-sm font-medium text-ink-primary">{title}</p>
        <p className="mt-1 max-w-xs text-xs text-ink-muted">{subtitle}</p>
        {actionLabel && emptyContext?.onClear && (
          <button
            type="button"
            onClick={emptyContext.onClear}
            className="mt-4 rounded-lg border border-surface-border bg-surface-card px-3.5 py-1.5 text-xs font-medium text-ink-primary transition hover:bg-surface-hover"
          >
            {actionLabel}
          </button>
        )}
      </div>
    );
  }

  if (viewMode === 'grid') {
    const gridCls =
      coverSize === 'compact'
        ? 'grid grid-cols-3 gap-3 p-3 sm:grid-cols-4 sm:gap-4 sm:p-5 md:grid-cols-5 lg:grid-cols-6 xl:grid-cols-8'
        : coverSize === 'large'
          ? 'grid grid-cols-2 gap-5 p-5 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4'
          : 'grid grid-cols-2 gap-4 p-4 sm:grid-cols-3 sm:gap-5 sm:p-6 lg:grid-cols-4 xl:grid-cols-5';

    let startIdx = 0;
    let endIdx = documents.length;
    let topPad = 0;
    let bottomPad = 0;

    if (shouldVirtualize) {
      const { cols, rowHeight } = computeGridMetrics(
        scrollState.viewportWidth,
        scrollState.containerWidth,
        coverSize,
        scrollState.remScale,
      );
      const totalRows = Math.ceil(documents.length / cols);
      const startRow = Math.max(
        0,
        Math.floor(scrollState.scrollTop / rowHeight) - GRID_OVERSCAN_ROWS,
      );
      const endRow = Math.min(
        totalRows,
        Math.ceil((scrollState.scrollTop + scrollState.viewportHeight) / rowHeight) +
          GRID_OVERSCAN_ROWS,
      );
      startIdx = startRow * cols;
      endIdx = Math.min(documents.length, endRow * cols);
      topPad = startRow * rowHeight;
      bottomPad = Math.max(0, (totalRows - endRow) * rowHeight);
    }

    const visibleDocs = documents.slice(startIdx, endIdx);

    return (
      <div ref={rootRef}>
        {topPad > 0 && <div style={{ height: topPad }} aria-hidden="true" />}
        <div className={gridCls}>
          {visibleDocs.map((doc) => (
            <GridDocCard
              key={doc.id}
              doc={doc}
              selected={doc.id === selectedId}
              onSelect={onSelect}
              onOpen={onOpen}
              onContextMenu={onContextMenu}
              onTouchStartDoc={handleTouchStartDoc}
              onTouchMoveDoc={handleTouchMoveDoc}
              onTouchEndDoc={cancelCardLp}
              consumeLongPress={consumeLongPress}
            />
          ))}
        </div>
        {bottomPad > 0 && <div style={{ height: bottomPad }} aria-hidden="true" />}
      </div>
    );
  }

  let startRow = 0;
  let endRow = documents.length;
  let topPad = 0;
  let bottomPad = 0;

  if (shouldVirtualize) {
    const listRowHeight = Math.max(48, Math.round(BASE_LIST_ROW_HEIGHT * scrollState.remScale));
    startRow = Math.max(0, Math.floor(scrollState.scrollTop / listRowHeight) - LIST_OVERSCAN);
    endRow = Math.min(
      documents.length,
      Math.ceil((scrollState.scrollTop + scrollState.viewportHeight) / listRowHeight) +
        LIST_OVERSCAN,
    );
    topPad = startRow * listRowHeight;
    bottomPad = Math.max(0, (documents.length - endRow) * listRowHeight);
  }

  const visibleDocs = documents.slice(startRow, endRow);

  return (
    <div ref={rootRef} className="divide-y divide-surface-border/60">
      {topPad > 0 && <div style={{ height: topPad }} aria-hidden="true" />}
      {visibleDocs.map((doc) => (
        <ListDocRow
          key={doc.id}
          doc={doc}
          selected={doc.id === selectedId}
          onSelect={onSelect}
          onOpen={onOpen}
          onContextMenu={onContextMenu}
          onTouchStartDoc={handleTouchStartDoc}
          onTouchMoveDoc={handleTouchMoveDoc}
          onTouchEndDoc={cancelCardLp}
          consumeLongPress={consumeLongPress}
        />
      ))}
      {bottomPad > 0 && <div style={{ height: bottomPad }} aria-hidden="true" />}
    </div>
  );
});
