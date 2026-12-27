import { ChevronLeft, ChevronRight, List } from 'lucide-react';
import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
} from 'react';
import type {
  FoliateRelocateDetail,
  FoliateTocItem,
  FoliateViewElement,
} from 'foliate-js/view.js';

export interface EpubBookHandle {
  prev: () => void;
  next: () => void;
  goToChapter: (index: number) => void;
  goToPercent: (percent: number) => void;
}

export interface EpubBookReaderProps {
  data: ArrayBuffer;
  initialCfi?: string | null;
  initialChapterIndex?: number;
  layoutMode?: 'paged' | 'scroll';
  bgColor: string;
  textColor: string;
  fontFamily: string;
  fontSize: number;
  lineHeight: number;
  maxWidth: number;
  onProgress: (percent: number, page: number, totalPages: number, cfi?: string) => void;
  onToggleChrome: () => void;
  onScrollTop?: () => void;
}

interface FlatTocItem {
  label: string;
  href: string;
  depth: number;
}

function flattenToc(items: FoliateTocItem[] | undefined | null, depth = 0): FlatTocItem[] {
  if (!items || !Array.isArray(items)) return [];
  const out: FlatTocItem[] = [];
  for (const item of items) {
    const label = (item.label ?? '').replace(/\s+/g, ' ').trim();
    if (label && item.href) {
      out.push({ label, href: item.href, depth });
    }
    if (item.subitems && item.subitems.length > 0) {
      out.push(...flattenToc(item.subitems, depth + 1));
    }
  }
  return out;
}

function buildStyles(opts: {
  bgColor: string;
  textColor: string;
  fontFamily: string;
  fontSize: number;
  lineHeight: number;
}): string {
  return `
    @namespace epub "http://www.idpf.org/2007/ops";
    html {
      color-scheme: light dark;
      background: ${opts.bgColor} !important;
      color: ${opts.textColor} !important;
    }
    body {
      background: ${opts.bgColor} !important;
      color: ${opts.textColor} !important;
      font-family: ${opts.fontFamily} !important;
      font-size: ${opts.fontSize}px !important;
      line-height: ${opts.lineHeight} !important;
      overflow-wrap: break-word;
      -webkit-text-size-adjust: 100%;
    }
    p {
      text-align: justify;
      hyphens: auto;
      -webkit-hyphens: auto;
      margin-top: 0.45em;
      margin-bottom: 0.45em;
    }
    a, a:link, a:visited {
      color: inherit;
    }
    img, svg, image {
      max-width: 100% !important;
      height: auto !important;
    }
    pre, code {
      white-space: pre-wrap;
    }
  `;
}

/**
 * Leitor de EPUB (e MOBI/AZW3/FB2/CBZ) powered by **foliate-js** (MIT) —
 * o mesmo motor usado pelo Foliate e pelo Readest.
 * Paginação real por colunas, rolagem contínua, TOC aninhado, CFI e gestos nativos.
 */
