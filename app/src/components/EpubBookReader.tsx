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

function detectImageMime(bytes: Uint8Array): 'image/jpeg' | 'image/png' | 'image/webp' | 'image/gif' | null {
  if (bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) {
    return 'image/jpeg';
  }
  if (bytes.length >= 8 && bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47) {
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

/**
 * Leitor EPUB leve e rápido baseado em `JSZip` + `DOMPurify` (sem `epubjs`, sem `<iframe>` e sem leaks `blob:`).
 * Abre em poucos milissegundos e aplica temas/fontes do Cerne nativamente.
 */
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
  const zipRef = useRef<{
    files: Record<string, ZipEntry>;
    byLower: Map<string, ZipEntry>;
  } | null>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const onProgressRef = useRef(onProgress);
  onProgressRef.current = onProgress;

  const [chapters, setChapters] = useState<EpubChapter[]>([]);
  const [chapterIndex, setChapterIndex] = useState(0);
  const [chapterHtml, setChapterHtml] = useState('');
  const [chapterTitle, setChapterTitle] = useState('');
  const [tocOpen, setTocOpen] = useState(false);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const findEntry = useCallback((targetPath: string): ZipEntry | null => {
    const z = zipRef.current;
    if (!z) return null;
    const clean = targetPath.replace(/^\/+/, '');
    const direct = z.files[clean] ?? z.byLower.get(clean.toLowerCase());
    if (direct && !direct.dir) return direct;
    const tail = clean.split('/').pop()?.toLowerCase();
    if (!tail) return null;
    for (const [k, entry] of Object.entries(z.files)) {
      if (entry.dir) continue;
      const lower = k.toLowerCase();
      if (lower === tail || lower.endsWith(`/${tail}`)) return entry;
    }
    return null;
  }, []);

  const renderChapter = useCallback(
    async (chap: EpubChapter, total: number) => {
      const entry = findEntry(chap.path);
      if (!entry) {
        setChapterHtml('<p>Não foi possível carregar este capítulo.</p>');
        return;
      }
      const rawHtml = (await entry.async('string')) as string;
      const parser = new DOMParser();
      const parsed = parser.parseFromString(rawHtml, 'text/html');
      const titleFromDom =
        parsed.querySelector('h1, h2, title')?.textContent?.trim() ?? '';
      setChapterTitle(titleFromDom.slice(0, 120) || chap.label);

      // Remove scripts, estilos e elementos perigosos antes da sanitização.
      const body = parsed.body;
      if (!body) {
        setChapterHtml('');
        return;
      }

      // Converte imagens locais relativas para `data:` URI seguro (magic-byte check).
      const imgs = Array.from(body.querySelectorAll('img'));
      for (const img of imgs.slice(0, 24)) {
        const src = (img.getAttribute('src') ?? '').trim();
        if (!src || src.startsWith('data:')) continue;
        if (/^(https?|javascript|vbscript|file):/i.test(src)) {
          img.remove();
          continue;
        }
        const imgPath = resolveRelativePath(chap.path, src);
        const imgEntry = findEntry(imgPath);
        if (!imgEntry) {
          img.remove();
          continue;
        }
        try {
          const bytes = (await imgEntry.async('uint8array')) as Uint8Array;
          if (bytes.byteLength === 0 || bytes.byteLength > 3 * 1024 * 1024) {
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

      setChapterHtml(cleanHtml);
      const pct = Math.round(((chap.index + 1) / Math.max(1, total)) * 100);
      onProgressRef.current(pct, chap.index + 1, Math.max(1, total), `chap:${chap.index}`);
      contentRef.current?.closest('.overflow-y-auto')?.scrollTo({ top: 0, behavior: 'auto' });
    },
    [findEntry],
  );

  // Carrega o ZIP e extrai a ordem de capítulos (spine) do OPF.
  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    setChapters([]);
    setChapterHtml('');
    setTocOpen(false);

    void (async () => {
      try {
        const JSZipModule = await import('jszip');
        const JSZip =
          (JSZipModule as unknown as { default?: typeof JSZipModule }).default ?? JSZipModule;
        const loaded = await JSZip.loadAsync(data.slice(0));
        if (cancelled) return;

        const files = loaded.files as unknown as Record<string, ZipEntry>;
        const byLower = new Map<string, ZipEntry>();
        for (const [k, v] of Object.entries(files)) {
          if (!v.dir) byLower.set(k.toLowerCase(), v);
        }
        zipRef.current = { files, byLower };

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
          const opfEntry = findEntry(opfPath);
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

        // Fallback: se o spine estava vazio, lista XHTML/HTML em ordem alfabética.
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

        const startIdx = Math.min(chapList.length - 1, parseInitialChapter(initialCfi));
        if (!cancelled) {
          setChapters(chapList);
          setChapterIndex(startIdx);
          await renderChapter(chapList[startIdx], chapList.length);
          if (!cancelled) setLoading(false);
        }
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
      zipRef.current = null;
    };
  }, [data, findEntry, initialCfi, renderChapter]);

  const goToChapter = useCallback(
    (idx: number) => {
      if (chapters.length === 0) return;
      const clamped = Math.max(0, Math.min(chapters.length - 1, idx));
      setChapterIndex(clamped);
      setTocOpen(false);
      void renderChapter(chapters[clamped], chapters.length);
    },
    [chapters, renderChapter],
  );

  useImperativeHandle(
    ref,
    () => ({
      prev: () => goToChapter(chapterIndex - 1),
      next: () => goToChapter(chapterIndex + 1),
      goToPercent: (percent: number) => {
        if (chapters.length === 0) return;
        const target = Math.round((Math.min(100, Math.max(0, percent)) / 100) * (chapters.length - 1));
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

  return (
    <div ref={contentRef} className="mx-auto w-full" style={{ maxWidth }}>
      {/* Barra compacta do capítulo + sumário */}
      <div className="mb-6 flex items-center justify-between gap-2 border-b border-current/10 pb-2 text-xs opacity-75">
        <button
          onClick={(e) => {
            e.stopPropagation();
            setTocOpen((o) => !o);
          }}
          className="flex min-w-0 items-center gap-1.5 rounded-md px-2 py-1 transition hover:opacity-100"
          title="Abrir lista de capítulos"
        >
          <List className="h-3.5 w-3.5 shrink-0" />
          <span className="truncate">{chapterTitle || `Capítulo ${chapterIndex + 1}`}</span>
        </button>
        <span className="shrink-0 tabular-nums text-[11px]">
          {chapterIndex + 1} / {chapters.length}
        </span>
      </div>

      {tocOpen && (
        <div
          onClick={(e) => e.stopPropagation()}
          className="mb-6 max-h-64 overflow-y-auto rounded-xl border border-current/15 p-2 text-xs"
          style={{ backgroundColor: bgColor }}
        >
          {chapters.map((c) => (
            <button
              key={c.index}
              onClick={() => goToChapter(c.index)}
              className={`block w-full truncate rounded-lg px-2.5 py-1.5 text-left transition ${
                c.index === chapterIndex ? 'bg-current/10 font-semibold' : 'opacity-75 hover:opacity-100'
              }`}
            >
              {c.label}
            </button>
          ))}
        </div>
      )}

      {/* Conteúdo sanitizado do capítulo */}
      <article
        onClick={onToggleChrome}
        className="cerne-epub-body select-text space-y-4 break-words [&_a]:underline [&_blockquote]:border-l-2 [&_blockquote]:border-current/30 [&_blockquote]:pl-4 [&_blockquote]:italic [&_h1]:mb-4 [&_h1]:text-2xl [&_h1]:font-bold [&_h2]:mb-3 [&_h2]:text-xl [&_h2]:font-semibold [&_h3]:mb-2 [&_h3]:text-lg [&_h3]:font-semibold [&_img]:mx-auto [&_img]:my-4 [&_img]:max-h-[70vh] [&_img]:max-w-full [&_img]:rounded [&_p]:mb-3 [&_p]:text-justify"
        style={{
          color: textColor,
          fontFamily,
          fontSize,
          lineHeight,
        }}
        dangerouslySetInnerHTML={{ __html: chapterHtml }}
      />

      {/* Navegação rápida ao final do capítulo */}
      <div className="mt-10 flex items-center justify-between border-t border-current/10 pt-4 text-xs">
        <button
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
    </div>
  );
});

export default EpubBookReader;
