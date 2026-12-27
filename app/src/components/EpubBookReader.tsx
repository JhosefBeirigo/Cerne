import DOMPurify from 'dompurify';
import { ChevronLeft, ChevronRight, List } from 'lucide-react';
import { forwardRef, useCallback, useEffect, useImperativeHandle, useRef, useState } from 'react';

export interface EpubBookHandle {
  prev: () => void;
  next: () => void;
  goToPercent: (percent: number) => void;
}

export interface EpubBookReaderProps {
  data: ArrayBuffer;
  initialCfi?: string | null;
  layoutMode?: 'paged' | 'scroll';
  bgColor: string;
  textColor: string;
  fontFamily: string;
  fontSize: number;
  lineHeight: number;
  maxWidth: number;
  onProgress: (percent: number, page: number, totalPages: number, cfi?: string) => void;
  onToggleChrome: () => void;
}

interface ZipEntry {
  dir?: boolean;
  async: (type: 'string' | 'uint8array') => Promise<unknown>;
}

interface EpubChapter {
  index: number;
  path: string;
  label: string;
}

interface LoadedChapter {
  chapter: EpubChapter;
  title: string;
  html: string;
}

interface ZipIndex {
  files: Record<string, ZipEntry>;
  byLower: Map<string, ZipEntry>;
  byTail: Map<string, ZipEntry>;
}

function parseXmlAttributes(tag: string): Record<string, string> {
  const attrs: Record<string, string> = {};
  const re = /([a-zA-Z_:][\w:.-]*)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
  let match: RegExpExecArray | null;
  while ((match = re.exec(tag)) !== null) {
    attrs[match[1].toLowerCase()] = match[2] ?? match[3] ?? '';
  }
  return attrs;
}

function resolveRelativePath(baseFilePath: string, href: string): string {
  let cleanHref = href.split('#')[0].split('?')[0].trim();
  try {
    cleanHref = decodeURIComponent(cleanHref);
  } catch {
    // mantém original se houver % inválido
  }
  if (cleanHref.startsWith('/')) {
    return cleanHref.replace(/^\/+/, '');
  }
  const baseParts = baseFilePath.split('/');
  baseParts.pop();
  for (const part of cleanHref.split('/')) {
    if (!part || part === '.') continue;
    if (part === '..') baseParts.pop();
    else baseParts.push(part);
  }
  return baseParts.join('/');
}

function detectImageMime(
  bytes: Uint8Array,
): 'image/jpeg' | 'image/png' | 'image/webp' | 'image/gif' | null {
  if (bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) {
    return 'image/jpeg';
  }
  if (
    bytes.length >= 8 &&
    bytes[0] === 0x89 &&
    bytes[1] === 0x50 &&
    bytes[2] === 0x4e &&
    bytes[3] === 0x47
  ) {
    return 'image/png';
  }
  if (
    bytes.length >= 12 &&
    bytes[0] === 0x52 &&
    bytes[1] === 0x49 &&
    bytes[2] === 0x46 &&
    bytes[3] === 0x46 &&
    bytes[8] === 0x57 &&
    bytes[9] === 0x45 &&
    bytes[10] === 0x42 &&
    bytes[11] === 0x50
  ) {
    return 'image/webp';
  }
  if (bytes.length >= 6 && bytes[0] === 0x47 && bytes[1] === 0x49 && bytes[2] === 0x46) {
    return 'image/gif';
  }
  return null;
}

