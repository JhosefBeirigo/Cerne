import * as pdfjsLib from 'pdfjs-dist';
import type { PDFDocumentProxy, RenderTask, TextContent } from 'pdfjs-dist/types/src/display/api';
import { useCallback, useEffect, useRef, useState } from 'react';
import type { ReaderTheme } from './ReaderView';
import { invokeCommand, isTauriRuntime } from '../lib/tauriBridge';

// Worker local empacotado pelo Vite (100% offline, sem CDN).
pdfjsLib.GlobalWorkerOptions.workerSrc = new URL(
  'pdfjs-dist/build/pdf.worker.min.mjs',
  import.meta.url,
).toString();

const MAX_CANVAS_PIXELS = 16_000_000; // 16 MP (anti-OOM em páginas gigantes)
const MAX_CACHE_PAGES = 8;
const MAX_TEXT_LAYER_BYTES = 20 * 1024 * 1024; // 20 MB (evita estourar RAM no Android com PDFs escaneados gigantes)

interface PdfTextSpan {
  viewportWidth: number;
  viewportHeight: number;
  textContent: TextContent;
  pageNumber: number;
}

interface PdfCanvasReaderProps {
  data: ArrayBuffer | null;
  fileId?: string;
  zone?: 'public' | 'vault';
  sizeBytes?: number;
  currentPage: number;
  maxWidth: number;
  rotation?: number;
  theme: ReaderTheme;
  layoutMode?: 'paged' | 'scroll';
  onLoadedPages: (numPages: number) => void;
  onVisiblePageChange?: (page: number) => void;
  onFallbackRequestBytes?: () => void;
  onToggleZoom?: () => void;
  onSwipePage?: (delta: -1 | 1) => void;
  onPinchZoom?: (scaleDelta: number) => void;
}

function toImageBlob(raw: ArrayBuffer | Uint8Array | number[]): Blob {
  const bytes =
    raw instanceof ArrayBuffer
      ? new Uint8Array(raw)
      : raw instanceof Uint8Array
        ? new Uint8Array(raw.buffer.slice(raw.byteOffset, raw.byteOffset + raw.byteLength) as ArrayBuffer)
        : new Uint8Array(raw);
  // Detecta JPEG (\xFF\xD8) vindo do PdfRenderer nativo no Android vs PNG do MuPDF/Poppler no Linux.
  const isJpeg = bytes.length >= 2 && bytes[0] === 0xff && bytes[1] === 0xd8;
  return new Blob([bytes], { type: isJpeg ? 'image/jpeg' : 'image/png' });
}

/**
 * Leitor PDF híbrido:
 * - No Tauri Linux (Zona Pública): renderiza página a página nativamente em C via **MuPDF (`mutool`)**
 *   (mesmo motor do SumatraPDF, AGPLv3) com fallback para Poppler (`pdftoppm`), cache LRU de 8 páginas
 *   e pré-carregamento da página seguinte/anterior.
 * - No navegador dev / Cofre E2EE: usa `pdfjs-dist` 100% offline.
 */
