import DOMPurify from 'dompurify';
import { ChevronLeft, ChevronRight, List } from 'lucide-react';
import { forwardRef, useCallback, useEffect, useImperativeHandle, useRef, useState } from 'react';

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

interface ZipEntry {
  dir?: boolean;
  _data?: { uncompressedSize?: number };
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
  approxBytes: number;
}

interface ZipIndex {
  files: Record<string, ZipEntry>;
  byLower: Map<string, ZipEntry>;
  /** Mapeia basename único para entrada; `null` indica colisão de nomes em pastas diferentes. */
  byTail: Map<string, ZipEntry | null>;
}

// 1.5 MiB bruto -> ~2.0 MiB em base64 (alinhado com MAX_DATA_URI_LEN)
const MAX_INLINE_IMAGE_BYTES = 1_500_000;
const MAX_TOTAL_IMAGE_BYTES_PER_CHAPTER = 8 * 1024 * 1024; // 8 MiB totais de imagem por capítulo
const MAX_TEXT_ENTRY_BYTES = 8 * 1024 * 1024; // 8 MiB anti ZIP bomb para XML/XHTML
const MAX_IMAGES_PER_CHAPTER = 24;
const MAX_DATA_URI_LEN = 2 * 1024 * 1024;
const MAX_CACHE_BYTES = 12 * 1024 * 1024; // 12 MiB (teto por bytes, não só por contagem)
const MAX_CACHE_ENTRIES = 24;
const MAX_ZIP_ENTRIES = 10_000; // proteção contra ZIP com excesso de entradas

async function readEntryStringBounded(entry: ZipEntry): Promise<string> {
  const hint = entry._data?.uncompressedSize;
  if (typeof hint === 'number' && hint > MAX_TEXT_ENTRY_BYTES) {
    throw new Error('entrada textual do EPUB excede o limite de segurança');
  }
  const text = (await entry.async('string')) as string;
  if (text.length > MAX_TEXT_ENTRY_BYTES) {
    throw new Error('entrada textual do EPUB excede o limite de segurança');
  }
  return text;
}

async function readEntryBytesBounded(entry: ZipEntry, maxBytes: number): Promise<Uint8Array | null> {
  const hint = entry._data?.uncompressedSize;
  if (typeof hint === 'number' && hint > maxBytes) {
    return null;
  }
  const bytes = (await entry.async('uint8array')) as Uint8Array;
  if (bytes.byteLength === 0 || bytes.byteLength > maxBytes) {
    return null;
  }
  return bytes;
}

function resolveRelativePath(baseFilePath: string, href: string): string {
  const normalizedBase = baseFilePath.replace(/\\/g, '/');
  const trimmed = href.trim().replace(/\\/g, '/');
  // Âncora pura dentro do mesmo arquivo.
  if (!trimmed || trimmed.startsWith('#')) {
    return normalizedBase;
  }
  let cleanHref = trimmed.split('#')[0].split('?')[0].trim();
  if (!cleanHref) return normalizedBase;
  try {
    cleanHref = decodeURIComponent(cleanHref);
  } catch {
    // mantém original se houver % inválido
  }
  if (cleanHref.startsWith('/')) {
    return cleanHref.replace(/^\/+/, '');
  }
  const baseParts = normalizedBase.split('/');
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
  if (
    bytes.length >= 6 &&
    bytes[0] === 0x47 &&
    bytes[1] === 0x49 &&
    bytes[2] === 0x46 &&
    bytes[3] === 0x38 &&
    (bytes[4] === 0x37 || bytes[4] === 0x39) &&
    bytes[5] === 0x61
  ) {
    return 'image/gif';
  }
  return null;
}

