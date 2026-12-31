import { List, Search, X } from 'lucide-react';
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
import { buildReaderFontFacesCss } from '../lib/readerFonts';

export interface EpubBookHandle {
  prev: () => void;
  next: () => void;
  goToChapter: (index: number) => void;
  goToPercent: (percent: number) => void;
  getSelectionText: () => string;
  openToc: () => void;
  openSearch: () => void;
}

export interface EpubBookReaderProps {
  data: ArrayBuffer;
  initialCfi?: string | null;
  initialChapterIndex?: number;
  layoutMode?: 'paged' | 'scroll';
  columns?: 'auto' | 1 | 2;
  bgColor: string;
  textColor: string;
  fontFamily: string;
  fontSize: number;
  lineHeight: number;
  marginX?: number;
  maxWidth: number;
  onProgress: (percent: number, page: number, totalPages: number, cfi?: string) => void;
  onToggleChrome: () => void;
  onScrollTop?: () => void;
}

interface FlatTocItem {
  label: string;
  href?: string;
  sectionIndex?: number;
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
  const origin =
    typeof window !== 'undefined' && window.location
      ? window.location.origin && window.location.origin !== 'null'
        ? window.location.origin
        : window.location.protocol && window.location.host
          ? `${window.location.protocol}//${window.location.host}`
          : ''
      : '';
  const fontFaces = buildReaderFontFacesCss(origin);
  return `
    @namespace epub "http://www.idpf.org/2007/ops";
    ${fontFaces}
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
    body, p, div, span, li, blockquote, dd, dt, td, th, figcaption, h1, h2, h3, h4, h5, h6 {
      font-family: ${opts.fontFamily} !important;
    }
    p, li, blockquote {
      line-height: ${opts.lineHeight} !important;
    }
    p {
      text-align: justify;
      hyphens: auto;
      -webkit-hyphens: auto;
      margin-top: 0.42em;
      margin-bottom: 0.42em;
    }
    a, a:link, a:visited {
      color: inherit;
    }
    img, svg, image {
      max-width: 100% !important;
      height: auto !important;
    }
    pre, code, kbd, samp {
      font-family: "Cerne JetBrains Mono", ui-monospace, monospace !important;
      white-space: pre-wrap;
    }
    pre *, code * {
      font-family: inherit !important;
    }
  `;
}

function formatClock(): string {
  const now = new Date();
  return `${String(now.getHours()).padStart(2, '0')}:${String(now.getMinutes()).padStart(2, '0')}`;
}

/**
 * Leitor de EPUB inspirado no **Moon+ Reader / Cool Reader** sobre o motor **`foliate-js`** (MIT):
 * - Tela cheia sem barras que empurram o texto
 * - Rodapé minimalista sempre legível (`Capítulo | pág. X/Y | HH:MM · %`)
 * - Troca de página instantânea por: toque esquerda/direita (35%), swipe curto (18px) e Volume +/-
 * - Gaveta de sumário em tela cheia (`fixed inset-0 z-[70]`) que nunca é cortada
 */