export default function PdfCanvasReader({
  data,
  fileId,
  zone,
  sizeBytes,
  currentPage: page,
  maxWidth,
  rotation = 0,
  theme,
  layoutMode = 'paged',
  onLoadedPages,
  onVisiblePageChange,
  onFallbackRequestBytes,
  onToggleZoom,
  onSwipePage,
  onPinchZoom,
}: PdfCanvasReaderProps) {
  const useNative = Boolean(isTauriRuntime() && fileId && zone === 'public');
  const [nativeFailed, setNativeFailed] = useState(false);
  const touchSwipeRef = useRef<{ x: number; y: number; t: number } | null>(null);
  const pinchDistRef = useRef<number | null>(null);

  const handleTouchStart = (e: React.TouchEvent<HTMLDivElement>) => {
    if (e.touches.length === 2) {
      touchSwipeRef.current = null;
      const [a, b] = [e.touches[0], e.touches[1]];
      pinchDistRef.current = Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY);
    } else if (e.touches.length === 1 && layoutMode === 'paged') {
      pinchDistRef.current = null;
      touchSwipeRef.current = {
        x: e.touches[0].clientX,
        y: e.touches[0].clientY,
        t: Date.now(),
      };
    }
  };

  const handleTouchMove = (e: React.TouchEvent<HTMLDivElement>) => {
    if (e.touches.length === 2 && pinchDistRef.current !== null && onPinchZoom) {
      const [a, b] = [e.touches[0], e.touches[1]];
      const dist = Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY);
      const ratio = dist / Math.max(1, pinchDistRef.current);
      if (Math.abs(ratio - 1) > 0.08) {
        pinchDistRef.current = dist;
        onPinchZoom(ratio);
      }
    }
  };

  const handleTouchEnd = (e: React.TouchEvent<HTMLDivElement>) => {
    if (e.touches.length < 2) {
      pinchDistRef.current = null;
    }
    const start = touchSwipeRef.current;
    touchSwipeRef.current = null;
    if (!start || layoutMode !== 'paged' || !onSwipePage) return;
    const t = e.changedTouches[0];
    if (!t) return;
    if (window.getSelection()?.toString().trim()) return;
    const dx = t.clientX - start.x;
    const dy = t.clientY - start.y;
    const dt = Math.max(1, Date.now() - start.t);
    const isFlick = Math.abs(dx) > 36 && Math.abs(dx) / dt > 0.25 && Math.abs(dx) > Math.abs(dy) * 1.4;
    const isSwipe = Math.abs(dx) > 64 && Math.abs(dx) > Math.abs(dy) * 1.5;
    if (isFlick || isSwipe) {
      onSwipePage(dx < 0 ? 1 : -1);
    }
  };

  if (useNative && !nativeFailed && fileId) {
    return (
      <div
        className="w-full"
        onTouchStart={handleTouchStart}
        onTouchMove={handleTouchMove}
        onTouchEnd={handleTouchEnd}
      >
        <NativeMuPdfReader
          fileId={fileId}
          sizeBytes={sizeBytes}
          page={page}
          maxWidth={maxWidth}
          rotation={rotation}
          theme={theme}
          layoutMode={layoutMode}
          onLoadedPages={onLoadedPages}
          onVisiblePageChange={onVisiblePageChange}
          onToggleZoom={onToggleZoom}
          onFallback={() => {
            setNativeFailed(true);
            onFallbackRequestBytes?.();
          }}
        />
      </div>
    );
  }

  if (!data) {
    return (
      <div className="py-20 text-center text-xs opacity-65">Carregando documento PDF...</div>
    );
  }

  return (
    <div
      className="w-full"
      onTouchStart={handleTouchStart}
      onTouchMove={handleTouchMove}
      onTouchEnd={handleTouchEnd}
    >
      <PdfJsFallbackReader
        data={data}
        page={page}
        maxWidth={maxWidth}
        rotation={rotation}
        theme={theme}
        layoutMode={layoutMode}
        onLoadedPages={onLoadedPages}
        onVisiblePageChange={onVisiblePageChange}
      />
    </div>
  );
}

