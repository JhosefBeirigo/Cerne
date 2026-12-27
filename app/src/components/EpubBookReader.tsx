import DOMPurify from 'dompurify';
import ePub, { type Book, type Rendition } from 'epubjs';
import { forwardRef, useEffect, useImperativeHandle, useRef, useState } from 'react';

export interface EpubBookHandle {
  prev: () => void;
  next: () => void;
  goToPercent: (percent: number) => void;
}

export interface EpubBookReaderProps {
  data: ArrayBuffer;
  initialCfi?: string | null;
  bgColor: string;
  textColor: string;
  fontFamily: 'serif' | 'sans';
  fontSize: number;
  lineHeight: number;
  maxWidth: number;
  onProgress: (percent: number, page: number, totalPages: number, cfi?: string) => void;
  onToggleChrome: () => void;
}

/** Defesa em profundidade usando DOMPurify sobre `<head>` e `<body>` do capítulo EPUB. */
function sanitizeChapterDocument(doc: Document | null | undefined) {
  if (!doc) return;
  if (doc.head) {
    doc.head
      .querySelectorAll('script, iframe, object, embed, meta, base, link')
      .forEach((el) => {
        if (el.tagName.toLowerCase() === 'link') {
          const rel = (el.getAttribute('rel') ?? '').trim().toLowerCase();
          const rawHref = (el.getAttribute('href') ?? '').trim();
          const hasControl = /[\u0000-\u001f\u007f]/.test(rawHref);
          const href = rawHref.toLowerCase();
          // Permite apenas folhas de estilo relativas locais (sem esquema ":", sem "//", sem controles).
          if (
            rel === 'stylesheet' &&
            !hasControl &&
            href.length > 0 &&
            !href.includes(':') &&
            !href.startsWith('//') &&
            !href.includes('\\') &&
            !href.includes('..')
          ) {
            return;
          }
        }
        el.remove();
      });
    const cspMeta = doc.createElement('meta');
    cspMeta.setAttribute('http-equiv', 'Content-Security-Policy');
    cspMeta.setAttribute(
      'content',
      "default-src 'none'; script-src 'none'; img-src blob: data:; style-src 'unsafe-inline' blob:; font-src blob:;",
    );
    doc.head.prepend(cspMeta);
  }
  if (!doc.body) return;
  const cleanHtml = DOMPurify.sanitize(doc.body.innerHTML, {
    USE_PROFILES: { html: true },
    FORBID_TAGS: [
      'script',
      'style',
      'iframe',
      'object',
      'embed',
      'applet',
      'form',
      'input',
      'textarea',
      'button',
      'select',
      'meta',
      'link',
      'base',
      'svg',
      'math',
    ],
    FORBID_ATTR: ['srcset', 'formaction', 'xlink:href', 'style'],
    ALLOW_UNKNOWN_PROTOCOLS: false,
  });
  doc.body.innerHTML = cleanHtml;
}

