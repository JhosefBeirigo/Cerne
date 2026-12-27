import * as pdfjsLib from 'pdfjs-dist';
import type { PDFDocumentProxy, RenderTask } from 'pdfjs-dist/types/src/display/api';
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

interface PdfCanvasReaderProps {
  data: ArrayBuffer | null;
  fileId?: string;
  zone?: 'public' | 'vault';
  currentPage: number;
  maxWidth: number;
  rotation?: number;
  theme: ReaderTheme;
  layoutMode?: 'paged' | 'scroll';
  onLoadedPages: (numPages: number) => void;
  onVisiblePageChange?: (page: number) => void;
  onFallbackRequestBytes?: () => void;
}

function toPngBlob(raw: ArrayBuffer | Uint8Array | number[]): Blob {
  if (raw instanceof ArrayBuffer) return new Blob([raw], { type: 'image/png' });
  if (raw instanceof Uint8Array) {
    return new Blob([raw.buffer.slice(raw.byteOffset, raw.byteOffset + raw.byteLength) as ArrayBuffer], {
      type: 'image/png',
    });
  }
  return new Blob([new Uint8Array(raw)], { type: 'image/png' });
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
  currentPage: page,
  maxWidth,
  rotation = 0,
  theme,
  layoutMode = 'paged',
  onLoadedPages,
  onVisiblePageChange,
  onFallbackRequestBytes,
}: PdfCanvasReaderProps) {
  const useNative = Boolean(isTauriRuntime() && fileId && zone === 'public');
  const [nativeFailed, setNativeFailed] = useState(false);

  const rotateStyle =
    rotation % 360 !== 0
      ? { transform: `rotate(${rotation}deg)`, transformOrigin: 'center center' }
      : undefined;

  if (useNative && !nativeFailed && fileId) {
    return (
      <div style={rotateStyle} className="transition-transform duration-200">
        <NativeMuPdfReader
          fileId={fileId}
          page={page}
          maxWidth={maxWidth}
          theme={theme}
          layoutMode={layoutMode}
          onLoadedPages={onLoadedPages}
          onVisiblePageChange={onVisiblePageChange}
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
  );
}

function NativeMuPdfReader({
  fileId,
  page,
  maxWidth,
  theme,
  layoutMode,
  onLoadedPages,
  onVisiblePageChange,
  onFallback,
}: {
  fileId: string;
  page: number;
  maxWidth: number;
  theme: ReaderTheme;
  layoutMode: 'paged' | 'scroll';
  onLoadedPages: (numPages: number) => void;
  onVisiblePageChange?: (page: number) => void;
  onFallback: () => void;
}) {
  const [imgUrl, setImgUrl] = useState<string | null>(null);
  const [totalPages, setTotalPages] = useState<number>(1);
  const [loading, setLoading] = useState(true);
  const cacheRef = useRef<Map<string, string>>(new Map());
  const inflightRef = useRef<Map<string, Promise<string>>>(new Map());
  const onLoadedPagesRef = useRef(onLoadedPages);
  onLoadedPagesRef.current = onLoadedPages;
  const onFallbackRef = useRef(onFallback);
  onFallbackRef.current = onFallback;

  const dpi = Math.min(200, Math.max(110, Math.round((maxWidth / 600) * 130)));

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

  // Em modo scroll, revoga URLs antigas de outro DPI para evitar vazamento de memória.
  useEffect(() => {
    if (layoutMode !== 'scroll') return;
    const suffix = `:${dpi}`;
    for (const [k, u] of cacheRef.current.entries()) {
      if (!k.endsWith(suffix)) {
        URL.revokeObjectURL(u);
        cacheRef.current.delete(k);
      }
    }
  }, [dpi, layoutMode]);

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

  const fetchPage = useCallback(
    (targetPage: number): Promise<string> => {
      const key = `${fileId}:${targetPage}:${dpi}`;
      const existing = cacheRef.current.get(key);
      if (existing) return Promise.resolve(existing);
      const pending = inflightRef.current.get(key);
      if (pending) return pending;

      const task = invokeCommand<ArrayBuffer | Uint8Array | number[]>('render_pdf_page', {
        fileId,
        page: targetPage,
        dpi,
      })
        .then((raw) => {
          const url = URL.createObjectURL(toPngBlob(raw));
          cacheRef.current.set(key, url);
          // No modo scroll, NÃO revoga blob: URLs de páginas que ainda estão montadas no DOM.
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
            imgFilter={imgFilter}
            fetchPage={fetchPage}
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

  return (
    <div className="flex w-full flex-col items-center">
      {loading && !imgUrl && (
        <div className="py-16 text-center text-xs opacity-65">Renderizando página...</div>
      )}
      {imgUrl && (
        <img
          src={imgUrl}
          alt={`Página ${page}`}
          className="cerne-fade-in h-auto w-full rounded-lg shadow-lg transition-opacity duration-200"
          style={{
            maxWidth,
            filter: imgFilter,
            opacity: loading ? 0.7 : 1,
          }}
        />
      )}
    </div>
  );
}

function LazyNativePdfPage({
  page,
  dpi,
  maxWidth,
  imgFilter,
  fetchPage,
  onVisible,
  onFirstPageError,
}: {
  page: number;
  dpi: number;
  maxWidth: number;
  imgFilter: string;
  fetchPage: (p: number) => Promise<string>;
  onVisible?: (p: number) => void;
  onFirstPageError?: () => void;
}) {
  const hostRef = useRef<HTMLDivElement>(null);
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState(false);
  const attemptedRef = useRef(false);

  // Invalida imagem já carregada quando o zoom/DPI muda.
  useEffect(() => {
    attemptedRef.current = false;
    setUrl(null);
    setError(false);
  }, [dpi]);

  useEffect(() => {
    const el = hostRef.current;
    if (!el || typeof IntersectionObserver === 'undefined') return;
    let cancelled = false;
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          if (!attemptedRef.current) {
            attemptedRef.current = true;
            void fetchPage(page)
              .then((u) => {
                if (!cancelled) setUrl(u);
              })
              .catch(() => {
                if (cancelled) return;
                if (onFirstPageError) {
                  onFirstPageError();
                } else {
                  setError(true);
                }
              });
          }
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
      cancelled = true;
      observer.disconnect();
      visibleObserver?.disconnect();
    };
  }, [page, dpi, fetchPage, onVisible, onFirstPageError]);

  return (
    <div
      ref={hostRef}
      data-pdf-page={page}
      className="flex w-full items-center justify-center rounded-lg bg-black/5 shadow-lg"
      style={{ maxWidth, minHeight: url ? undefined : Math.round(maxWidth * 1.38) }}
    >
      {url ? (
        <img
          src={url}
          alt={`Página ${page}`}
          className="cerne-fade-in h-auto w-full rounded-lg"
          style={{ filter: imgFilter }}
        />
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