const EpubBookReader = forwardRef<EpubBookHandle, EpubBookReaderProps>(function EpubBookReader(
  {
    data,
    initialCfi,
    initialChapterIndex,
    layoutMode = 'paged',
    columns = 'auto',
    bgColor,
    textColor,
    fontFamily,
    fontSize,
    lineHeight,
    marginX = 18,
    maxWidth,
    onProgress,
    onToggleChrome,
  },
  ref,
) {
  const hostRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<FoliateViewElement | null>(null);
  const currentIframeDocRef = useRef<Document | null>(null);
  const onProgressRef = useRef(onProgress);
  onProgressRef.current = onProgress;
  const onToggleChromeRef = useRef(onToggleChrome);
  onToggleChromeRef.current = onToggleChrome;
  const layoutModeRef = useRef(layoutMode);
  layoutModeRef.current = layoutMode;
  const columnsRef = useRef(columns);
  columnsRef.current = columns;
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
  const [activeSection, setActiveSection] = useState<number>(0);
  const [pageInfo, setPageInfo] = useState<string>('');
  const [pctText, setPctText] = useState<string>('0%');
  const [clock, setClock] = useState<string>(() => formatClock());
  const [searchQuery, setSearchQuery] = useState('');
  const [searchResults, setSearchResults] = useState<
    { cfi: string; excerpt: string; label?: string }[]
  >([]);
  const [searchBusy, setSearchBusy] = useState(false);
  const [searchDone, setSearchDone] = useState(false);
  const searchRunRef = useRef(0);
  const searchInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const id = window.setInterval(() => setClock(formatClock()), 30_000);
    return () => window.clearInterval(id);
  }, []);

  const handlePrev = useCallback(() => {
    const view = viewRef.current;
    if (!view) return;
    // Passa undefined para o foliate-js usar o tamanho real do #container em ambos os modos.
    Promise.resolve(view.prev?.()).catch(() => {});
  }, []);

  const handleNext = useCallback(() => {
    const view = viewRef.current;
    if (!view) return;
    Promise.resolve(view.next?.()).catch(() => {});
  }, []);

  const handleClearSearch = useCallback(() => {
    searchRunRef.current += 1;
    setSearchQuery('');
    setSearchResults([]);
    setSearchBusy(false);
    setSearchDone(false);
    viewRef.current?.clearSearch?.();
  }, []);

  const handleRunSearch = useCallback(async () => {
    const view = viewRef.current;
    const q = searchQuery.trim();
    if (!view || !view.search || q.length < 2) return;
    const runId = ++searchRunRef.current;
    setSearchBusy(true);
    setSearchDone(false);
    setSearchResults([]);
    const hits: { cfi: string; excerpt: string; label?: string }[] = [];
    try {
      for await (const res of view.search({ query: q })) {
        if (searchRunRef.current !== runId) return;
        if (res === 'done') break;
        if (typeof res === 'object' && res !== null && 'subitems' in res && Array.isArray(res.subitems)) {
          const sectionLabel = typeof res.label === 'string' ? res.label : undefined;
          for (const sub of res.subitems) {
            const rawExcerpt = sub.excerpt as
              | string
              | { pre?: string; match?: string; post?: string }
              | undefined;
            const excerpt =
              typeof rawExcerpt === 'string'
                ? rawExcerpt
                : `${rawExcerpt?.pre ?? ''}${rawExcerpt?.match ?? ''}${rawExcerpt?.post ?? ''}`;
            hits.push({
              cfi: sub.cfi,
              excerpt: excerpt.replace(/\s+/g, ' ').trim(),
              label: sectionLabel,
            });
            if (hits.length >= 50) break;
          }
          setSearchResults([...hits]);
          if (hits.length >= 50) break;
        }
      }
      if (searchRunRef.current === runId) {
        setSearchDone(true);
      }
    } catch {
      // ignore search errors
    } finally {
      if (searchRunRef.current === runId) {
        setSearchBusy(false);
      }
    }
  }, [searchQuery]);

  const handleJumpSearchResult = useCallback((cfi: string) => {
    const view = viewRef.current;
    setTocOpen(false);
    if (!view) return;
    Promise.resolve(view.goTo(cfi)).catch(() => {});
  }, []);

  const handleSelectTocItem = useCallback((item: FlatTocItem) => {
    const view = viewRef.current;
    setTocOpen(false);
    if (!view) return;
    if (item.href) {
      Promise.resolve(view.goTo(item.href)).catch(() => {
        if (typeof item.sectionIndex === 'number') {
          void view.goTo(item.sectionIndex);
        }
      });
    } else if (typeof item.sectionIndex === 'number') {
      void view.goTo(item.sectionIndex);
    }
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
      getSelectionText: () => {
        try {
          return currentIframeDocRef.current?.getSelection?.()?.toString().trim() ?? '';
        } catch {
          return '';
        }
      },
      openToc: () => {
        setTocOpen(true);
      },
      openSearch: () => {
        setTocOpen(true);
        window.setTimeout(() => {
          searchInputRef.current?.focus();
        }, 60);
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
    setActiveSection(0);
    setPageInfo('');
    setPctText('0%');
    searchRunRef.current += 1;
    setSearchQuery('');
    setSearchResults([]);
    setSearchBusy(false);
    setSearchDone(false);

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

        const onRelocate = (ev: Event) => {
          const detail = (ev as CustomEvent<FoliateRelocateDetail>).detail;
          if (!detail) return;
          const fraction =
            typeof detail.fraction === 'number' && Number.isFinite(detail.fraction)
              ? detail.fraction
              : 0;
          const pct = Math.min(100, Math.max(0, Math.round(fraction * 100)));
          const secIdx = detail.section?.current ?? 0;
          const secTotal = Math.max(1, detail.section?.total ?? 1);
          const locCurrent = detail.location?.current;
          const locTotal = detail.location?.total;

          setActiveSection(secIdx);
          setPctText(`${pct}%`);

          if (detail.tocItem?.label) {
            setActiveLabel(detail.tocItem.label.replace(/\s+/g, ' ').trim());
            setActiveHref(detail.tocItem.href ?? '');
          } else {
            setActiveLabel(`Capítulo ${secIdx + 1}`);
          }

          if (typeof locCurrent === 'number' && typeof locTotal === 'number' && locTotal > 0) {
            setPageInfo(`${locCurrent + 1} / ${locTotal}`);
          } else {
            setPageInfo(`${secIdx + 1} / ${secTotal}`);
          }

          onProgressRef.current(pct, secIdx + 1, secTotal, detail.cfi);
        };

        const onLoad = (ev: Event) => {
          const detail = (ev as CustomEvent<{ doc?: Document }>).detail;
          const doc = detail?.doc;
          if (!doc) return;
          currentIframeDocRef.current = doc;

          // Swipe super responsivo estilo Moon+ Reader (limiar curto de 18px).
          let touchStart: { x: number; y: number; t: number } | null = null;
          let swiped = false;
          doc.addEventListener(
            'touchstart',
            (te) => {
              const t = te.touches[0];
              swiped = false;
              if (t) touchStart = { x: t.clientX, y: t.clientY, t: Date.now() };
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
              const dt = Math.max(1, Date.now() - start.t);
              const isQuickFlick = Math.abs(dx) > 16 && Math.abs(dx) / dt > 0.15;
              const isShortSwipe = Math.abs(dx) > 22 && Math.abs(dx) > Math.abs(dy) * 1.1;
              if (isQuickFlick || isShortSwipe) {
                swiped = true;
                if (dx < 0) void view?.next?.();
                else void view?.prev?.();
              }
            },
            { passive: true },
          );

          // Clique longo (500ms) no PC ou Android abre dicionário/tradutor offline e opção de citação.
          let lpTimer: number | null = null;
          let lpStart: { x: number; y: number } | null = null;
          let longPressed = false;
          let lpClearFlagTimer: number | null = null;
          const clearLp = () => {
            if (lpTimer !== null) {
              window.clearTimeout(lpTimer);
              lpTimer = null;
            }
            lpStart = null;
          };
          const extractWordAt = (clientX: number, clientY: number): string => {
            const sel = doc.getSelection?.()?.toString().trim() ?? '';
            if (sel) return sel;
            const docAny = doc as unknown as {
              caretRangeFromPoint?: (x: number, y: number) => Range | null;
              caretPositionFromPoint?: (
                x: number,
                y: number,
              ) => { offsetNode: Node; offset: number } | null;
            };
            let node: Node | null = null;
            let offset = 0;
            if (typeof docAny.caretRangeFromPoint === 'function') {
              const r = docAny.caretRangeFromPoint(clientX, clientY);
              if (r) {
                node = r.startContainer;
                offset = r.startOffset;
              }
            } else if (typeof docAny.caretPositionFromPoint === 'function') {
              const p = docAny.caretPositionFromPoint(clientX, clientY);
              if (p) {
                node = p.offsetNode;
                offset = p.offset;
              }
            }
            if (!node || node.nodeType !== Node.TEXT_NODE) return '';
            const txt = node.textContent ?? '';
            let start = offset;
            let end = offset;
            while (start > 0 && /[\p{L}\p{N}'’-]/u.test(txt[start - 1])) start--;
            while (end < txt.length && /[\p{L}\p{N}'’-]/u.test(txt[end])) end++;
            return txt.slice(start, end).trim();
          };
          doc.addEventListener('pointerdown', (pe) => {
            if (pe.button !== 0 && pe.pointerType === 'mouse') return;
            clearLp();
            longPressed = false;
            lpStart = { x: pe.clientX, y: pe.clientY };
            const sx = pe.clientX;
            const sy = pe.clientY;
            lpTimer = window.setTimeout(() => {
              const w = extractWordAt(sx, sy);
              if (w) {
                longPressed = true;
                if (lpClearFlagTimer !== null) window.clearTimeout(lpClearFlagTimer);
                lpClearFlagTimer = window.setTimeout(() => {
                  longPressed = false;
                  lpClearFlagTimer = null;
                }, 900);
                window.dispatchEvent(new CustomEvent('cerne-word-lookup', { detail: w }));
              }
              lpTimer = null;
            }, 500);
          });
          doc.addEventListener('pointermove', (pe) => {
            if (!lpStart) return;
            if (Math.hypot(pe.clientX - lpStart.x, pe.clientY - lpStart.y) > 10) {
              clearLp();
            }
          });
          doc.addEventListener('pointerup', clearLp);
          doc.addEventListener('pointercancel', clearLp);

          // Atualiza o texto selecionado continuamente quando o usuário arrasta as alças de seleção.
          let selTimer: number | null = null;
          doc.addEventListener('selectionchange', () => {
            if (selTimer !== null) window.clearTimeout(selTimer);
            selTimer = window.setTimeout(() => {
              const sel = doc.getSelection?.()?.toString().trim() ?? '';
              if (sel) {
                window.dispatchEvent(new CustomEvent('cerne-selection-update', { detail: sel }));
              }
              selTimer = null;
            }, 120);
          });

          // Zonas de toque Moon+ Reader: esquerda 35% (voltar), centro 30% (menu), direita 35% (avançar).
          // No modo paginado do foliate-js, o <iframe> tem largura total de todas as páginas do capítulo
          // (ex.: 6000px) e rola horizontalmente; por isso usamos a posição real na tela via
          // `frameElement.getBoundingClientRect().left + ce.clientX` relativa ao container visível.
          doc.addEventListener('click', (ce) => {
            if (swiped || longPressed) {
              swiped = false;
              longPressed = false;
              return;
            }
            const target = ce.target as HTMLElement | null;
            if (target?.closest?.('a')) return;
            const sel = doc.getSelection?.()?.toString();
            if (sel && sel.length > 0) return;

            if (layoutModeRef.current !== 'paged') {
              onToggleChromeRef.current();
              return;
            }
            const frameRect = doc.defaultView?.frameElement?.getBoundingClientRect?.();
            const hostRect = hostRef.current?.getBoundingClientRect?.();
            let relX = 0.5;
            if (frameRect && hostRect && hostRect.width > 0) {
              const screenX = frameRect.left + ce.clientX;
              relX = (screenX - hostRect.left) / hostRect.width;
            } else if (hostRect && hostRect.width > 0) {
              relX = (ce.clientX % hostRect.width) / hostRect.width;
            } else {
              const w = window.innerWidth || 1;
              relX = (ce.clientX % w) / w;
            }
            if (relX < 0.35) {
              void view?.prev?.();
            } else if (relX > 0.65) {
              void view?.next?.();
            } else {
              onToggleChromeRef.current();
            }
          });

          doc.addEventListener('keydown', (ke) => {
            if (ke.key === 'ArrowRight' || ke.key === 'PageDown' || ke.key === ' ') {
              ke.preventDefault();
              void view?.next?.();
            } else if (ke.key === 'ArrowLeft' || ke.key === 'PageUp') {
              ke.preventDefault();
              void view?.prev?.();
            } else {
              // Repassa atalhos (f, b, r, g, ?, Ctrl+0/1/2/3/+/-, Escape) do iframe para o ReaderView.
              window.dispatchEvent(
                new KeyboardEvent('keydown', {
                  key: ke.key,
                  code: ke.code,
                  ctrlKey: ke.ctrlKey,
                  metaKey: ke.metaKey,
                  shiftKey: ke.shiftKey,
                  altKey: ke.altKey,
                  bubbles: true,
                  cancelable: true,
                }),
              );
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

        const renderer = view.renderer;
        if (renderer) {
          renderer.setAttribute(
            'flow',
            layoutModeRef.current === 'scroll' ? 'scrolled' : 'paginated',
          );
          renderer.setAttribute('gap', '4%');
          renderer.setAttribute('margin', `${Math.max(8, Math.min(80, marginX))}px`);
          renderer.setAttribute('max-inline-size', `${Math.max(480, maxWidth)}px`);
          const colCount =
            columnsRef.current === 'auto'
              ? window.innerWidth >= 1100
                ? '2'
                : '1'
              : String(columnsRef.current);
          renderer.setAttribute('max-column-count', colCount);
          renderer.setStyles?.(buildStyles(stylesRef.current));
        }

        let flatToc = flattenToc(view.book?.toc);
        // Fallback: se o EPUB não trouxer TOC válido, lista as seções do livro para nunca travar troca de capítulo.
        if (flatToc.length === 0 && view.book?.sections && view.book.sections.length > 0) {
          flatToc = view.book.sections.map((_, idx) => ({
            label: `Capítulo ${idx + 1}`,
            sectionIndex: idx,
            depth: 0,
          }));
        }
        setToc(flatToc);

        const savedCfi = initialCfiRef.current;
        const canUseCfi = Boolean(savedCfi && savedCfi.startsWith('epubcfi('));
        const initPromise = (async () => {
          if (canUseCfi && savedCfi) {
            await view.init({ lastLocation: savedCfi });
          } else if (
            typeof initialChapterIndexRef.current === 'number' &&
            initialChapterIndexRef.current > 0
          ) {
            await view.init({ showTextStart: false });
            const total = view.book?.sections?.length ?? 0;
            const target = Math.max(
              0,
              Math.min(Math.max(0, total - 1), initialChapterIndexRef.current),
            );
            if (target > 0) await view.goTo(target);
          } else {
            await view.init({ showTextStart: true });
          }
        })();

        let timeoutId: number | null = null;
        try {
          await Promise.race([
            initPromise,
            new Promise<never>((_, reject) => {
              timeoutId = window.setTimeout(
                () => reject(new Error('tempo esgotado ao renderizar capítulo EPUB')),
                15_000,
              );
            }),
          ]);
        } finally {
          if (timeoutId !== null) window.clearTimeout(timeoutId);
        }

        if (!cancelled) setLoading(false);
      } catch (err) {
        if (!cancelled) {
          const msg = err instanceof Error ? err.message : 'erro desconhecido';
          setError(`Não foi possível abrir este livro (${msg}).`);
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

  // Atualiza modo (paginado vs rolagem) e número de colunas ao vivo.
  useEffect(() => {
    const renderer = viewRef.current?.renderer;
    if (!renderer) return;
    renderer.setAttribute('flow', layoutMode === 'scroll' ? 'scrolled' : 'paginated');
    const colCount =
      columns === 'auto' ? (window.innerWidth >= 1100 ? '2' : '1') : String(columns);
    renderer.setAttribute('max-column-count', colCount);
  }, [layoutMode, columns]);

  // Atualiza tema, fonte, tamanho, margem e espaçamento ao vivo.
  useEffect(() => {
    const renderer = viewRef.current?.renderer;
    if (!renderer) return;
    renderer.setAttribute('margin', `${Math.max(8, Math.min(80, marginX))}px`);
    renderer.setAttribute('max-inline-size', `${Math.max(480, maxWidth)}px`);
    renderer.setStyles?.(
      buildStyles({ bgColor, textColor, fontFamily, fontSize, lineHeight }),
    );
  }, [bgColor, textColor, fontFamily, fontSize, lineHeight, marginX, maxWidth]);

  // Fecha a gaveta de sumário com Escape.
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
      <div className="p-6">
        <div className="rounded-xl border border-warn/30 bg-warn-soft p-6 text-center text-xs text-warn">
          {error}
        </div>
      </div>
    );
  }

  return (
    <div
      className="relative flex h-full min-h-0 w-full flex-col overflow-hidden"
      style={{ backgroundColor: bgColor, color: textColor }}
    >
      {/* Área cheia de leitura (motor foliate-js) */}
      <div className="relative min-h-0 flex-1 overflow-hidden">
        {loading && (
          <div className="absolute inset-0 z-10 flex items-center justify-center text-xs opacity-65">
            Abrindo livro…
          </div>
        )}
        <div
          ref={hostRef}
          className="h-full w-full"
          onClick={(e) => {
            // Fallback para toques nas margens externas (fora do iframe interno do capítulo).
            if (e.target !== hostRef.current && !(e.target as HTMLElement | null)?.matches?.('foliate-view')) {
              return;
            }
            if (layoutModeRef.current !== 'paged') {
              onToggleChromeRef.current();
              return;
            }
            const rect = hostRef.current?.getBoundingClientRect();
            if (!rect || rect.width <= 0) return;
            const relX = (e.clientX - rect.left) / rect.width;
            if (relX < 0.35) handlePrev();
            else if (relX > 0.65) handleNext();
            else onToggleChromeRef.current();
          }}
        />
      </div>

      {/* Linha de status minimalista estilo Moon+ Reader / Cool Reader */}
      <div
        className="flex h-8 shrink-0 items-center justify-between gap-2 border-t border-current/10 px-3 text-[11px] opacity-80"
        onClick={(e) => e.stopPropagation()}
      >
        <button
          type="button"
          onClick={() => setTocOpen(true)}
          className="flex min-w-0 max-w-[55%] items-center gap-1.5 rounded px-1.5 py-1 text-left transition hover:bg-current/10 hover:opacity-100"
          title="Abrir sumário de capítulos"
        >
          <List className="h-3.5 w-3.5 shrink-0" />
          <span className="truncate">{activeLabel || 'Sumário'}</span>
        </button>
        <span className="shrink-0 tabular-nums">{pageInfo}</span>
        <span className="shrink-0 tabular-nums">
          {clock} · {pctText}
        </span>
      </div>

      {/* Gaveta de Sumário em tela cheia (nunca é cortada pelo container) */}
      {tocOpen && (
        <div
          className="cerne-fade-in fixed inset-0 z-[70] flex bg-black/55"
          onClick={(e) => {
            e.stopPropagation();
            setTocOpen(false);
          }}
        >
          <aside
            className="cerne-slide-in-right flex h-full w-[82vw] max-w-xs flex-col border-r border-current/15 shadow-2xl"
            style={{ backgroundColor: bgColor, color: textColor }}
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex shrink-0 items-center justify-between border-b border-current/10 px-4 py-3">
              <div className="flex items-center gap-2 text-sm font-semibold">
                <List className="h-4 w-4" />
                <span>Sumário ({toc.length})</span>
              </div>
              <button
                type="button"
                onClick={() => setTocOpen(false)}
                className="rounded-md p-1 opacity-70 transition hover:bg-current/10 hover:opacity-100"
                aria-label="Fechar sumário"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            <form
              className="flex shrink-0 items-center gap-1.5 border-b border-current/10 px-3 py-2"
              onSubmit={(e) => {
                e.preventDefault();
                void handleRunSearch();
              }}
            >
              <div className="relative flex flex-1 items-center">
                <Search className="pointer-events-none absolute left-2 h-3.5 w-3.5 opacity-50" />
                <input
                  ref={searchInputRef}
                  type="text"
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                  placeholder="Buscar neste livro..."
                  className="w-full rounded-lg border border-current/15 bg-transparent py-1.5 pl-7 pr-7 text-xs outline-none focus:border-current/40"
                />
                {(searchQuery || searchResults.length > 0 || searchDone) && (
                  <button
                    type="button"
                    onClick={handleClearSearch}
                    className="absolute right-1.5 rounded p-0.5 opacity-60 hover:opacity-100"
                    aria-label="Limpar busca"
                  >
                    <X className="h-3 w-3" />
                  </button>
                )}
              </div>
              <button
                type="submit"
                disabled={searchBusy || searchQuery.trim().length < 2}
                className="shrink-0 rounded-lg border border-current/20 px-2.5 py-1.5 text-[11px] font-medium transition hover:bg-current/10 disabled:opacity-40"
              >
                {searchBusy ? '...' : 'Ir'}
              </button>
            </form>
            <div className="flex-1 overflow-y-auto p-2 text-xs">
              {searchQuery.trim().length >= 2 && (searchBusy || searchDone || searchResults.length > 0) ? (
                <div className="space-y-1">
                  <div className="px-2 pb-1 text-[10px] uppercase tracking-wider opacity-60">
                    {searchBusy
                      ? `Buscando... (${searchResults.length})`
                      : searchResults.length === 0
                        ? 'Nenhum resultado encontrado'
                        : `${searchResults.length}${searchResults.length >= 50 ? '+' : ''} ocorrência(s)`}
                  </div>
                  {searchResults.map((hit, i) => (
                    <button
                      key={`${hit.cfi}-${i}`}
                      type="button"
                      onClick={() => handleJumpSearchResult(hit.cfi)}
                      className="block w-full rounded-lg px-2.5 py-2 text-left transition hover:bg-current/8"
                    >
                      {hit.label && (
                        <div className="truncate text-[10px] font-semibold opacity-70">
                          {hit.label}
                        </div>
                      )}
                      <div className="line-clamp-2 text-[11px] opacity-90">{hit.excerpt}</div>
                    </button>
                  ))}
                </div>
              ) : (
                toc.map((item, i) => {
                  const isActive =
                    (item.href && activeHref === item.href) ||
                    (typeof item.sectionIndex === 'number' && item.sectionIndex === activeSection);
                  return (
                    <button
                      key={`${item.href ?? item.sectionIndex}-${i}`}
                      type="button"
                      onClick={() => handleSelectTocItem(item)}
                      className={`block w-full truncate rounded-lg py-2.5 pr-3 text-left transition ${
                        isActive
                          ? 'bg-current/12 font-semibold'
                          : 'opacity-80 hover:bg-current/6 hover:opacity-100'
                      }`}
                      style={{ paddingLeft: `${12 + Math.min(item.depth, 4) * 14}px` }}
                    >
                      {item.label}
                    </button>
                  );
                })
              )}
            </div>
          </aside>
        </div>
      )}
    </div>
  );
});

export default EpubBookReader;