function NativeMuPdfReader({
  fileId,
  sizeBytes,
  page,
  maxWidth,
  rotation,
  theme,
  layoutMode,
  onLoadedPages,
  onVisiblePageChange,
  onToggleZoom,
  onFallback,
}: {
  fileId: string;
  sizeBytes?: number;
  page: number;
  maxWidth: number;
  rotation: number;
  theme: ReaderTheme;
  layoutMode: 'paged' | 'scroll';
  onLoadedPages: (numPages: number) => void;
  onVisiblePageChange?: (page: number) => void;
  onToggleZoom?: () => void;
  onFallback: () => void;
}) {
  const [imgUrl, setImgUrl] = useState<string | null>(null);
  const [totalPages, setTotalPages] = useState<number>(1);
  const [loading, setLoading] = useState(true);
  const cacheRef = useRef<Map<string, string>>(new Map());
  const inflightRef = useRef<Map<string, Promise<string>>>(new Map());
  const textDocRef = useRef<PDFDocumentProxy | null>(null);
  const [textDocReady, setTextDocReady] = useState(0);
  const onLoadedPagesRef = useRef(onLoadedPages);
  onLoadedPagesRef.current = onLoadedPages;
  const onFallbackRef = useRef(onFallback);
  onFallbackRef.current = onFallback;

  // Carrega a camada de texto selecionável (pdfjs-dist headless, sem renderizar canvas)
  // em segundo plano para permitir seleção, dicionário offline e citações iguais ao EPUB.
  useEffect(() => {
    textDocRef.current = null;
    if (sizeBytes && sizeBytes > MAX_TEXT_LAYER_BYTES) return;
    let cancelled = false;
    let activeTask: ReturnType<typeof pdfjsLib.getDocument> | null = null;
    const timer = window.setTimeout(() => {
      void invokeCommand<ArrayBuffer | Uint8Array | number[]>('read_document_bytes', { fileId })
        .then(async (raw) => {
          if (cancelled) return;
          const bytes =
            raw instanceof ArrayBuffer
              ? new Uint8Array(raw)
              : raw instanceof Uint8Array
                ? raw
                : new Uint8Array(raw);
          const task = pdfjsLib.getDocument({ data: bytes });
          activeTask = task;
          const doc = await task.promise;
          if (cancelled) {
            void task.destroy();
            return;
          }
          textDocRef.current = doc;
          setTextDocReady((n) => n + 1);
        })
        .catch(() => {
          // Mantém o PDF nativo funcionando mesmo sem camada de texto.
        });
    }, 350);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
      if (activeTask) void activeTask.destroy();
      textDocRef.current = null;
    };
  }, [fileId, sizeBytes]);

  const getPageTextContent = useCallback(async (pageNum: number): Promise<PdfTextSpan | null> => {
    const doc = textDocRef.current;
    if (!doc || pageNum < 1 || pageNum > doc.numPages) return null;
    try {
      const pdfPage = await doc.getPage(pageNum);
      const vp = pdfPage.getViewport({ scale: 1 });
      const textContent = await pdfPage.getTextContent();
      return {
        viewportWidth: vp.width,
        viewportHeight: vp.height,
        textContent,
        pageNumber: pageNum,
      };
    } catch {
      return null;
    }
  }, []);

  const isAndroid = typeof navigator !== 'undefined' && /android/i.test(navigator.userAgent);
  const targetDpi = isAndroid
    ? Math.min(130, Math.max(96, Math.round((maxWidth / 600) * 110)))
    : Math.min(200, Math.max(110, Math.round((maxWidth / 600) * 130)));
  const [dpi, setDpi] = useState(targetDpi);

  // Debounce de 150ms no DPI para evitar múltiplos renders concorrentes durante cliques rápidos em +/-.
  useEffect(() => {
    if (targetDpi === dpi) return;
    const t = window.setTimeout(() => setDpi(targetDpi), 150);
    return () => window.clearTimeout(t);
  }, [targetDpi, dpi]);

  // Limpa blob URLs ao desmontar ou trocar de arquivo.
  useEffect(() => {
    const cache = cacheRef.current;
    return () => {
      for (const u of cache.values()) {
        URL.revokeObjectURL(u);
      }
      cache.clear();
    };
  }, [fileId]);

  // Obtém total de páginas via MuPDF/pdfinfo; sem backend nativo (ex.: Android),
  // faz fallback imediato para pdfjs-dist offline.
  useEffect(() => {
    let cancelled = false;
    void invokeCommand<number | null>('pdf_page_count', { fileId })
      .then((n) => {
        if (cancelled) return;
        if (n && n > 0) {
          setTotalPages(n);
          onLoadedPagesRef.current(n);
        } else {
          onFallbackRef.current();
        }
      })
      .catch(() => {
        if (!cancelled) onFallbackRef.current();
      });
    return () => {
      cancelled = true;
    };
  }, [fileId]);

  const evictPage = useCallback(
    (targetPage: number, targetDpi: number) => {
      const key = `${fileId}:${targetPage}:${targetDpi}`;
      const existing = cacheRef.current.get(key);
      if (existing) {
        URL.revokeObjectURL(existing);
        cacheRef.current.delete(key);
      }
    },
    [fileId],
  );

  const fetchPage = useCallback(
    (targetPage: number): Promise<string> => {
      const key = `${fileId}:${targetPage}:${dpi}`;
      const existing = cacheRef.current.get(key);
      if (existing) {
        // LRU verdadeiro: move a chave acessada para o fim do Map.
        cacheRef.current.delete(key);
        cacheRef.current.set(key, existing);
        return Promise.resolve(existing);
      }
      const pending = inflightRef.current.get(key);
      if (pending) return pending;

      const task = invokeCommand<ArrayBuffer | Uint8Array | number[]>('render_pdf_page', {
        fileId,
        page: targetPage,
        dpi,
      })
        .then((raw) => {
          const url = URL.createObjectURL(toImageBlob(raw));
          cacheRef.current.set(key, url);
          // No modo paginado, mantém LRU de 8 páginas; no modo rolagem, NÃO revoga
          // blob URLs de páginas ainda montadas no DOM (são revogadas ao desmontar/trocar DPI).
          if (layoutMode === 'paged' && cacheRef.current.size > MAX_CACHE_PAGES) {
            const oldestKey = cacheRef.current.keys().next().value;
            if (oldestKey) {
              const oldUrl = cacheRef.current.get(oldestKey);
              if (oldUrl) URL.revokeObjectURL(oldUrl);
              cacheRef.current.delete(oldestKey);
            }
          }
          return url;
        })
        .finally(() => {
          inflightRef.current.delete(key);
        });

      inflightRef.current.set(key, task);
      return task;
    },
    [fileId, dpi, layoutMode],
  );

  useEffect(() => {
    if (layoutMode !== 'paged') return;
    let cancelled = false;
    const key = `${fileId}:${page}:${dpi}`;
    const cached = cacheRef.current.get(key);
    if (cached) {
      setImgUrl(cached);
      setLoading(false);
    } else {
      setLoading(true);
    }

    void fetchPage(page)
      .then((url) => {
        if (cancelled) return;
        setImgUrl(url);
        setLoading(false);
        // Pré-carrega página seguinte e anterior silenciosamente (estilo SumatraPDF).
        if (page < totalPages) void fetchPage(page + 1).catch(() => {});
        if (page > 1) void fetchPage(page - 1).catch(() => {});
      })
      .catch(() => {
        if (!cancelled) onFallbackRef.current();
      });

    return () => {
      cancelled = true;
    };
  }, [layoutMode, fileId, page, dpi, totalPages, fetchPage]);

  const imgFilter =
    theme === 'dark'
      ? 'invert(0.88) hue-rotate(180deg)'
      : theme === 'amoled'
        ? 'invert(0.96) hue-rotate(180deg)'
        : theme === 'sepia'
          ? 'sepia(0.28) brightness(0.98)'
          : 'none';

  const scrollRootRef = useRef<HTMLDivElement>(null);
  const lastProgrammaticPageRef = useRef<number>(page);

  // Quando o usuário salta para uma página (atalho `g`, marcador, Home/End) no modo rolagem,
  // rola até o container daquela página.
  useEffect(() => {
    if (layoutMode !== 'scroll') return;
    if (lastProgrammaticPageRef.current === page) return;
    const target = scrollRootRef.current?.querySelector<HTMLElement>(`[data-pdf-page="${page}"]`);
    if (!target) return;
    lastProgrammaticPageRef.current = page;
    target.scrollIntoView({ behavior: 'auto', block: 'start' });
  }, [layoutMode, page, totalPages]);

  if (layoutMode === 'scroll') {
    const pages = Array.from({ length: Math.max(1, totalPages) }, (_, i) => i + 1);
    return (
      <div ref={scrollRootRef} className="flex w-full flex-col items-center gap-6">
        {pages.map((p) => (
          <LazyNativePdfPage
            key={p}
            page={p}
            dpi={dpi}
            maxWidth={maxWidth}
            rotation={rotation}
            imgFilter={imgFilter}
            fetchPage={fetchPage}
            evictPage={evictPage}
            getTextContent={getPageTextContent}
            textDocRef={textDocRef}
            textDocReady={textDocReady}
            onToggleZoom={onToggleZoom}
            onVisible={(vp) => {
              lastProgrammaticPageRef.current = vp;
              onVisiblePageChange?.(vp);
            }}
            onFirstPageError={p === 1 ? () => onFallbackRef.current() : undefined}
          />
        ))}
      </div>
    );
  }

  const pageRotateStyle =
    rotation % 360 !== 0
      ? { transform: `rotate(${rotation}deg)`, transformOrigin: 'center center' }
      : undefined;

  return (
    <div className="flex w-full flex-col items-center">
      {loading && !imgUrl && (
        <div className="py-16 text-center text-xs opacity-65">Renderizando página...</div>
      )}
      {imgUrl && (
        <div
          className="relative w-full transition-transform duration-200"
          style={{ maxWidth, containerType: 'inline-size' as const, ...pageRotateStyle }}
          onDoubleClick={(e) => {
            if (window.getSelection()?.toString().trim()) return;
            e.stopPropagation();
            onToggleZoom?.();
          }}
        >
          <img
            src={imgUrl}
            alt={`Página ${page}`}
            decoding="async"
            className="cerne-fade-in h-auto w-full select-none rounded-lg shadow-lg transition-opacity duration-200"
            style={{
              filter: imgFilter,
              opacity: loading ? 0.7 : 1,
            }}
          />
          <PdfTextOverlay
            page={page}
            getTextContent={getPageTextContent}
            textDocRef={textDocRef}
            textDocReady={textDocReady}
          />
        </div>
      )}
    </div>
  );
}