const EpubBookReader = forwardRef<EpubBookHandle, EpubBookReaderProps>(function EpubBookReader(
  {
    data,
    initialCfi,
    initialChapterIndex,
    layoutMode = 'paged',
    bgColor,
    textColor,
    fontFamily,
    fontSize,
    lineHeight,
    maxWidth,
    onProgress,
    onToggleChrome,
  },
  ref,
) {
  const hostRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<FoliateViewElement | null>(null);
  const onProgressRef = useRef(onProgress);
  onProgressRef.current = onProgress;
  const onToggleChromeRef = useRef(onToggleChrome);
  onToggleChromeRef.current = onToggleChrome;
  const layoutModeRef = useRef(layoutMode);
  layoutModeRef.current = layoutMode;
  const initialCfiRef = useRef(initialCfi);
  initialCfiRef.current = initialCfi;
  const initialChapterIndexRef = useRef(initialChapterIndex);
  initialChapterIndexRef.current = initialChapterIndex;
  const stylesRef = useRef({ bgColor, textColor, fontFamily, fontSize, lineHeight });
  stylesRef.current = { bgColor, textColor, fontFamily, fontSize, lineHeight };

  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [toc, setToc] = useState<FlatTocItem[]>([]);
  const [tocOpen, setTocOpen] = useState(false);
  const [activeLabel, setActiveLabel] = useState<string>('');
  const [activeHref, setActiveHref] = useState<string>('');
  const [locText, setLocText] = useState<string>('');

  const handlePrev = useCallback(() => {
    void viewRef.current?.prev?.();
  }, []);

  const handleNext = useCallback(() => {
    void viewRef.current?.next?.();
  }, []);

  const handleGoToHref = useCallback((href: string) => {
    setTocOpen(false);
    void viewRef.current?.goTo?.(href);
  }, []);

  useImperativeHandle(
    ref,
    () => ({
      prev: () => handlePrev(),
      next: () => handleNext(),
      goToChapter: (index: number) => {
        const view = viewRef.current;
        if (!view) return;
        const total = view.book?.sections?.length ?? 0;
        const clamped = Math.max(0, Math.min(Math.max(0, total - 1), index));
        void view.goTo(clamped);
      },
      goToPercent: (percent: number) => {
        const frac = Math.min(1, Math.max(0, percent / 100));
        void viewRef.current?.goToFraction?.(frac);
      },
    }),
    [handlePrev, handleNext],
  );

  // Inicializa o custom element <foliate-view> uma vez por `data`.
  useEffect(() => {
    let cancelled = false;
    const host = hostRef.current;
    if (!host) return;

    setLoading(true);
    setError(null);
    setToc([]);
    setTocOpen(false);
    setActiveLabel('');
    setActiveHref('');
    setLocText('');

    let view: FoliateViewElement | null = null;

    void (async () => {
      try {
        await import('foliate-js/view.js');
        if (cancelled) return;

        view = document.createElement('foliate-view') as FoliateViewElement;
        view.style.display = 'block';
        view.style.width = '100%';
        view.style.height = '100%';

        host.innerHTML = '';
        host.appendChild(view);
        viewRef.current = view;

        // Listeners do foliate-js
        const onRelocate = (ev: Event) => {
          const detail = (ev as CustomEvent<FoliateRelocateDetail>).detail;
          if (!detail) return;
          const fraction =
            typeof detail.fraction === 'number' && Number.isFinite(detail.fraction)
              ? detail.fraction
              : 0;
          const pct = Math.min(100, Math.max(0, Math.round(fraction * 100)));
          const secCurrent = (detail.section?.current ?? 0) + 1;
          const secTotal = Math.max(1, detail.section?.total ?? 1);
          const locCurrent = detail.location?.current;
          const locTotal = detail.location?.total;

          if (detail.tocItem?.label) {
            setActiveLabel(detail.tocItem.label.replace(/\s+/g, ' ').trim());
            setActiveHref(detail.tocItem.href ?? '');
          } else if (secTotal > 0) {
            setActiveLabel(`Seção ${secCurrent}`);
          }

          if (typeof locCurrent === 'number' && typeof locTotal === 'number' && locTotal > 0) {
            setLocText(`${locCurrent + 1}/${locTotal} · ${pct}%`);
          } else {
            setLocText(`${pct}%`);
          }

          onProgressRef.current(pct, secCurrent, secTotal, detail.cfi);
        };

        const onLoad = (ev: Event) => {
          const detail = (ev as CustomEvent<{ doc?: Document }>).detail;
          const doc = detail?.doc;
          if (!doc) return;

          let touchStart: { x: number; y: number } | null = null;
          doc.addEventListener(
            'touchstart',
            (te) => {
              const t = te.touches[0];
              if (t) touchStart = { x: t.clientX, y: t.clientY };
            },
            { passive: true },
          );
          doc.addEventListener(
            'touchend',
            (te) => {
              const start = touchStart;
              touchStart = null;
              const t = te.changedTouches[0];
              if (!start || !t || layoutModeRef.current !== 'paged') return;
              const dx = t.clientX - start.x;
              const dy = t.clientY - start.y;
              if (Math.abs(dx) > 42 && Math.abs(dx) > Math.abs(dy) * 1.4) {
                if (dx < 0) void view?.next?.();
                else void view?.prev?.();
              }
            },
            { passive: true },
          );

          doc.addEventListener('click', (ce) => {
            const target = ce.target as HTMLElement | null;
            if (target?.closest?.('a')) return;
            const sel = doc.getSelection?.()?.toString();
            if (sel && sel.length > 0) return;

            if (layoutModeRef.current !== 'paged') {
              onToggleChromeRef.current();
              return;
            }
            const width = doc.defaultView?.innerWidth || window.innerWidth || 1;
            const relX = ce.clientX / width;
            if (relX < 0.28) {
              void view?.prev?.();
            } else if (relX > 0.72) {
              void view?.next?.();
            } else {
              onToggleChromeRef.current();
            }
          });

          doc.addEventListener('keydown', (ke) => {
            if (ke.key === 'ArrowRight' || ke.key === 'PageDown') {
              ke.preventDefault();
              void view?.next?.();
            } else if (ke.key === 'ArrowLeft' || ke.key === 'PageUp') {
              ke.preventDefault();
              void view?.prev?.();
            }
          });
        };

        view.addEventListener('relocate', onRelocate);
        view.addEventListener('load', onLoad);

        const blob = new Blob([data.slice(0)], { type: 'application/epub+zip' });
        const file = new File([blob], 'book.epub', { type: 'application/epub+zip' });
        await view.open(file);
        if (cancelled) {
          view.close();
          return;
        }

        // Aplica modo (paginado vs rolagem), margens e estilos antes de exibir.
        const renderer = view.renderer;
        if (renderer) {
          renderer.setAttribute(
            'flow',
            layoutModeRef.current === 'scroll' ? 'scrolled' : 'paginated',
          );
          renderer.setAttribute('gap', '5%');
          renderer.setAttribute('margin', '20px');
          renderer.setAttribute('max-inline-size', `${Math.max(480, maxWidth)}px`);
          renderer.setAttribute('max-column-count', '1');
          renderer.setStyles?.(buildStyles(stylesRef.current));
        }

        const flatToc = flattenToc(view.book?.toc);
        setToc(flatToc);

        const savedCfi = initialCfiRef.current;
        const canUseCfi = Boolean(savedCfi && savedCfi.startsWith('epubcfi('));
        if (canUseCfi && savedCfi) {
          await view.init({ lastLocation: savedCfi });
        } else if (
          typeof initialChapterIndexRef.current === 'number' &&
          initialChapterIndexRef.current > 0
        ) {
          await view.init({ showTextStart: false });
          const total = view.book?.sections?.length ?? 0;
          const target = Math.max(0, Math.min(Math.max(0, total - 1), initialChapterIndexRef.current));
          if (target > 0) await view.goTo(target);
        } else {
          await view.init({ showTextStart: true });
        }

        if (!cancelled) setLoading(false);
      } catch (err) {
        if (!cancelled) {
          const msg = err instanceof Error ? err.message : 'erro desconhecido';
          setError(`Não foi possível abrir este livro com o foliate-js (${msg}).`);
          setLoading(false);
        }
      }
    })();

    return () => {
      cancelled = true;
      if (viewRef.current) {
        try {
          viewRef.current.close();
        } catch {
          // ignore
        }
        viewRef.current = null;
      }
      if (host) host.innerHTML = '';
    };
  }, [data]);

  // Atualiza fluxo (paginado vs rolagem) ao vivo.
  useEffect(() => {
    const renderer = viewRef.current?.renderer;
    if (!renderer) return;
    renderer.setAttribute('flow', layoutMode === 'scroll' ? 'scrolled' : 'paginated');
    renderer.setAttribute('max-column-count', '1');
  }, [layoutMode]);

  // Atualiza tema, fonte, tamanho e espaçamento ao vivo.
  useEffect(() => {
    const renderer = viewRef.current?.renderer;
    if (!renderer) return;
    renderer.setAttribute('max-inline-size', `${Math.max(480, maxWidth)}px`);
    renderer.setStyles?.(
      buildStyles({ bgColor, textColor, fontFamily, fontSize, lineHeight }),
    );
  }, [bgColor, textColor, fontFamily, fontSize, lineHeight, maxWidth]);

  // Fecha o sumário ao pressionar Escape.
  useEffect(() => {
    if (!tocOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        setTocOpen(false);
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [tocOpen]);

  if (error) {
    return (
      <div className="rounded-xl border border-warn/30 bg-warn-soft p-6 text-center text-xs text-warn">
        {error}
      </div>
    );
  }

  return (
    <div
      className="relative flex h-full min-h-0 w-full flex-col overflow-hidden"
      style={{ backgroundColor: bgColor, color: textColor }}
    >
      {/* Barra compacta do capítulo atual + botão de sumário */}
      <div
        className="flex shrink-0 items-center justify-between gap-2 border-b border-current/10 px-3 py-1.5 text-xs opacity-85"
        onClick={(e) => e.stopPropagation()}
      >
        <button
          type="button"
          aria-expanded={tocOpen}
          onClick={() => setTocOpen((o) => !o)}
          className="flex min-w-0 items-center gap-1.5 rounded-md px-2 py-1 transition hover:bg-current/10"
          title="Abrir sumário do livro"
        >
          <List className="h-3.5 w-3.5 shrink-0" />
          <span className="truncate">{activeLabel || 'Sumário'}</span>
        </button>
        {locText && <span className="shrink-0 text-[11px] tabular-nums opacity-75">{locText}</span>}
      </div>

      {/* Sumário aninhado real do livro */}
      {tocOpen && (
        <div
          onClick={(e) => e.stopPropagation()}
          className="cerne-pop absolute left-2 right-2 top-10 z-30 max-h-[65vh] overflow-y-auto rounded-xl border border-current/15 p-2 text-xs shadow-2xl sm:left-4 sm:right-auto sm:w-80"
          style={{ backgroundColor: bgColor, color: textColor }}
        >
          {toc.length === 0 ? (
            <div className="px-2.5 py-2 opacity-60">Este livro não possui sumário embutido.</div>
          ) : (
            toc.map((item, i) => (
              <button
                key={`${item.href}-${i}`}
                type="button"
                onClick={() => handleGoToHref(item.href)}
                className={`block w-full truncate rounded-lg py-1.5 pr-2.5 text-left transition ${
                  activeHref && activeHref === item.href
                    ? 'bg-current/10 font-semibold'
                    : 'opacity-80 hover:bg-current/5 hover:opacity-100'
                }`}
                style={{ paddingLeft: `${10 + Math.min(item.depth, 4) * 14}px` }}
              >
                {item.label}
              </button>
            ))
          )}
        </div>
      )}

      {/* Área do motor foliate-js */}
      <div className="relative min-h-0 flex-1 overflow-hidden">
        {loading && (
          <div className="absolute inset-0 z-10 flex items-center justify-center text-xs opacity-65">
            Abrindo livro com foliate-js...
          </div>
        )}
        <div ref={hostRef} className="h-full w-full" />
      </div>

      {/* Controles discretos no modo paginado */}
      {layoutMode === 'paged' && !loading && (
        <div
          className="flex shrink-0 items-center justify-between border-t border-current/10 px-3 py-1 text-[11px] opacity-80 sm:hidden"
          onClick={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            onClick={handlePrev}
            className="flex items-center gap-0.5 rounded px-2 py-1 transition hover:bg-current/10"
          >
            <ChevronLeft className="h-3.5 w-3.5" />
            Anterior
          </button>
          <button
            type="button"
            onClick={handleNext}
            className="flex items-center gap-0.5 rounded px-2 py-1 transition hover:bg-current/10"
          >
            Próxima
            <ChevronRight className="h-3.5 w-3.5" />
          </button>
        </div>
      )}
    </div>
  );
});

export default EpubBookReader;