function bytesToBase64(bytes: Uint8Array): string {
  let binary = '';
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

function parseInitialChapter(initialCfi?: string | null): number {
  if (!initialCfi) return 0;
  const m = /^chap:(\d+)$/.exec(initialCfi.trim());
  if (!m) return 0;
  return Math.max(0, Number.parseInt(m[1], 10));
}

function humanChapterLabel(path: string, idx: number): string {
  const base = (path.split('/').pop() ?? path).replace(/\.(xhtml|html|htm|xml)$/i, '');
  const clean = base.replace(/[_-]+/g, ' ').trim();
  return clean ? `${idx + 1}. ${clean}` : `Capítulo ${idx + 1}`;
}

function lookupEntry(idx: ZipIndex | null, targetPath: string): ZipEntry | null {
  if (!idx) return null;
  const clean = targetPath.replace(/^\/+/, '');
  const direct = idx.files[clean] ?? idx.byLower.get(clean.toLowerCase());
  if (direct && !direct.dir) return direct;
  const tail = clean.split('/').pop()?.toLowerCase();
  if (!tail) return null;
  return idx.byTail.get(tail) ?? null;
}

/**
 * Leitor EPUB ultraleve (`JSZip` + `DOMPurify`):
 * - Suporta modo **Capítulo / Página** (`paged`) e modo **Rolagem contínua** (`scroll`).
 * - Indexa o ZIP em O(1) uma única vez por arquivo (evita travamentos ao trocar de capítulo).
 */
const EpubBookReader = forwardRef<EpubBookHandle, EpubBookReaderProps>(function EpubBookReader(
  {
    data,
    initialCfi,
    layoutMode = 'scroll',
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
  const zipRef = useRef<ZipIndex | null>(null);
  const initialCfiRef = useRef(initialCfi);
  const onProgressRef = useRef(onProgress);
  onProgressRef.current = onProgress;
  const renderTokenRef = useRef(0);
  const loadingNextRef = useRef(false);
  const chapterCacheRef = useRef<Map<number, LoadedChapter>>(new Map());
  const contentRef = useRef<HTMLDivElement>(null);
  const sentinelRef = useRef<HTMLDivElement>(null);

  const [chapters, setChapters] = useState<EpubChapter[]>([]);
  const [chapterIndex, setChapterIndex] = useState(0);
  const [renderedChapters, setRenderedChapters] = useState<LoadedChapter[]>([]);
  const [tocOpen, setTocOpen] = useState(false);
  const [loading, setLoading] = useState(true);
  const [loadingChapter, setLoadingChapter] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const parseChapter = useCallback(async (chap: EpubChapter): Promise<LoadedChapter> => {
    const cached = chapterCacheRef.current.get(chap.index);
    if (cached) return cached;

    const entry = lookupEntry(zipRef.current, chap.path);
    if (!entry) {
      return {
        chapter: chap,
        title: chap.label,
        html: '<p>Não foi possível carregar este capítulo.</p>',
      };
    }

    const rawHtml = (await entry.async('string')) as string;
    const parser = new DOMParser();
    const parsed = parser.parseFromString(rawHtml, 'text/html');
    const titleFromDom = parsed.querySelector('h1, h2, title')?.textContent?.trim() ?? '';
    const body = parsed.body;
    if (!body) {
      const empty = { chapter: chap, title: titleFromDom.slice(0, 120) || chap.label, html: '' };
      chapterCacheRef.current.set(chap.index, empty);
      return empty;
    }

    const imgs = Array.from(body.querySelectorAll('img'));
    for (const img of imgs.slice(0, 16)) {
      const src = (img.getAttribute('src') ?? '').trim();
      if (!src || src.startsWith('data:')) continue;
      if (/^(https?|javascript|vbscript|file):/i.test(src)) {
        img.remove();
        continue;
      }
      const imgPath = resolveRelativePath(chap.path, src);
      const imgEntry = lookupEntry(zipRef.current, imgPath);
      if (!imgEntry) {
        img.remove();
        continue;
      }
      try {
        const bytes = (await imgEntry.async('uint8array')) as Uint8Array;
        if (bytes.byteLength === 0 || bytes.byteLength > 2 * 1024 * 1024) {
          img.remove();
          continue;
        }
        const mime = detectImageMime(bytes);
        if (!mime) {
          img.remove();
          continue;
        }
        img.setAttribute('src', `data:${mime};base64,${bytesToBase64(bytes)}`);
        img.removeAttribute('srcset');
      } catch {
        img.remove();
      }
    }

    const cleanHtml = DOMPurify.sanitize(body.innerHTML, {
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
      FORBID_ATTR: ['style', 'srcset', 'formaction', 'xlink:href'],
      ALLOW_UNKNOWN_PROTOCOLS: false,
    });

    const result: LoadedChapter = {
      chapter: chap,
      title: titleFromDom.slice(0, 120) || chap.label,
      html: cleanHtml,
    };
    chapterCacheRef.current.set(chap.index, result);
    if (chapterCacheRef.current.size > 20) {
      const oldest = chapterCacheRef.current.keys().next().value;
      if (oldest !== undefined) chapterCacheRef.current.delete(oldest);
    }
    return result;
  }, []);

  const reportProgress = useCallback((idx: number, total: number) => {
    const pct = Math.round(((idx + 1) / Math.max(1, total)) * 100);
    onProgressRef.current(pct, idx + 1, Math.max(1, total), `chap:${idx}`);
  }, []);

  // Carrega e indexa o ZIP exatamente UMA vez por `data`.
  useEffect(() => {
    let cancelled = false;
    renderTokenRef.current += 1;
    const myToken = renderTokenRef.current;
    chapterCacheRef.current.clear();
    setLoading(true);
    setError(null);
    setChapters([]);
    setRenderedChapters([]);
    setTocOpen(false);

    void (async () => {
      try {
        const JSZipModule = await import('jszip');
        const JSZip =
          (JSZipModule as unknown as { default?: typeof JSZipModule }).default ?? JSZipModule;
        const loaded = await JSZip.loadAsync(data.slice(0));
        if (cancelled || renderTokenRef.current !== myToken) return;

        const files = loaded.files as unknown as Record<string, ZipEntry>;
        const byLower = new Map<string, ZipEntry>();
        const byTail = new Map<string, ZipEntry>();
        for (const [k, v] of Object.entries(files)) {
          if (v.dir) continue;
          const lower = k.toLowerCase();
          byLower.set(lower, v);
          const tail = lower.split('/').pop();
          if (tail && !byTail.has(tail)) byTail.set(tail, v);
        }
        zipRef.current = { files, byLower, byTail };

        // 1) Localiza OPF
        let opfPath: string | null = null;
        const containerEntry = byLower.get('meta-inf/container.xml');
        if (containerEntry) {
          const containerXml = (await containerEntry.async('string')) as string;
          const m = containerXml.match(/full-path\s*=\s*(?:"([^"]+)"|'([^']+)')/i);
          opfPath = m?.[1] ?? m?.[2] ?? null;
        }
        if (!opfPath) {
          opfPath =
            Object.keys(files).find((k) => !files[k].dir && k.toLowerCase().endsWith('.opf')) ??
            null;
        }

        const chapList: EpubChapter[] = [];
        if (opfPath) {
          const opfEntry = lookupEntry(zipRef.current, opfPath);
          if (opfEntry) {
            const opfText = (await opfEntry.async('string')) as string;
            const manifest = new Map<string, string>();
            const itemRe = /<(?:\w+:)?item\b[^>]*>/gi;
            let im: RegExpExecArray | null;
            while ((im = itemRe.exec(opfText)) !== null) {
              const attrs = parseXmlAttributes(im[0]);
              if (attrs.id && attrs.href) {
                manifest.set(attrs.id, resolveRelativePath(opfPath, attrs.href));
              }
            }
            const itemrefRe = /<(?:\w+:)?itemref\b[^>]*>/gi;
            let rm: RegExpExecArray | null;
            while ((rm = itemrefRe.exec(opfText)) !== null) {
              const attrs = parseXmlAttributes(rm[0]);
              const idref = attrs.idref;
              if (!idref) continue;
              const href = manifest.get(idref);
              if (href && /\.(xhtml|html|htm|xml)$/i.test(href)) {
                chapList.push({
                  index: chapList.length,
                  path: href,
                  label: humanChapterLabel(href, chapList.length),
                });
              }
            }
          }
        }

        if (chapList.length === 0) {
          const htmlPaths = Object.keys(files)
            .filter((k) => !files[k].dir && /\.(xhtml|html|htm)$/i.test(k))
            .sort((a, b) => a.localeCompare(b, 'pt-BR', { numeric: true }));
          htmlPaths.forEach((p, idx) => {
            chapList.push({ index: idx, path: p, label: humanChapterLabel(p, idx) });
          });
        }

        if (chapList.length === 0) {
          if (!cancelled) {
            setError('Nenhum capítulo legível encontrado neste arquivo EPUB.');
            setLoading(false);
          }
          return;
        }

        const startIdx = Math.min(chapList.length - 1, parseInitialChapter(initialCfiRef.current));
        const firstLoaded = await parseChapter(chapList[startIdx]);
        if (cancelled || renderTokenRef.current !== myToken) return;

        setChapters(chapList);
        setChapterIndex(startIdx);
        setRenderedChapters([firstLoaded]);
        reportProgress(startIdx, chapList.length);
        setLoading(false);
      } catch (err) {
        console.warn('[cerne] erro ao abrir EPUB:', err);
        if (!cancelled) {
          setError('Este arquivo EPUB parece estar corrompido ou não é um ZIP válido.');
          setLoading(false);
        }
      }
    })();

    return () => {
      cancelled = true;
      renderTokenRef.current += 1;
      zipRef.current = null;
    };
  }, [data, parseChapter, reportProgress]);

  const goToChapter = useCallback(
    (idx: number) => {
      if (chapters.length === 0) return;
      const clamped = Math.max(0, Math.min(chapters.length - 1, idx));
      renderTokenRef.current += 1;
      const myToken = renderTokenRef.current;

      setTocOpen(false);
      setChapterIndex(clamped);
      setLoadingChapter(true);

      // Cede um frame antes de decodificar/sanitizar para nunca travar o clique.
      window.setTimeout(() => {
        void parseChapter(chapters[clamped])
          .then((loaded) => {
            if (renderTokenRef.current !== myToken) return;
            setRenderedChapters([loaded]);
            setLoadingChapter(false);
            reportProgress(clamped, chapters.length);
            contentRef.current?.closest('.overflow-y-auto')?.scrollTo({ top: 0, behavior: 'auto' });
          })
          .catch(() => {
            if (renderTokenRef.current === myToken) setLoadingChapter(false);
          });
      }, 0);
    },
    [chapters, parseChapter, reportProgress],
  );

  // Modo rolagem contínua: carrega automaticamente o próximo capítulo ao se aproximar do fim.
  const appendNextChapter = useCallback(() => {
    if (layoutMode !== 'scroll' || loadingNextRef.current || chapters.length === 0) return;
    const lastIdx = renderedChapters[renderedChapters.length - 1]?.chapter.index ?? chapterIndex;
    const nextIdx = lastIdx + 1;
    if (nextIdx >= chapters.length) return;

    loadingNextRef.current = true;
    const myToken = renderTokenRef.current;
    void parseChapter(chapters[nextIdx])
      .then((loaded) => {
        if (renderTokenRef.current !== myToken) return;
        setRenderedChapters((prev) =>
          prev.some((p) => p.chapter.index === nextIdx) ? prev : [...prev, loaded],
        );
        setChapterIndex(nextIdx);
        reportProgress(nextIdx, chapters.length);
      })
      .finally(() => {
        loadingNextRef.current = false;
      });
  }, [layoutMode, chapters, renderedChapters, chapterIndex, parseChapter, reportProgress]);

  useEffect(() => {
    if (layoutMode !== 'scroll' || loading) return;
    const sentinel = sentinelRef.current;
    if (!sentinel || typeof IntersectionObserver === 'undefined') return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          appendNextChapter();
        }
      },
      { rootMargin: '500px' },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [layoutMode, loading, appendNextChapter]);

  // Ao alternar de rolagem -> páginas, mantém apenas o capítulo atual visível.
  useEffect(() => {
    if (layoutMode === 'paged' && renderedChapters.length > 1) {
      const current = renderedChapters.find((r) => r.chapter.index === chapterIndex) ?? renderedChapters[0];
      if (current) setRenderedChapters([current]);
    }
  }, [layoutMode, renderedChapters, chapterIndex]);

  useImperativeHandle(
    ref,
    () => ({
      prev: () => goToChapter(chapterIndex - 1),
      next: () => goToChapter(chapterIndex + 1),
      goToPercent: (percent: number) => {
        if (chapters.length === 0) return;
        const target = Math.round(
          (Math.min(100, Math.max(0, percent)) / 100) * (chapters.length - 1),
        );
        goToChapter(target);
      },
    }),
    [chapterIndex, chapters.length, goToChapter],
  );

  if (error) {
    return (
      <div className="rounded-xl border border-warn/30 bg-warn-soft p-6 text-center text-xs text-warn">
        {error}
      </div>
    );
  }

  if (loading) {
    return <div className="py-20 text-center text-xs opacity-65">Abrindo EPUB...</div>;
  }

  const lastLoadedIndex =
    renderedChapters[renderedChapters.length - 1]?.chapter.index ?? chapterIndex;
  const hasMore = lastLoadedIndex < chapters.length - 1;
  const activeTitle =
    renderedChapters.find((r) => r.chapter.index === chapterIndex)?.title ??
    `Capítulo ${chapterIndex + 1}`;

  return (
    <div ref={contentRef} className="mx-auto w-full" style={{ maxWidth }}>
      {/* Barra compacta do capítulo + sumário */}
      <div className="mb-6 flex items-center justify-between gap-2 border-b border-current/10 pb-2 text-xs opacity-80">
        <button
          onClick={(e) => {
            e.stopPropagation();
            setTocOpen((o) => !o);
          }}
          className="flex min-w-0 items-center gap-1.5 rounded-md px-2 py-1 transition hover:bg-current/10"
          title="Abrir lista de capítulos"
        >
          <List className="h-3.5 w-3.5 shrink-0" />
          <span className="truncate">{activeTitle}</span>
        </button>
        <span className="shrink-0 tabular-nums text-[11px]">
          {chapterIndex + 1} / {chapters.length}
        </span>
      </div>

      {tocOpen && (
        <div
          onClick={(e) => e.stopPropagation()}
          className="cerne-pop mb-6 max-h-64 overflow-y-auto rounded-xl border border-current/15 p-2 text-xs shadow-lg"
          style={{ backgroundColor: bgColor }}
        >
          {chapters.map((c) => (
            <button
              key={c.index}
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                goToChapter(c.index);
              }}
              className={`block w-full truncate rounded-lg px-2.5 py-1.5 text-left transition ${
                c.index === chapterIndex
                  ? 'bg-current/10 font-semibold'
                  : 'opacity-75 hover:bg-current/5 hover:opacity-100'
              }`}
            >
              {c.label}
            </button>
          ))}
        </div>
      )}

      {loadingChapter ? (
        <div className="py-16 text-center text-xs opacity-60">Carregando capítulo...</div>
      ) : (
        <div className="space-y-12">
          {renderedChapters.map((item, pos) => (
            <section key={item.chapter.index} className="cerne-slide-up">
              {pos > 0 && (
                <div className="mb-6 flex items-center gap-3 text-[11px] uppercase tracking-wider opacity-45">
                  <div className="h-px flex-1 bg-current/20" />
                  <span className="truncate">{item.title}</span>
                  <div className="h-px flex-1 bg-current/20" />
                </div>
              )}
              <article
                onClick={onToggleChrome}
                className="cerne-epub-body select-text space-y-4 break-words [&_a]:underline [&_blockquote]:border-l-2 [&_blockquote]:border-current/30 [&_blockquote]:pl-4 [&_blockquote]:italic [&_h1]:mb-4 [&_h1]:text-2xl [&_h1]:font-bold [&_h2]:mb-3 [&_h2]:text-xl [&_h2]:font-semibold [&_h3]:mb-2 [&_h3]:text-lg [&_h3]:font-semibold [&_img]:mx-auto [&_img]:my-4 [&_img]:max-h-[70vh] [&_img]:max-w-full [&_img]:rounded [&_p]:mb-3 [&_p]:text-justify"
                style={{
                  color: textColor,
                  fontFamily,
                  fontSize,
                  lineHeight,
                }}
                dangerouslySetInnerHTML={{ __html: item.html }}
              />
            </section>
          ))}
        </div>
      )}

      {layoutMode === 'scroll' ? (
        <div className="mt-10 text-center text-xs">
          <div ref={sentinelRef} className="h-4 w-full" />
          {hasMore ? (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                appendNextChapter();
              }}
              className="rounded-lg border border-current/20 px-4 py-1.5 opacity-75 transition hover:bg-current/10 hover:opacity-100"
            >
              Carregar próximo capítulo ({lastLoadedIndex + 2}/{chapters.length})
            </button>
          ) : (
            <div className="py-4 opacity-45">Fim do livro</div>
          )}
        </div>
      ) : (
        <div className="mt-10 flex items-center justify-between border-t border-current/10 pt-4 text-xs">
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              goToChapter(chapterIndex - 1);
            }}
            disabled={chapterIndex <= 0}
            className="flex items-center gap-1 rounded-lg border border-current/20 px-3 py-1.5 transition hover:bg-current/10 disabled:opacity-30"
          >
            <ChevronLeft className="h-3.5 w-3.5" />
            Capítulo anterior
          </button>
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              goToChapter(chapterIndex + 1);
            }}
            disabled={chapterIndex >= chapters.length - 1}
            className="flex items-center gap-1 rounded-lg border border-current/20 px-3 py-1.5 transition hover:bg-current/10 disabled:opacity-30"
          >
            Próximo capítulo
            <ChevronRight className="h-3.5 w-3.5" />
          </button>
        </div>
      )}
    </div>
  );
});

export default EpubBookReader;