function PdfTextOverlay({
  page,
  getTextContent,
  textDocRef,
  textDocReady,
}: {
  page: number;
  getTextContent: (p: number) => Promise<PdfTextSpan | null>;
  textDocRef: React.MutableRefObject<PDFDocumentProxy | null>;
  textDocReady: number;
}) {
  const layerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const container = layerRef.current;
    if (!container || textDocReady === 0) return;
    let cancelled = false;
    let resizeObs: ResizeObserver | null = null;
    let activeLayer: pdfjsLib.TextLayer | null = null;

    const renderForCurrentSize = async (info: PdfTextSpan) => {
      if (cancelled || !layerRef.current) return;
      const el = layerRef.current;
      const doc = textDocRef.current;
      const renderedWidth = el.clientWidth;
      if (!doc || renderedWidth <= 0 || info.viewportWidth <= 0) return;
      const scale = renderedWidth / info.viewportWidth;
      try {
        const pdfPage = await doc.getPage(page);
        if (cancelled || !layerRef.current) return;
        const viewport = pdfPage.getViewport({ scale });
        el.style.setProperty('--total-scale-factor', String(scale));
        el.innerHTML = '';
        activeLayer?.cancel();
        const textLayer = new pdfjsLib.TextLayer({
          textContentSource: info.textContent,
          container: el,
          viewport,
        });
        activeLayer = textLayer;
        await textLayer.render();
      } catch {
        // ignore cancellation/render errors
      }
    };

    void getTextContent(page).then((info) => {
      if (cancelled || !info || !layerRef.current) return;
      void renderForCurrentSize(info);
      if (typeof ResizeObserver !== 'undefined') {
        let lastW = layerRef.current.clientWidth;
        resizeObs = new ResizeObserver(() => {
          const w = layerRef.current?.clientWidth ?? 0;
          if (Math.abs(w - lastW) > 1) {
            lastW = w;
            void renderForCurrentSize(info);
          }
        });
        resizeObs.observe(layerRef.current);
      }
    });

    return () => {
      cancelled = true;
      resizeObs?.disconnect();
      activeLayer?.cancel();
    };
  }, [page, getTextContent, textDocRef, textDocReady]);

  return <div ref={layerRef} className="cerne-pdf-text-layer" />;
}