function bytesToBase64(bytes: Uint8Array): string {
  // Chunk conservador (8 KiB) para nunca estourar a pilha de argumentos no JavaScriptCore/WebKitGTK.
  let binary = '';
  const chunk = 0x2000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

function parseInitialChapter(initialCfi?: string | null): number | null {
  if (!initialCfi) return null;
  const m = /^chap:(\d+)$/.exec(initialCfi.trim());
  if (!m) return null;
  return Math.max(0, Number.parseInt(m[1], 10));
}

const GENERIC_PART_RE =
  /^(?:part|parte|section|sec|split|index[_\s-]*split|chapter|chap|cap|text|page|ch|c|p|file|xhtml|doc)[_\s-]*\d+$/i;

function humanChapterLabel(path: string, idx: number): string {
  const base = (path.split('/').pop() ?? path).replace(/\.(xhtml|html|htm|xml)$/i, '');
  const clean = base.replace(/[_-]+/g, ' ').trim();
  if (!clean || GENERIC_PART_RE.test(clean)) {
    return `Seção ${idx + 1}`;
  }
  return clean;
}

function isGenericChapterLabel(label: string): boolean {
  return /^(?:Seção\s+\d+|Capítulo\s+\d+|\d+\.\s*)/i.test(label.trim()) || GENERIC_PART_RE.test(label.trim());
}

function lookupEntry(idx: ZipIndex | null, targetPath: string): ZipEntry | null {
  if (!idx) return null;
  const clean = targetPath.replace(/\\/g, '/').replace(/^\/+/, '');
  const direct = idx.files[clean] ?? idx.byLower.get(clean.toLowerCase());
  if (direct && !direct.dir) return direct;
  const tail = clean.split('/').pop()?.toLowerCase();
  if (!tail) return null;
  const unique = idx.byTail.get(tail);
  return unique ?? null;
}

function parseXmlSafe(xmlText: string): Document | null {
  const parser = new DOMParser();
  const doc = parser.parseFromString(xmlText, 'application/xml');
  if (doc.getElementsByTagName('parsererror').length > 0) return null;
  return doc;
}

function parseChapterDocument(rawHtml: string): Document {
  const parser = new DOMParser();
  const xhtml = parser.parseFromString(rawHtml, 'application/xhtml+xml');
  if (xhtml.getElementsByTagName('parsererror').length === 0 && xhtml.documentElement) {
    return xhtml;
  }
  return parser.parseFromString(rawHtml, 'text/html');
}

function getElementsByLocalName(root: Document | Element, localName: string): Element[] {
  const target = localName.toLowerCase();
  const all = root.getElementsByTagName('*');
  const out: Element[] = [];
  for (let i = 0; i < all.length; i++) {
    const el = all[i];
    if ((el.localName ?? el.tagName).toLowerCase() === target) {
      out.push(el);
    }
  }
  return out;
}

function isSafeDataImageUri(src: string): boolean {
  return (
    src.length <= MAX_DATA_URI_LEN &&
    /^data:image\/(?:jpeg|png|webp|gif);base64,[A-Za-z0-9+/=\s]+$/i.test(src)
  );
}

function scrollToAnchorInScope(scope: ParentNode, rawId: string): boolean {
  if (!rawId) return false;
  let anchorId = rawId;
  try {
    anchorId = decodeURIComponent(rawId);
  } catch {
    // mantém rawId
  }
  const escaped =
    typeof CSS !== 'undefined' && typeof CSS.escape === 'function'
      ? CSS.escape(anchorId)
      : anchorId.replace(/"/g, '\\"');
  const el = scope.querySelector<HTMLElement>(
    `[id="${escaped}"], [name="${escaped}"], [id="user-content-${escaped}"], [name="user-content-${escaped}"]`,
  );
  if (!el) return false;
  el.scrollIntoView({ behavior: 'smooth', block: 'start' });
  return true;
}

/**
 * Leitor EPUB leve e seguro (`JSZip` + `DOMParser` XML + `DOMPurify`):
 * - Suporta modo **Rolagem contínua** (`scroll`) e modo **Páginas / Capítulos** (`paged`).
 * - Lê TOC real (`nav.xhtml` EPUB3 / `toc.ncx` EPUB2) e `spine` via XML DOM (ignora comentários e `linear="no"`).
 * - Pausa `IntersectionObserver` durante `loadingChapter` para eliminar corridas ao clicar no sumário.
 */
const EpubBookReader = forwardRef<EpubBookHandle, EpubBookReaderProps>(function EpubBookReader(
  {
    data,
    initialCfi,
    initialChapterIndex,
    layoutMode = 'scroll',
    bgColor,
    textColor,
    fontFamily,
    fontSize,
    lineHeight,
    maxWidth,
    onProgress,
    onToggleChrome,
    onScrollTop,
  },
  ref,
) {
  const zipRef = useRef<ZipIndex | null>(null);
  const initialCfiRef = useRef(initialCfi);
  initialCfiRef.current = initialCfi;
  const initialChapterIndexRef = useRef(initialChapterIndex);
  initialChapterIndexRef.current = initialChapterIndex;
  const pendingAnchorRef = useRef<string | null>(null);
  const onProgressRef = useRef(onProgress);
  onProgressRef.current = onProgress;
  const onScrollTopRef = useRef(onScrollTop);
  onScrollTopRef.current = onScrollTop;

  const renderTokenRef = useRef(0);
  const goTimerRef = useRef<number | null>(null);
  const loadingNextRef = useRef(false);
  const chapterCacheRef = useRef<Map<number, LoadedChapter>>(new Map());
  const cacheBytesRef = useRef(0);
  const renderedChaptersRef = useRef<LoadedChapter[]>([]);
  const sentinelRef = useRef<HTMLDivElement>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const pageViewportRef = useRef<HTMLDivElement>(null);
  const pagedArticleRef = useRef<HTMLElement>(null);
  const touchStartRef = useRef<{ x: number; y: number } | null>(null);
  const pendingLastPageRef = useRef(false);
  const activeChapterRef = useRef(0);
  const targetChapterRef = useRef(0);

  const [chapters, setChapters] = useState<EpubChapter[]>([]);
  const [bookLang, setBookLang] = useState<string>('pt-BR');
  const [chapterIndex, setChapterIndex] = useState(0);
  const [renderedChapters, setRenderedChapters] = useState<LoadedChapter[]>([]);
  const [tocOpen, setTocOpen] = useState(false);
  const [loading, setLoading] = useState(true);
  const [loadingChapter, setLoadingChapter] = useState(false);
  const [chapterError, setChapterError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [colSize, setColSize] = useState<{ width: number; height: number }>({ width: 0, height: 0 });
  const [subPage, setSubPage] = useState(0);
  const [totalSubPages, setTotalSubPages] = useState(1);
  const [skipTransition, setSkipTransition] = useState(true);
  const [pageReady, setPageReady] = useState(false);

  const PAGE_GAP = 32;

  renderedChaptersRef.current = renderedChapters;

  const cacheChapter = useCallback((loaded: LoadedChapter) => {
    const cache = chapterCacheRef.current;
    const prev = cache.get(loaded.chapter.index);
    if (prev) {
      cacheBytesRef.current = Math.max(0, cacheBytesRef.current - prev.approxBytes);
      cache.delete(loaded.chapter.index);
    }
    cache.set(loaded.chapter.index, loaded);
    cacheBytesRef.current += loaded.approxBytes;
    while (cache.size > MAX_CACHE_ENTRIES || (cache.size > 1 && cacheBytesRef.current > MAX_CACHE_BYTES)) {
      const oldestKey = cache.keys().next().value;
      if (oldestKey === undefined) break;
      const oldest = cache.get(oldestKey);
      if (oldest) cacheBytesRef.current = Math.max(0, cacheBytesRef.current - oldest.approxBytes);
      cache.delete(oldestKey);
    }
  }, []);

  const parseChapter = useCallback(
    async (chap: EpubChapter): Promise<LoadedChapter> => {
      const cached = chapterCacheRef.current.get(chap.index);
      if (cached) {
        // Refresh LRU position.
        chapterCacheRef.current.delete(chap.index);
        chapterCacheRef.current.set(chap.index, cached);
        return cached;
      }

      const entry = lookupEntry(zipRef.current, chap.path);
      if (!entry) {
        return {
          chapter: chap,
          title: chap.label,
          html: '<p>Não foi possível carregar este capítulo.</p>',
          approxBytes: 64,
        };
      }

      const rawHtml = await readEntryStringBounded(entry);
      const parsed = parseChapterDocument(rawHtml);
      const body =
        parsed.body ?? parsed.getElementsByTagName('body')[0] ?? parsed.documentElement;
      if (!body) {
        const empty: LoadedChapter = {
          chapter: chap,
          title: chap.label,
          html: '',
          approxBytes: 0,
        };
        cacheChapter(empty);
        return empty;
      }

      // Processa imagens com teto estrito de quantidade, MIME e tamanho individual/total.
      const imgs = Array.from(body.querySelectorAll('img'));
      let chapterImageBytes = 0;
      for (let i = 0; i < imgs.length; i++) {
        const img = imgs[i];
        if (i >= MAX_IMAGES_PER_CHAPTER || chapterImageBytes >= MAX_TOTAL_IMAGE_BYTES_PER_CHAPTER) {
          img.remove();
          continue;
        }
        const src = (img.getAttribute('src') ?? '').trim();
        if (!src) {
          img.remove();
          continue;
        }
        if (/^data:/i.test(src)) {
          if (!isSafeDataImageUri(src)) img.remove();
          continue;
        }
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
          const bytes = await readEntryBytesBounded(imgEntry, MAX_INLINE_IMAGE_BYTES);
          if (!bytes || chapterImageBytes + bytes.byteLength > MAX_TOTAL_IMAGE_BYTES_PER_CHAPTER) {
            img.remove();
            continue;
          }
          const mime = detectImageMime(bytes);
          if (!mime) {
            img.remove();
            continue;
          }
          chapterImageBytes += bytes.byteLength;
          img.setAttribute('src', `data:${mime};base64,${bytesToBase64(bytes)}`);
          img.removeAttribute('srcset');
        } catch {
          img.remove();
        }
      }

      const cleanHtml = DOMPurify.sanitize(body.innerHTML, {
        USE_PROFILES: { html: true },
        SANITIZE_NAMED_PROPS: true,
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
          'audio',
          'video',
          'source',
          'track',
          'picture',
        ],
        FORBID_ATTR: ['style', 'srcset', 'formaction', 'xlink:href'],
        ALLOW_UNKNOWN_PROTOCOLS: false,
      });

      // Se o rótulo veio de um nome genérico de arquivo (ex.: part0009), tenta extrair
      // o título real do primeiro cabeçalho (h1/h2/h3) do capítulo.
      let resolvedTitle = chap.label;
      if (isGenericChapterLabel(resolvedTitle)) {
        const heading = body.querySelector('h1, h2, h3');
        const headingText = heading?.textContent?.replace(/\s+/g, ' ').trim();
        if (headingText && headingText.length >= 2 && headingText.length <= 80) {
          resolvedTitle = headingText;
        }
      }

      const result: LoadedChapter = {
        chapter: chap,
        title: resolvedTitle,
        html: cleanHtml,
        approxBytes: cleanHtml.length * 2,
      };
      cacheChapter(result);
      return result;
    },
    [cacheChapter],
  );

  const reportProgress = useCallback((idx: number, total: number) => {
    const pct = Math.round(((idx + 1) / Math.max(1, total)) * 100);
    onProgressRef.current(pct, idx + 1, Math.max(1, total), `chap:${idx}`);
  }, []);

  // Carrega e indexa o ZIP exatamente UMA vez por `data`.
  useEffect(() => {
    let cancelled = false;
    renderTokenRef.current += 1;
    const myToken = renderTokenRef.current;
    loadingNextRef.current = false;
    chapterCacheRef.current.clear();
    cacheBytesRef.current = 0;
    if (goTimerRef.current !== null) {
      window.clearTimeout(goTimerRef.current);
      goTimerRef.current = null;
    }

    setLoading(true);
    setLoadingChapter(false);
    setError(null);
    setChapters([]);
    setRenderedChapters([]);
    setTocOpen(false);

    void (async () => {
      try {
        const JSZipModule = await import('jszip');
        const JSZip =
          (JSZipModule as unknown as { default?: typeof JSZipModule }).default ?? JSZipModule;
        const loaded = await JSZip.loadAsync(data);
        if (cancelled || renderTokenRef.current !== myToken) return;

        const files = loaded.files as unknown as Record<string, ZipEntry>;
        const fileKeys = Object.keys(files);
        if (fileKeys.length > MAX_ZIP_ENTRIES) {
          throw new Error('EPUB excede o limite máximo de entradas suportadas');
        }
        const byLower = new Map<string, ZipEntry>();
        const byTail = new Map<string, ZipEntry | null>();
        for (const k of fileKeys) {
          const v = files[k];
          if (v.dir) continue;
          const norm = k.replace(/\\/g, '/').toLowerCase();
          byLower.set(norm, v);
          const tail = norm.split('/').pop();
          if (tail) {
            byTail.set(tail, byTail.has(tail) ? null : v);
          }
        }
        const zipIndex: ZipIndex = { files, byLower, byTail };
        zipRef.current = zipIndex;

        // 1) Localiza OPF via XML DOM (ignora comentários e decodifica entidades).
        let opfPath: string | null = null;
        const containerEntry = byLower.get('meta-inf/container.xml');
        if (containerEntry) {
          const containerXml = await readEntryStringBounded(containerEntry);
          const containerDoc = parseXmlSafe(containerXml);
          if (containerDoc) {
            const rootfiles = getElementsByLocalName(containerDoc, 'rootfile');
            const rawPath = rootfiles[0]?.getAttribute('full-path')?.trim() ?? null;
            if (rawPath) {
              try {
                opfPath = decodeURIComponent(rawPath);
              } catch {
                opfPath = rawPath;
              }
            }
          }
        }
        if (!opfPath) {
          opfPath =
            Object.keys(files).find((k) => !files[k].dir && k.toLowerCase().endsWith('.opf')) ??
            null;
        }

        const chapList: EpubChapter[] = [];
        const tocLabels = new Map<string, string>();

        if (opfPath) {
          const opfEntry = lookupEntry(zipIndex, opfPath);
          if (opfEntry) {
            const opfText = await readEntryStringBounded(opfEntry);
            const opfDoc = parseXmlSafe(opfText);
            if (opfDoc) {
              const rawLang = getElementsByLocalName(opfDoc, 'language')[0]?.textContent?.trim();
              if (rawLang && /^[a-z]{2,3}(?:-[a-z0-9]{2,8})?$/i.test(rawLang)) {
                setBookLang(rawLang);
              }
              const manifest = new Map<string, { href: string; mediaType: string; props: string }>();
              let navPath: string | null = null;
              let ncxPath: string | null = null;

              for (const item of getElementsByLocalName(opfDoc, 'item')) {
                const id = item.getAttribute('id')?.trim();
                const href = item.getAttribute('href')?.trim();
                const mediaType = (item.getAttribute('media-type') ?? '').trim().toLowerCase();
                const props = (item.getAttribute('properties') ?? '').trim().toLowerCase();
                if (!id || !href) continue;
                const resolved = resolveRelativePath(opfPath, href);
                manifest.set(id, { href: resolved, mediaType, props });
                if (props.split(/\s+/).includes('nav')) navPath = resolved;
                if (mediaType === 'application/x-dtbncx+xml') ncxPath = resolved;
              }

              // Extrai títulos reais do sumário (EPUB3 nav.xhtml ou EPUB2 toc.ncx).
              if (navPath) {
                const navEntry = lookupEntry(zipIndex, navPath);
                if (navEntry) {
                  const navXml = await readEntryStringBounded(navEntry);
                  const navDoc = parseChapterDocument(navXml);
                  const tocNav = Array.from(navDoc.querySelectorAll('nav')).find((n) => {
                    const t =
                      n.getAttributeNS('http://www.idpf.org/2007/ops', 'type') ??
                      n.getAttribute('epub:type') ??
                      n.getAttribute('role') ??
                      '';
                    return /\btoc\b|doc-toc/i.test(t);
                  });
                  const links = tocNav
                    ? Array.from(tocNav.querySelectorAll('a[href]'))
                    : Array.from(navDoc.querySelectorAll('nav a[href]'));
                  for (const a of links) {
                    const href = a.getAttribute('href')?.trim();
                    const label = a.textContent?.replace(/\s+/g, ' ').trim();
                    if (!href || !label) continue;
                    const key = resolveRelativePath(navPath, href).toLowerCase();
                    if (!tocLabels.has(key)) tocLabels.set(key, label);
                  }
                }
              }
              if (tocLabels.size === 0 && ncxPath) {
                const ncxEntry = lookupEntry(zipIndex, ncxPath);
                if (ncxEntry) {
                  const ncxXml = await readEntryStringBounded(ncxEntry);
                  const ncxDoc = parseXmlSafe(ncxXml);
                  if (ncxDoc) {
                    for (const np of getElementsByLocalName(ncxDoc, 'navPoint')) {
                      const label = getElementsByLocalName(np, 'text')[0]
                        ?.textContent?.replace(/\s+/g, ' ')
                        .trim();
                      const src = getElementsByLocalName(np, 'content')[0]
                        ?.getAttribute('src')
                        ?.trim();
                      if (!label || !src) continue;
                      const key = resolveRelativePath(ncxPath, src).toLowerCase();
                      if (!tocLabels.has(key)) tocLabels.set(key, label);
                    }
                  }
                }
              }

              // Lê o spine respeitando linear="no" e media-type XHTML/HTML.
              for (const itemref of getElementsByLocalName(opfDoc, 'itemref')) {
                const linear = (itemref.getAttribute('linear') ?? 'yes').trim().toLowerCase();
                if (linear === 'no') continue;
                const idref = itemref.getAttribute('idref')?.trim();
                if (!idref) continue;
                const item = manifest.get(idref);
                if (!item) continue;
                const isHtml =
                  item.mediaType === 'application/xhtml+xml' ||
                  item.mediaType === 'text/html' ||
                  /\.(xhtml|html|htm)$/i.test(item.href);
                if (!isHtml) continue;
                const directToc = tocLabels.get(item.href.toLowerCase());
                const prevLabel = chapList.length > 0 ? chapList[chapList.length - 1].label : null;
                const fallbackLabel = humanChapterLabel(item.href, chapList.length);
                const label =
                  directToc ??
                  (isGenericChapterLabel(fallbackLabel) && prevLabel && !isGenericChapterLabel(prevLabel)
                    ? prevLabel
                    : fallbackLabel);
                chapList.push({
                  index: chapList.length,
                  path: item.href,
                  label,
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
            chapList.push({
              index: idx,
              path: p,
              label: tocLabels.get(p.toLowerCase()) ?? humanChapterLabel(p, idx),
            });
          });
        }

        if (chapList.length === 0) {
          if (!cancelled) {
            setError('Nenhum capítulo legível encontrado neste arquivo EPUB.');
            setLoading(false);
          }
          return;
        }

        const fallbackIdx =
          typeof initialChapterIndexRef.current === 'number' &&
          Number.isFinite(initialChapterIndexRef.current)
            ? Math.max(0, Math.floor(initialChapterIndexRef.current))
            : 0;
        const parsedFromCfi = parseInitialChapter(initialCfiRef.current);
        const startIdx = Math.min(chapList.length - 1, parsedFromCfi ?? fallbackIdx);
        const firstLoaded = await parseChapter(chapList[startIdx]);
        if (cancelled || renderTokenRef.current !== myToken) return;

        setChapters(chapList);
        setChapterIndex(startIdx);
        activeChapterRef.current = startIdx;
        targetChapterRef.current = startIdx;
        setRenderedChapters([firstLoaded]);
        // Atualiza UI com o total de capítulos sem disparar escrita redundante se já estava salvo.
        if (!initialCfiRef.current) {
          onProgressRef.current(
            Math.round(((startIdx + 1) / Math.max(1, chapList.length)) * 100),
            startIdx + 1,
            Math.max(1, chapList.length),
          );
        }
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
      if (goTimerRef.current !== null) {
        window.clearTimeout(goTimerRef.current);
        goTimerRef.current = null;
      }
      zipRef.current = null;
    };
  }, [data, parseChapter, reportProgress]);

  const goToChapter = useCallback(
    (idx: number) => {
      if (chapters.length === 0) return;
      const clamped = Math.max(0, Math.min(chapters.length - 1, idx));
      setTocOpen(false);
      setChapterError(null);

      // Short-circuit: se o capítulo clicado já é o único visível, cancela timers e respeita #âncora pendente.
      if (
        renderedChaptersRef.current.length === 1 &&
        renderedChaptersRef.current[0].chapter.index === clamped
      ) {
        if (goTimerRef.current !== null) {
          window.clearTimeout(goTimerRef.current);
          goTimerRef.current = null;
        }
        renderTokenRef.current += 1;
        loadingNextRef.current = false;
        setLoadingChapter(false);
        activeChapterRef.current = clamped;
        targetChapterRef.current = clamped;
        const pending = pendingAnchorRef.current;
        if (pending && rootRef.current) {
          pendingAnchorRef.current = null;
          scrollToAnchorInScope(rootRef.current, pending);
        } else {
          onScrollTopRef.current?.();
        }
        return;
      }

      if (goTimerRef.current !== null) {
        window.clearTimeout(goTimerRef.current);
        goTimerRef.current = null;
      }
      renderTokenRef.current += 1;
      const myToken = renderTokenRef.current;
      loadingNextRef.current = false;
      targetChapterRef.current = clamped;

      setLoadingChapter(true);

      goTimerRef.current = window.setTimeout(() => {
        goTimerRef.current = null;
        void parseChapter(chapters[clamped])
          .then((loaded) => {
            if (renderTokenRef.current !== myToken) return;
            setChapterIndex(clamped);
            activeChapterRef.current = clamped;
            setRenderedChapters([loaded]);
            setLoadingChapter(false);
            reportProgress(clamped, chapters.length);
            if (!pendingAnchorRef.current) {
              onScrollTopRef.current?.();
            }
          })
          .catch(() => {
            if (renderTokenRef.current === myToken) {
              setChapterError(`Não foi possível abrir o capítulo ${clamped + 1}.`);
              setLoadingChapter(false);
            }
          });
      }, 0);
    },
    [chapters, parseChapter, reportProgress],
  );

  // Modo rolagem contínua: carrega próximo capítulo sem sobrescrever o progresso do capítulo visível.
  const appendNextChapter = useCallback(() => {
    if (
      layoutMode !== 'scroll' ||
      loading ||
      loadingChapter ||
      loadingNextRef.current ||
      chapters.length === 0
    ) {
      return;
    }
    const currentList = renderedChaptersRef.current;
    const lastIdx = currentList[currentList.length - 1]?.chapter.index ?? chapterIndex;
    const nextIdx = lastIdx + 1;
    if (nextIdx >= chapters.length) return;

    loadingNextRef.current = true;
    const myToken = renderTokenRef.current;
    void parseChapter(chapters[nextIdx])
      .then((loaded) => {
        if (renderTokenRef.current !== myToken) return;
        setRenderedChapters((prev) => {
          if (prev.some((p) => p.chapter.index === nextIdx)) return prev;
          return [...prev, loaded];
        });
      })
      .catch(() => {
        if (renderTokenRef.current === myToken) {
          setChapterError(`Não foi possível carregar o capítulo ${nextIdx + 1}.`);
        }
      })
      .finally(() => {
        if (renderTokenRef.current === myToken) {
          loadingNextRef.current = false;
        }
      });
  }, [layoutMode, loading, loadingChapter, chapters, chapterIndex, parseChapter]);

  useEffect(() => {
    // Crítico: não observa o sentinel enquanto está carregando/trocando capítulo (evita cascata/race).
    if (layoutMode !== 'scroll' || loading || loadingChapter) return;
    const sentinel = sentinelRef.current;
    if (!sentinel || typeof IntersectionObserver === 'undefined') return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          appendNextChapter();
        }
      },
      { rootMargin: '240px' },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [layoutMode, loading, loadingChapter, renderedChapters.length, appendNextChapter]);

  // Ao alternar de rolagem -> páginas, mantém apenas o capítulo atual visível e rola para o topo.
  useEffect(() => {
    if (layoutMode === 'paged' && renderedChapters.length > 1) {
      const current =
        renderedChapters.find((r) => r.chapter.index === chapterIndex) ?? renderedChapters[0];
      if (current) {
        setRenderedChapters([current]);
        onScrollTopRef.current?.();
      }
    }
  }, [layoutMode, renderedChapters, chapterIndex]);

  // Carrega o capítulo anterior no modo scroll quando o usuário pulou direto para um capítulo > 0.
  const prependPrevChapter = useCallback(() => {
    if (
      layoutMode !== 'scroll' ||
      loading ||
      loadingChapter ||
      loadingNextRef.current ||
      chapters.length === 0
    ) {
      return;
    }
    const firstIdx = renderedChaptersRef.current[0]?.chapter.index ?? chapterIndex;
    const prevIdx = firstIdx - 1;
    if (prevIdx < 0) return;

    loadingNextRef.current = true;
    const myToken = renderTokenRef.current;
    void parseChapter(chapters[prevIdx])
      .then((loaded) => {
        if (renderTokenRef.current !== myToken) return;
        setRenderedChapters((prev) =>
          prev.some((p) => p.chapter.index === prevIdx) ? prev : [loaded, ...prev],
        );
      })
      .catch(() => {
        if (renderTokenRef.current === myToken) {
          setChapterError(`Não foi possível carregar o capítulo ${prevIdx + 1}.`);
        }
      })
      .finally(() => {
        if (renderTokenRef.current === myToken) {
          loadingNextRef.current = false;
        }
      });
  }, [layoutMode, loading, loadingChapter, chapters, chapterIndex, parseChapter]);

  // Rastreia qual capítulo está realmente visível no modo rolagem e atualiza título/progresso/CFI.
  useEffect(() => {
    if (layoutMode !== 'scroll' || loading || loadingChapter || chapters.length === 0) return;
    const root = rootRef.current;
    if (!root || typeof IntersectionObserver === 'undefined') return;
    const sections = Array.from(root.querySelectorAll<HTMLElement>('section[data-chap-idx]'));
    if (sections.length === 0) return;

    const observer = new IntersectionObserver(
      (entries) => {
        const visible = entries
          .filter((e) => e.isIntersecting)
          .sort((a, b) => a.boundingClientRect.top - b.boundingClientRect.top);
        const topEntry = visible[0];
        if (!topEntry) return;
        const raw = topEntry.target.getAttribute('data-chap-idx');
        if (raw === null) return;
        const idx = Number.parseInt(raw, 10);
        if (Number.isFinite(idx) && idx !== activeChapterRef.current) {
          activeChapterRef.current = idx;
          targetChapterRef.current = idx;
          setChapterIndex(idx);
          reportProgress(idx, chapters.length);
        }
      },
      // Faixa superior do viewport: funciona mesmo em capítulos muito maiores que a tela.
      { rootMargin: '-18% 0px -60% 0px', threshold: 0 },
    );
    for (const s of sections) observer.observe(s);
    return () => observer.disconnect();
  }, [layoutMode, loading, loadingChapter, renderedChapters.length, chapters.length, reportProgress]);

  // Fecha apenas o sumário (TOC) ao pressionar Escape, sem fechar o livro inteiro.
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

  // Mede o viewport exato do modo paginado (estilo KOReader/Kindle) com ResizeObserver.
  useEffect(() => {
    if (layoutMode !== 'paged' || loading) return;
    const el = pageViewportRef.current;
    if (!el) return;
    const measure = () => {
      const w = Math.floor(el.clientWidth);
      const h = Math.floor(el.clientHeight);
      if (w > 0 && h > 0) {
        setSkipTransition(true);
        setColSize((prev) => (prev.width === w && prev.height === h ? prev : { width: w, height: h }));
      }
    };
    measure();
    if (typeof ResizeObserver === 'undefined') {
      window.addEventListener('resize', measure);
      return () => window.removeEventListener('resize', measure);
    }
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [layoutMode, loading, loadingChapter]);

  // Recalcula o total exato de páginas (colunas) do capítulo atual sempre que texto, fonte ou tela mudam.
  useEffect(() => {
    if (layoutMode !== 'paged' || loading || loadingChapter || colSize.width <= 0 || colSize.height <= 0) {
      return;
    }
    setPageReady(false);
    const raf = window.requestAnimationFrame(() => {
      const article = pagedArticleRef.current;
      if (!article) return;
      const stride = colSize.width + PAGE_GAP;
      const pages = Math.max(1, Math.round((article.scrollWidth + PAGE_GAP) / stride));
      setTotalSubPages(pages);
      setSkipTransition(true);
      if (pendingLastPageRef.current) {
        pendingLastPageRef.current = false;
        setSubPage(Math.max(0, pages - 1));
      } else {
        setSubPage((prev) => Math.min(prev, Math.max(0, pages - 1)));
      }
      window.requestAnimationFrame(() => {
        setPageReady(true);
      });
    });
    return () => window.cancelAnimationFrame(raf);
  }, [layoutMode, loading, loadingChapter, renderedChapters, colSize.width, colSize.height, fontSize, lineHeight, fontFamily]);

  // Reseta subpágina ao trocar de capítulo no modo paginado (sem animar da página errada).
  useEffect(() => {
    if (layoutMode !== 'paged') return;
    setSkipTransition(true);
    setPageReady(false);
    if (!pendingLastPageRef.current) {
      setSubPage(0);
    }
  }, [layoutMode, chapterIndex]);

  const flipSubPage = useCallback(
    (delta: number) => {
      if (layoutMode !== 'paged') {
        goToChapter(targetChapterRef.current + delta);
        return;
      }
      if (delta > 0) {
        if (subPage < totalSubPages - 1) {
          setSkipTransition(false);
          setSubPage((p) => Math.min(totalSubPages - 1, p + 1));
        } else if (targetChapterRef.current < chapters.length - 1) {
          pendingLastPageRef.current = false;
          setSkipTransition(true);
          setPageReady(false);
          goToChapter(targetChapterRef.current + 1);
        }
      } else if (delta < 0) {
        if (subPage > 0) {
          setSkipTransition(false);
          setSubPage((p) => Math.max(0, p - 1));
        } else if (targetChapterRef.current > 0) {
          pendingLastPageRef.current = true;
          setSkipTransition(true);
          setPageReady(false);
          goToChapter(targetChapterRef.current - 1);
        }
      }
    },
    [layoutMode, subPage, totalSubPages, chapters.length, goToChapter],
  );

  useImperativeHandle(
    ref,
    () => ({
      prev: () => flipSubPage(-1),
      next: () => flipSubPage(1),
      goToChapter: (index: number) => {
        pendingLastPageRef.current = false;
        goToChapter(index);
      },
      goToPercent: (percent: number) => {
        if (chapters.length === 0) return;
        pendingLastPageRef.current = false;
        const target = Math.round(
          (Math.min(100, Math.max(0, percent)) / 100) * (chapters.length - 1),
        );
        goToChapter(target);
      },
    }),
    [chapters.length, goToChapter, flipSubPage],
  );

  // Intercepta cliques em `<a href>` (internos trocam de capítulo; externos são bloqueados com segurança).
  const handleArticleClick = useCallback(
    (e: React.MouseEvent<HTMLElement>, sourcePath: string) => {
      e.stopPropagation();
      const target = e.target as HTMLElement | null;
      const anchor = target?.closest?.('a');
      if (anchor) {
        const href = (anchor.getAttribute('href') ?? '').trim();
        e.preventDefault();
        if (!href) return;
        if (href.startsWith('#')) {
          scrollToAnchorInScope(e.currentTarget, href.slice(1));
          return;
        }
        if (/^(https?|mailto|tel|javascript|vbscript|file):/i.test(href)) return;
        const hashPos = href.indexOf('#');
        const fragment = hashPos >= 0 ? href.slice(hashPos + 1) : '';
        const resolved = resolveRelativePath(sourcePath, href).toLowerCase();
        const found = chapters.find((c) => c.path.toLowerCase() === resolved);
        if (found) {
          pendingAnchorRef.current = fragment || null;
          goToChapter(found.index);
        }
        return;
      }
      // Não alterna modo foco se o usuário estava selecionando texto.
      if (window.getSelection()?.toString()) return;
      onToggleChrome();
    },
    [chapters, goToChapter, onToggleChrome],
  );

  // Aplica rolagem para #âncora pendente após transição cross-chapter (declarado ANTES de returns condicionais!).
  useEffect(() => {
    if (loading || loadingChapter || !pendingAnchorRef.current || !rootRef.current) return;
    const anchor = pendingAnchorRef.current;
    pendingAnchorRef.current = null;
    window.requestAnimationFrame(() => {
      if (rootRef.current) scrollToAnchorInScope(rootRef.current, anchor);
    });
  }, [loading, loadingChapter, renderedChapters]);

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

  const firstLoadedIndex = renderedChapters[0]?.chapter.index ?? chapterIndex;
  const hasPrev = firstLoadedIndex > 0;
  const lastLoadedIndex =
    renderedChapters[renderedChapters.length - 1]?.chapter.index ?? chapterIndex;
  const hasMore = lastLoadedIndex < chapters.length - 1;
  const currentLoaded = renderedChapters.find((r) => r.chapter.index === chapterIndex);
  const rawTocTitle = chapters[chapterIndex]?.label ?? '';
  const activeTitle =
    (currentLoaded?.title && !isGenericChapterLabel(currentLoaded.title)
      ? currentLoaded.title
      : rawTocTitle || currentLoaded?.title) ?? `Capítulo ${chapterIndex + 1}`;

  return (
    <div
      ref={rootRef}
      className={`mx-auto w-full ${layoutMode === 'paged' ? 'flex min-h-0 flex-1 flex-col overflow-hidden' : ''}`}
      style={{ maxWidth }}
    >
      {/* Barra compacta do capítulo + sumário */}
      <div
        className={`flex shrink-0 items-center justify-between gap-2 border-b border-current/10 pb-2 text-xs opacity-85 ${
          layoutMode === 'paged' ? 'mb-2' : 'mb-6'
        }`}
      >
        <button
          type="button"
          aria-expanded={tocOpen}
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
              aria-current={c.index === chapterIndex ? 'true' : undefined}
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

      {chapterError && (
        <div className="mb-4 rounded-lg border border-warn/30 bg-warn-soft px-3 py-2 text-center text-xs text-warn">
          {chapterError}
        </div>
      )}

      {layoutMode === 'scroll' && !loadingChapter && hasPrev && (
        <div className="mb-6 text-center text-xs">
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              prependPrevChapter();
            }}
            className="rounded-lg border border-current/20 px-4 py-1.5 opacity-75 transition hover:bg-current/10 hover:opacity-100"
          >
            Carregar capítulo anterior ({firstLoadedIndex}/{chapters.length})
          </button>
        </div>
      )}

      {loadingChapter ? (
        <div className="py-16 text-center text-xs opacity-60">Carregando capítulo...</div>
      ) : layoutMode === 'paged' ? (
        (() => {
          const item = renderedChapters[renderedChapters.length - 1];
          const stride = colSize.width + PAGE_GAP;
          return (
            <div
              ref={pageViewportRef}
              className="relative min-h-0 flex-1 select-none overflow-hidden"
              onTouchStart={(e) => {
                const t = e.touches[0];
                if (t) touchStartRef.current = { x: t.clientX, y: t.clientY };
              }}
              onTouchEnd={(e) => {
                const start = touchStartRef.current;
                touchStartRef.current = null;
                const t = e.changedTouches[0];
                if (!start || !t) return;
                const dx = t.clientX - start.x;
                const dy = t.clientY - start.y;
                if (Math.abs(dx) > 42 && Math.abs(dx) > Math.abs(dy) * 1.4) {
                  e.stopPropagation();
                  flipSubPage(dx < 0 ? 1 : -1);
                }
              }}
              onClick={(e) => {
                e.stopPropagation();
                const target = e.target as HTMLElement | null;
                const anchor = target?.closest?.('a');
                if (anchor && item) {
                  handleArticleClick(e, item.chapter.path);
                  return;
                }
                if (window.getSelection()?.toString()) return;
                const rect = e.currentTarget.getBoundingClientRect();
                const relX = (e.clientX - rect.left) / Math.max(1, rect.width);
                if (relX < 0.28) {
                  flipSubPage(-1);
                } else if (relX > 0.72) {
                  flipSubPage(1);
                } else {
                  onToggleChrome();
                }
              }}
            >
              {item && colSize.width > 0 && colSize.height > 0 && (
                <article
                  ref={pagedArticleRef}
                  lang={bookLang}
                  className="cerne-epub-body select-text break-words"
                  style={{
                    color: textColor,
                    fontFamily,
                    fontSize,
                    lineHeight,
                    width: colSize.width,
                    height: colSize.height,
                    columnWidth: `${colSize.width}px`,
                    columnGap: `${PAGE_GAP}px`,
                    columnFill: 'auto',
                    boxSizing: 'border-box',
                    overflow: 'visible',
                    opacity: pageReady ? 1 : 0,
                    transform: `translateX(-${subPage * stride}px)`,
                    transition: skipTransition
                      ? 'none'
                      : 'transform 220ms cubic-bezier(0.22, 1, 0.36, 1)',
                    willChange: 'transform',
                  }}
                  dangerouslySetInnerHTML={{ __html: item.html }}
                />
              )}
            </div>
          );
        })()
      ) : (
        <div className="space-y-12">
          {renderedChapters.map((item, pos) => (
            <section
              key={item.chapter.index}
              data-chap-idx={item.chapter.index}
              className="cerne-slide-up"
            >
              {pos > 0 && (
                <div className="mb-6 flex items-center gap-3 text-[11px] uppercase tracking-wider opacity-45">
                  <div className="h-px flex-1 bg-current/20" />
                  <span className="truncate">{item.title}</span>
                  <div className="h-px flex-1 bg-current/20" />
                </div>
              )}
              <article
                lang={bookLang}
                onClick={(e) => handleArticleClick(e, item.chapter.path)}
                className="cerne-epub-body select-text break-words"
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

      {!loadingChapter &&
        (layoutMode === 'scroll' ? (
          <div className="mt-10 text-center text-xs">
            {hasMore ? (
              <>
                <div ref={sentinelRef} className="h-4 w-full" />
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
              </>
            ) : (
              <div className="py-4 opacity-45">Fim do livro</div>
            )}
          </div>
        ) : (
          <div className="mt-2 flex shrink-0 items-center justify-between border-t border-current/10 pt-2 text-[11px]">
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                flipSubPage(-1);
              }}
              disabled={chapterIndex <= 0 && subPage <= 0}
              className="flex items-center gap-1 rounded-lg border border-current/20 px-2.5 py-1 transition hover:bg-current/10 disabled:opacity-30"
            >
              <ChevronLeft className="h-3.5 w-3.5" />
              Anterior
            </button>
            <span className="tabular-nums opacity-70">
              pág. {subPage + 1}/{totalSubPages}
            </span>
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                flipSubPage(1);
              }}
              disabled={chapterIndex >= chapters.length - 1 && subPage >= totalSubPages - 1}
              className="flex items-center gap-1 rounded-lg border border-current/20 px-2.5 py-1 transition hover:bg-current/10 disabled:opacity-30"
            >
              Próxima
              <ChevronRight className="h-3.5 w-3.5" />
            </button>
          </div>
        ))}
    </div>
  );
});

export default EpubBookReader;