const EpubBookReader = forwardRef<EpubBookHandle, EpubBookReaderProps>(function EpubBookReader(
  {
    data,
    initialCfi,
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
  const bookRef = useRef<Book | null>(null);
  const renditionRef = useRef<Rendition | null>(null);
  const onProgressRef = useRef(onProgress);
  onProgressRef.current = onProgress;
  const onToggleChromeRef = useRef(onToggleChrome);
  onToggleChromeRef.current = onToggleChrome;

  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);

  useImperativeHandle(
    ref,
    () => ({
      prev: () => {
        void renditionRef.current?.prev();
      },
      next: () => {
        void renditionRef.current?.next();
      },
      goToPercent: (percent: number) => {
        const book = bookRef.current;
        const rendition = renditionRef.current;
        if (!book || !rendition) return;
        const frac = Math.min(1, Math.max(0, percent / 100));
        if (book.locations && book.locations.length() > 0) {
          const cfi = book.locations.cfiFromPercentage(frac);
          if (cfi) void rendition.display(cfi);
        }
      },
    }),
    [],
  );

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    let cancelled = false;
    setError(null);
    setLoading(true);
    host.innerHTML = '';

    const book: Book = ePub(data.slice(0));
    bookRef.current = book;
    const rendition = book.renderTo(host, {
      width: '100%',
      height: '72vh',
      flow: 'paginated',
      allowScriptedContent: false,
    });
    renditionRef.current = rendition;

    // Sanitiza cada capítulo carregado antes da exibição.
    rendition.hooks.content.register((contents: { document?: Document }) => {
      sanitizeChapterDocument(contents?.document);
    });

    const handleRelocated = (location: {
      start?: { displayed?: { page?: number; total?: number }; percentage?: number; cfi?: string };
    }) => {
      if (cancelled) return;
      const displayed = location?.start?.displayed;
      const page = displayed?.page ?? 1;
      const total = displayed?.total ?? 1;
      let pct =
        typeof location?.start?.percentage === 'number' && location.start.percentage > 0
          ? Math.round(location.start.percentage * 100)
          : Math.round((page / Math.max(1, total)) * 100);
      if (location?.start?.cfi && book.locations && book.locations.length() > 0) {
        const bookPct = book.locations.percentageFromCfi(location.start.cfi);
        if (typeof bookPct === 'number' && Number.isFinite(bookPct)) {
          pct = Math.round(bookPct * 100);
        }
      }
      onProgressRef.current(
        Math.min(100, Math.max(0, pct)),
        Math.max(1, page),
        Math.max(1, total),
        location?.start?.cfi,
      );
    };

    const handleClick = () => {
      if (!cancelled) onToggleChromeRef.current();
    };

    const handleKeyDown = (e: KeyboardEvent) => {
      if (cancelled) return;
      if (e.key === 'ArrowRight') void rendition.next();
      else if (e.key === 'ArrowLeft') void rendition.prev();
    };

    rendition.on('relocated', handleRelocated);
    rendition.on('click', handleClick);
    rendition.on('keydown', handleKeyDown);

    void book.ready
      .then(() => book.locations.generate(1024).catch(() => []))
      .catch(() => {});

    void rendition
      .display(initialCfi ?? undefined)
      .then(() => {
        if (!cancelled) setLoading(false);
      })
      .catch(() => {
        if (!cancelled) {
          setError('Não foi possível renderizar este arquivo EPUB.');
          setLoading(false);
        }
      });

    return () => {
      cancelled = true;
      renditionRef.current = null;
      bookRef.current = null;
      try {
        rendition.off('relocated', handleRelocated);
        rendition.off('click', handleClick);
        rendition.off('keydown', handleKeyDown);
        // Workaround para bug do epubjs@0.3.93 onde archive.destroy() revoga as chaves e não os valores blob:.
        const urlCache = (book.archive as unknown as { urlCache?: Record<string, string> })
          ?.urlCache;
        if (urlCache) {
          for (const blobUrl of Object.values(urlCache)) {
            if (typeof blobUrl === 'string' && blobUrl.startsWith('blob:')) {
              URL.revokeObjectURL(blobUrl);
            }
          }
        }
        book.destroy();
      } catch {
        // ignore
      }
    };
  }, [data]);

  // Aplica tema e tipografia ao vivo na rendition do EPUB (inclui seletores de texto para Escuro/AMOLED).
  useEffect(() => {
    const rendition = renditionRef.current;
    if (!rendition) return;
    rendition.themes.default({
      'html, body': {
        background: `${bgColor} !important`,
        color: `${textColor} !important`,
        'font-family':
          fontFamily === 'serif'
            ? 'Georgia, Cambria, "Times New Roman", serif !important'
            : 'Inter, system-ui, -apple-system, sans-serif !important',
        'font-size': `${fontSize}px !important`,
        'line-height': `${lineHeight} !important`,
        padding: '0 12px !important',
      },
      'p, span, li, div, blockquote, h1, h2, h3, h4, h5, h6, a, a:visited': {
        color: `${textColor} !important`,
      },
    });
  }, [bgColor, textColor, fontFamily, fontSize, lineHeight]);

  // Redimensiona a rendition quando a largura de coluna muda.
  useEffect(() => {
    const rendition = renditionRef.current;
    if (!rendition) return;
    try {
      rendition.resize(maxWidth, Math.round(window.innerHeight * 0.72));
    } catch {
      // ignore
    }
  }, [maxWidth]);

  if (error) {
    return (
      <div className="rounded-xl border border-warn/30 bg-warn-soft p-6 text-center text-xs text-warn">
        {error}
      </div>
    );
  }

  return (
    <div className="mx-auto w-full" style={{ maxWidth }}>
      {loading && <div className="mb-3 text-center text-[11px] opacity-60">Carregando EPUB...</div>}
      <div ref={hostRef} className="w-full overflow-hidden rounded-lg" />
    </div>
  );
});

export default EpubBookReader;