function LazyNativePdfPage({
  page,
  dpi,
  maxWidth,
  rotation,
  imgFilter,
  fetchPage,
  evictPage,
  getTextContent,
  textDocRef,
  textDocReady,
  onToggleZoom,
  onVisible,
  onFirstPageError,
}: {
  page: number;
  dpi: number;
  maxWidth: number;
  rotation: number;
  imgFilter: string;
  fetchPage: (p: number) => Promise<string>;
  evictPage: (p: number, dpi: number) => void;
  getTextContent: (p: number) => Promise<PdfTextSpan | null>;
  textDocRef: React.MutableRefObject<PDFDocumentProxy | null>;
  textDocReady: number;
  onToggleZoom?: () => void;
  onVisible?: (p: number) => void;
  onFirstPageError?: () => void;
}) {
  const hostRef = useRef<HTMLDivElement>(null);
  const [url, setUrl] = useState<string | null>(null);
  const [reloading, setReloading] = useState(false);
  const [isNearViewport, setIsNearViewport] = useState(false);
  const [error, setError] = useState(false);
  const attemptedRef = useRef(false);
  const activeDpiRef = useRef<number | null>(null);
  const prevDpiRef = useRef<number>(dpi);
  const keepMountedRef = useRef(true);
  const loadGenRef = useRef(0);
  const onVisibleRef = useRef(onVisible);
  onVisibleRef.current = onVisible;
  const onFirstPageErrorRef = useRef(onFirstPageError);
  onFirstPageErrorRef.current = onFirstPageError;

  // Ao mudar DPI após um carregamento prévio, mantém a imagem anterior visível com leve
  // transparência até o novo DPI ficar pronto (revogando a URL antiga só na substituição).
  useEffect(() => {
    if (prevDpiRef.current === dpi) return;
    prevDpiRef.current = dpi;
    attemptedRef.current = false;
    setError(false);
    if (activeDpiRef.current !== null) {
      setReloading(true);
    }
  }, [dpi]);

  useEffect(() => {
    const el = hostRef.current;
    if (!el || typeof IntersectionObserver === 'undefined') return;
    let cancelled = false;
    const loadNow = () => {
      if (attemptedRef.current) return;
      attemptedRef.current = true;
      keepMountedRef.current = true;
      const myGen = ++loadGenRef.current;
      void fetchPage(page)
        .then((u) => {
          if (cancelled || loadGenRef.current !== myGen || !keepMountedRef.current) {
            // Página saiu da janela de 1400px ou effect foi cancelado antes da resposta.
            if (!keepMountedRef.current) {
              evictPage(page, dpi);
            }
            attemptedRef.current = false;
            return;
          }
          const prevDpi = activeDpiRef.current;
          activeDpiRef.current = dpi;
          setUrl(u);
          setReloading(false);
          if (prevDpi !== null && prevDpi !== dpi) {
            evictPage(page, prevDpi);
          }
        })
        .catch(() => {
          if (cancelled || loadGenRef.current !== myGen) {
            attemptedRef.current = false;
            return;
          }
          setReloading(false);
          if (onFirstPageErrorRef.current) {
            onFirstPageErrorRef.current();
          } else {
            setError(true);
          }
        });
    };
    const observer = new IntersectionObserver(
      (entries) => {
        const intersecting = entries.some((e) => e.isIntersecting);
        setIsNearViewport(intersecting);
        if (intersecting) {
          loadNow();
        }
      },
      { rootMargin: '600px 0px 600px 0px', threshold: 0 },
    );
    // Descarrega imagens e Blob URLs de páginas muito distantes (>1400px) para evitar OOM em PDFs longos no Android.
    const unloadObserver = new IntersectionObserver(
      (entries) => {
        const keepMounted = entries.some((e) => e.isIntersecting);
        keepMountedRef.current = keepMounted;
        if (!keepMounted) {
          loadGenRef.current += 1;
          attemptedRef.current = false;
          const prevDpi = activeDpiRef.current;
          activeDpiRef.current = null;
          setUrl(null);
          setReloading(false);
          if (prevDpi !== null) {
            evictPage(page, prevDpi);
          }
          evictPage(page, dpi);
        }
      },
      { rootMargin: '1400px 0px 1400px 0px', threshold: 0 },
    );
    const visibleObserver = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          onVisibleRef.current?.(page);
        }
      },
      { rootMargin: '-25% 0px -55% 0px', threshold: 0 },
    );
    observer.observe(el);
    unloadObserver.observe(el);
    visibleObserver.observe(el);
    return () => {
      cancelled = true;
      loadGenRef.current += 1;
      observer.disconnect();
      unloadObserver.disconnect();
      visibleObserver.disconnect();
    };
  }, [page, dpi, fetchPage, evictPage]);

  const pageRotateStyle =
    rotation % 360 !== 0
      ? { transform: `rotate(${rotation}deg)`, transformOrigin: 'center center' }
      : undefined;

  return (
    <div
      ref={hostRef}
      data-pdf-page={page}
      className="flex w-full items-center justify-center rounded-lg bg-black/5 shadow-lg"
      style={{ maxWidth, minHeight: url ? undefined : Math.round(maxWidth * 1.38) }}
    >
      {url ? (
        <div
          className="relative w-full transition-transform duration-200"
          style={{ containerType: 'inline-size' as const, ...pageRotateStyle }}
          onDoubleClick={(e) => {
            if (window.getSelection()?.toString().trim()) return;
            e.stopPropagation();
            onToggleZoom?.();
          }}
        >
          <img
            src={url}
            alt={`Página ${page}`}
            decoding="async"
            className="cerne-fade-in h-auto w-full select-none rounded-lg transition-opacity duration-150"
            style={{ filter: imgFilter, opacity: reloading ? 0.8 : 1 }}
          />
          {isNearViewport && (
            <PdfTextOverlay
              page={page}
              getTextContent={getTextContent}
              textDocRef={textDocRef}
              textDocReady={textDocReady}
            />
          )}
        </div>
      ) : error ? (
        <span className="py-12 text-xs opacity-60">Falha ao renderizar página {page}</span>
      ) : (
        <span className="py-12 text-xs opacity-50">Página {page}...</span>
      )}
    </div>
  );
}

function PdfJsFallbackReader({
  data,
  page,
  maxWidth,
  rotation = 0,
  theme,
  layoutMode = 'paged',
  onLoadedPages,
  onVisiblePageChange,
}: {
  data: ArrayBuffer;
  page: number;
  maxWidth: number;
  rotation?: number;
  theme: ReaderTheme;
  layoutMode?: 'paged' | 'scroll';
  onLoadedPages: (numPages: number) => void;
  onVisiblePageChange?: (page: number) => void;
}) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const scrollRootRef = useRef<HTMLDivElement>(null);
  const lastProgrammaticPageRef = useRef<number>(page);
  const [pdfDoc, setPdfDoc] = useState<PDFDocumentProxy | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [rendering, setRendering] = useState(true);
  const onLoadedPagesRef = useRef(onLoadedPages);
  onLoadedPagesRef.current = onLoadedPages;

  useEffect(() => {
    let cancelled = false;
    setPdfDoc(null);
    setError(null);
    setRendering(true);

    const copy = new Uint8Array(data.slice(0));
    const loadingTask = pdfjsLib.getDocument({
      data: copy,
      useSystemFonts: true,
      useWasm: false,
    });

    void loadingTask.promise
      .then((doc) => {
        if (cancelled) {
          void loadingTask.destroy().catch(() => {});
          return;
        }
        setPdfDoc(doc);
        onLoadedPagesRef.current(doc.numPages);
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        const name = (err as { name?: string })?.name;
        setError(
          name === 'PasswordException'
            ? 'Este PDF está protegido por senha.'
            : 'Não foi possível renderizar este arquivo PDF.',
        );
        setRendering(false);
      });

    return () => {
      cancelled = true;
      void loadingTask.destroy().catch(() => {});
    };
  }, [data]);

  useEffect(() => {
    if (layoutMode === 'scroll' || !pdfDoc || !canvasRef.current) return;
    let cancelled = false;
    let renderTask: RenderTask | null = null;
    setRendering(true);
    setError(null);

    const clampedPage = Math.max(1, Math.min(pdfDoc.numPages, page));
    void pdfDoc
      .getPage(clampedPage)
      .then((pdfPage) => {
        if (cancelled || !canvasRef.current) return;
        const baseViewport = pdfPage.getViewport({ scale: 1, rotation });
        const dpr = Math.min(2, window.devicePixelRatio || 1);
        const cssWidth = Math.max(240, Math.min(maxWidth, window.innerWidth - 32));
        let scale = (cssWidth / Math.max(1, baseViewport.width)) * dpr;

        const targetPixels = baseViewport.width * scale * baseViewport.height * scale;
        if (targetPixels > MAX_CANVAS_PIXELS) {
          scale *= Math.sqrt(MAX_CANVAS_PIXELS / targetPixels);
        }

        const viewport = pdfPage.getViewport({ scale, rotation });
        const canvas = canvasRef.current;
        canvas.width = Math.max(1, Math.floor(viewport.width));
        canvas.height = Math.max(1, Math.floor(viewport.height));
        canvas.style.width = `${Math.round(viewport.width / dpr)}px`;
        canvas.style.height = `${Math.round(viewport.height / dpr)}px`;

        renderTask = pdfPage.render({ canvas, viewport });
        return renderTask.promise.then(() => {
          pdfPage.cleanup();
          if (!cancelled) setRendering(false);
        });
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        if ((err as { name?: string })?.name === 'RenderingCancelledException') return;
        setError('Falha ao renderizar esta página do PDF.');
        setRendering(false);
      });

    return () => {
      cancelled = true;
      renderTask?.cancel();
    };
  }, [pdfDoc, page, maxWidth, rotation, layoutMode]);

  useEffect(() => {
    if (layoutMode !== 'scroll' || !pdfDoc) return;
    if (lastProgrammaticPageRef.current === page) return;
    const target = scrollRootRef.current?.querySelector<HTMLElement>(`[data-pdf-page="${page}"]`);
    if (!target) return;
    lastProgrammaticPageRef.current = page;
    target.scrollIntoView({ behavior: 'auto', block: 'start' });
  }, [layoutMode, page, pdfDoc]);

  if (error) {
    return (
      <div className="rounded-xl border border-warn/30 bg-warn-soft p-6 text-center text-xs text-warn">
        {error}
      </div>
    );
  }

  const canvasFilter =
    theme === 'dark'
      ? 'invert(0.88) hue-rotate(180deg)'
      : theme === 'amoled'
        ? 'invert(0.96) hue-rotate(180deg)'
        : theme === 'sepia'
          ? 'sepia(0.28) brightness(0.98)'
          : 'none';

  if (layoutMode === 'scroll' && pdfDoc) {
    const pages = Array.from({ length: pdfDoc.numPages }, (_, i) => i + 1);
    return (
      <div ref={scrollRootRef} className="flex w-full flex-col items-center gap-4">
        {pages.map((p) => (
          <LazyPdfJsPage
            key={p}
            pdfDoc={pdfDoc}
            page={p}
            maxWidth={maxWidth}
            rotation={rotation}
            canvasFilter={canvasFilter}
            onVisible={(vp) => {
              lastProgrammaticPageRef.current = vp;
              onVisiblePageChange?.(vp);
            }}
          />
        ))}
      </div>
    );
  }

  return (
    <div className="flex w-full flex-col items-center">
      {rendering && (
        <div className="mb-3 text-[11px] opacity-60">Renderizando página...</div>
      )}
      <canvas
        ref={canvasRef}
        className="max-w-full rounded-lg shadow-lg transition-opacity duration-150"
        style={{
          filter: canvasFilter,
          opacity: rendering ? 0.65 : 1,
        }}
      />
    </div>
  );
}

function LazyPdfJsPage({
  pdfDoc,
  page,
  maxWidth,
  rotation = 0,
  canvasFilter,
  onVisible,
}: {
  pdfDoc: PDFDocumentProxy;
  page: number;
  maxWidth: number;
  rotation?: number;
  canvasFilter: string;
  onVisible?: (p: number) => void;
}) {
  const hostRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [visible, setVisible] = useState(page <= 2);
  const [rendered, setRendered] = useState(false);

  useEffect(() => {
    const el = hostRef.current;
    if (!el || typeof IntersectionObserver === 'undefined') {
      setVisible(true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          setVisible(true);
        }
      },
      { rootMargin: '400px 0px 400px 0px', threshold: 0 },
    );
    const visibleObserver = onVisible
      ? new IntersectionObserver(
          (entries) => {
            if (entries.some((e) => e.isIntersecting)) {
              onVisible(page);
            }
          },
          { rootMargin: '-25% 0px -55% 0px', threshold: 0 },
        )
      : null;
    observer.observe(el);
    visibleObserver?.observe(el);
    return () => {
      observer.disconnect();
      visibleObserver?.disconnect();
    };
  }, [page, onVisible]);

  useEffect(() => {
    if (!visible || !canvasRef.current) return;
    let cancelled = false;
    let renderTask: RenderTask | null = null;
    setRendered(false);

    void pdfDoc
      .getPage(page)
      .then((pdfPage) => {
        if (cancelled || !canvasRef.current) return;
        const baseViewport = pdfPage.getViewport({ scale: 1, rotation });
        const dpr = Math.min(2, window.devicePixelRatio || 1);
        const cssWidth = Math.max(240, Math.min(maxWidth, window.innerWidth - 16));
        let scale = (cssWidth / Math.max(1, baseViewport.width)) * dpr;
        const targetPixels = baseViewport.width * scale * baseViewport.height * scale;
        if (targetPixels > MAX_CANVAS_PIXELS) {
          scale *= Math.sqrt(MAX_CANVAS_PIXELS / targetPixels);
        }
        const viewport = pdfPage.getViewport({ scale, rotation });
        const canvas = canvasRef.current;
        canvas.width = Math.max(1, Math.floor(viewport.width));
        canvas.height = Math.max(1, Math.floor(viewport.height));
        canvas.style.width = `${Math.round(viewport.width / dpr)}px`;
        canvas.style.height = `${Math.round(viewport.height / dpr)}px`;

        renderTask = pdfPage.render({ canvas, viewport });
        return renderTask.promise.then(() => {
          pdfPage.cleanup();
          if (!cancelled) setRendered(true);
        });
      })
      .catch(() => {});

    return () => {
      cancelled = true;
      renderTask?.cancel();
    };
  }, [visible, pdfDoc, page, maxWidth, rotation]);

  return (
    <div
      ref={hostRef}
      data-pdf-page={page}
      className="flex w-full items-center justify-center rounded-lg bg-black/5 shadow-md"
      style={{ maxWidth, minHeight: rendered ? undefined : Math.round(Math.min(maxWidth, 420) * 1.35) }}
    >
      <canvas
        ref={canvasRef}
        className="max-w-full rounded-lg transition-opacity duration-150"
        style={{ filter: canvasFilter, opacity: rendered ? 1 : 0 }}
      />
    </div>
  );
}
