/** Extração automática de capas (1ª página de PDF via `pdfjs-dist` e capa interna de EPUB via `JSZip`). */

const MAX_COVER_DATA_URL_LEN = 2 * 1024 * 1024; // 2 MiB base64

export async function extractPdfCover(data: ArrayBuffer): Promise<string | null> {
  try {
    const pdfjsLib = await import('pdfjs-dist');
    pdfjsLib.GlobalWorkerOptions.workerSrc = new URL(
      'pdfjs-dist/build/pdf.worker.min.mjs',
      import.meta.url,
    ).toString();

    const loadingTask = pdfjsLib.getDocument({
      data: new Uint8Array(data),
      useSystemFonts: true,
      useWasm: false,
    });
    const doc = await loadingTask.promise;
    try {
      const page = await doc.getPage(1);
      const base = page.getViewport({ scale: 1 });
      const rawScale = Math.min(1.5, 360 / Math.max(1, base.width));
      const maxPixels = 4_000_000;
      const area = Math.max(1, base.width * rawScale * base.height * rawScale);
      const scale = area > maxPixels ? rawScale * Math.sqrt(maxPixels / area) : rawScale;
      const viewport = page.getViewport({ scale });
      const canvas = document.createElement('canvas');
      canvas.width = Math.max(1, Math.floor(viewport.width));
      canvas.height = Math.max(1, Math.floor(viewport.height));
      await page.render({ canvas, viewport }).promise;
      page.cleanup();
      const url = canvas.toDataURL('image/webp', 0.82);
      if (url.startsWith('data:image/webp;base64,') && url.length <= MAX_COVER_DATA_URL_LEN) {
        return url;
      }
      const png = canvas.toDataURL('image/png');
      return png.length <= MAX_COVER_DATA_URL_LEN ? png : null;
    } finally {
      await loadingTask.destroy().catch(() => {});
    }
  } catch {
    return null;
  }
}

function detectImageMime(bytes: Uint8Array): 'image/jpeg' | 'image/png' | 'image/webp' | null {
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
  return null;
}

function bytesToDataUrl(bytes: Uint8Array, mime: string): string {
  // Chunk seguro (8 KiB) para evitar overflow da pilha de argumentos no JavaScriptCore/WebKitGTK.
  let binary = '';
  const chunk = 0x2000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return `data:${mime};base64,${btoa(binary)}`;
}

async function normalizeCoverBytes(raw: Uint8Array): Promise<string | null> {
  if (raw.byteLength === 0 || raw.byteLength > 6 * 1024 * 1024) return null;
  const mime = detectImageMime(raw);
  if (!mime) return null;
  const direct = bytesToDataUrl(raw, mime);
  if (direct.length <= MAX_COVER_DATA_URL_LEN) return direct;

  // Redimensiona capas muito grandes para 360px de largura usando canvas local.
  try {
    const img = new Image();
    await new Promise<void>((resolve, reject) => {
      img.onload = () => resolve();
      img.onerror = () => reject(new Error('invalid cover image'));
      img.src = direct;
    });
    const maxW = 360;
    const scale = Math.min(1, maxW / Math.max(1, img.width));
    const canvas = document.createElement('canvas');
    canvas.width = Math.max(1, Math.round(img.width * scale));
    canvas.height = Math.max(1, Math.round(img.height * scale));
    const ctx = canvas.getContext('2d');
    if (!ctx) return null;
    ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
    const out = canvas.toDataURL('image/jpeg', 0.85);
    return out.length <= MAX_COVER_DATA_URL_LEN ? out : null;
  } catch {
    return null;
  }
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

function resolveRelativeZipPath(baseFilePath: string, href: string): string {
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
  baseParts.pop(); // remove nome do arquivo OPF
  for (const part of cleanHref.split('/')) {
    if (!part || part === '.') continue;
    if (part === '..') {
      baseParts.pop();
    } else {
      baseParts.push(part);
    }
  }
  return baseParts.join('/');
}

function findOpfCoverHref(opfText: string): string | null {
  const items: Array<Record<string, string>> = [];
  const itemRe = /<(?:\w+:)?item\b[^>]*>/gi;
  let m: RegExpExecArray | null;
  while ((m = itemRe.exec(opfText)) !== null) {
    items.push(parseXmlAttributes(m[0]));
  }

  // EPUB 3: <item properties="cover-image" href="..." />
  for (const attrs of items) {
    const props = (attrs.properties ?? '').split(/\s+/);
    if (props.includes('cover-image') && attrs.href) {
      return attrs.href;
    }
  }

  // EPUB 2: <meta name="cover" content="ID" /> -> <item id="ID" href="..." />
  const metaRe = /<(?:\w+:)?meta\b[^>]*>/gi;
  while ((m = metaRe.exec(opfText)) !== null) {
    const attrs = parseXmlAttributes(m[0]);
    if ((attrs.name ?? '').toLowerCase() === 'cover' && attrs.content) {
      const targetId = attrs.content.trim();
      const matchedItem = items.find((it) => it.id === targetId && it.href);
      if (matchedItem?.href) return matchedItem.href;
      // Alguns EPUBs colocam o próprio caminho/nome no content="..."
      if (/\.(?:jpe?g|png|webp)$/i.test(targetId)) return targetId;
    }
  }

  // Fallback dentro do próprio manifest: item com id "cover" ou "cover-image"
  const byId = items.find(
    (it) =>
      it.href &&
      /^(cover|cover-image|capa)$/i.test((it.id ?? '').trim()) &&
      /\.(?:jpe?g|png|webp)$/i.test(it.href),
  );
  return byId?.href ?? null;
}

const IMAGE_EXTS = ['.jpg', '.jpeg', '.png', '.webp'];

export async function extractEpubCover(data: ArrayBuffer): Promise<string | null> {
  try {
    const JSZipModule = await import('jszip');
    const JSZip =
      (JSZipModule as unknown as { default?: typeof JSZipModule }).default ?? JSZipModule;
    const zip = await JSZip.loadAsync(data);
    const allEntries = Object.entries(zip.files);
    if (allEntries.length > 10_000) return null;
    const entries = allEntries.filter(([, entry]) => !entry.dir);
    const byLower = new Map<string, (typeof entries)[number][1]>();
    for (const [name, entry] of entries) {
      byLower.set(name.toLowerCase(), entry);
    }

    const readNormalized = async (entry: (typeof entries)[number][1]): Promise<string | null> => {
      try {
        const hint = (entry as unknown as { _data?: { uncompressedSize?: number } })._data
          ?.uncompressedSize;
        if (typeof hint === 'number' && hint > 6 * 1024 * 1024) return null;
        const bytes = await entry.async('uint8array');
        return await normalizeCoverBytes(bytes);
      } catch {
        return null;
      }
    };

    const findEntry = (targetPath: string) => {
      const clean = targetPath.replace(/^\/+/, '');
      const direct = zip.files[clean] ?? byLower.get(clean.toLowerCase());
      if (direct && !direct.dir) return direct;
      const tail = clean.split('/').pop()?.toLowerCase();
      if (tail) {
        return entries.find(([name]) => name.toLowerCase().endsWith(`/${tail}`) || name.toLowerCase() === tail)?.[1];
      }
      return undefined;
    };

    // 1) Localiza o arquivo OPF via META-INF/container.xml (ou qualquer *.opf).
    let opfPath: string | null = null;
    const containerEntry = byLower.get('meta-inf/container.xml');
    if (containerEntry) {
      const containerXml = await containerEntry.async('string').catch(() => '');
      const fullPathMatch = containerXml.match(/full-path\s*=\s*(?:"([^"]+)"|'([^']+)')/i);
      const declared = fullPathMatch?.[1] ?? fullPathMatch?.[2];
      if (declared) opfPath = declared;
    }
    if (!opfPath) {
      opfPath = entries.find(([name]) => name.toLowerCase().endsWith('.opf'))?.[0] ?? null;
    }

    if (opfPath) {
      const opfEntry = findEntry(opfPath);
      if (opfEntry) {
        const opfText = await opfEntry.async('string').catch(() => '');
        const coverHref = findOpfCoverHref(opfText);
        if (coverHref) {
          const resolved = resolveRelativeZipPath(opfPath, coverHref);
          const coverEntry = findEntry(resolved) ?? findEntry(coverHref);
          if (coverEntry) {
            const url = await readNormalized(coverEntry);
            if (url) return url;
          }
        }
      }
    }

    // 2) Fallback heurístico: imagem com "cover" ou "capa" no nome do arquivo.
    const imageEntries = entries.filter(([name]) => {
      const lower = name.toLowerCase();
      return IMAGE_EXTS.some((ext) => lower.endsWith(ext));
    });
    const namedCovers = imageEntries
      .filter(([name]) => /cover|capa/i.test(name))
      .sort(([a], [b]) => {
        const score = (n: string) => {
          const base = (n.split('/').pop() ?? n).toLowerCase();
          if (/^_?cover_?\./.test(base) || /^_?capa_?\./.test(base)) return 0;
          return base.length;
        };
        return score(a) - score(b);
      });
    for (const [, entry] of namedCovers) {
      const url = await readNormalized(entry);
      if (url) return url;
    }

    // 3) Último recurso: maior imagem substancial (>= 15 KiB) que não seja logo/ícone.
    const fallbackCandidates = imageEntries.filter(([name]) => !/logo|icon|badge/i.test(name));
    let best: { size: number; bytes: Uint8Array } | null = null;
    for (const [, entry] of fallbackCandidates.slice(0, 12)) {
      const bytes = await entry.async('uint8array').catch(() => null);
      if (!bytes || bytes.byteLength < 15 * 1024 || bytes.byteLength > 6 * 1024 * 1024) continue;
      if (!detectImageMime(bytes)) continue;
      if (!best || bytes.byteLength > best.size) {
        best = { size: bytes.byteLength, bytes };
      }
    }
    if (best) {
      return await normalizeCoverBytes(best.bytes);
    }

    // 4) Fallback final: "print" estilizado da 1ª página/título do EPUB em <canvas>,
    // para que nenhum livro fique sem capa visual.
    const firstHtmlEntry = entries
      .filter(([name]) => /\.(xhtml|html|htm)$/i.test(name))
      .sort(([a], [b]) => a.localeCompare(b, 'pt-BR', { numeric: true }))[0]?.[1];
    let firstTitle = '';
    let firstSnippet = '';
    if (firstHtmlEntry) {
      const html = await firstHtmlEntry.async('string').catch(() => '');
      const text = html
        .replace(/<style[\s\S]*?<\/style>/gi, ' ')
        .replace(/<script[\s\S]*?<\/script>/gi, ' ')
        .replace(/<[^>]+>/g, ' ')
        .replace(/\s+/g, ' ')
        .trim();
      const titleMatch = html.match(/<h[1-3][^>]*>([\s\S]*?)<\/h[1-3]>/i);
      if (titleMatch?.[1]) {
        firstTitle = titleMatch[1].replace(/<[^>]+>/g, '').replace(/\s+/g, ' ').trim();
      }
      firstSnippet = text.slice(0, 220);
    }
    return renderTextPageCover(firstTitle || 'Livro', firstSnippet);
  } catch (err) {
    console.warn('[cerne] falha ao extrair capa de EPUB:', err);
    return null;
  }
}

function renderTextPageCover(title: string, snippet: string): string | null {
  try {
    const w = 360;
    const h = 540;
    const canvas = document.createElement('canvas');
    canvas.width = w;
    canvas.height = h;
    const ctx = canvas.getContext('2d');
    if (!ctx) return null;

    // Fundo estilo página de livro clássica (papel creme)
    ctx.fillStyle = '#f4ecd8';
    ctx.fillRect(0, 0, w, h);

    // Moldura sutil
    ctx.strokeStyle = '#c8b89a';
    ctx.lineWidth = 2;
    ctx.strokeRect(18, 18, w - 36, h - 36);

    // Faixa superior discreta
    ctx.fillStyle = '#7a654a';
    ctx.font = '600 13px sans-serif';
    ctx.textAlign = 'center';
    ctx.fillText('CERNE · EPUB', w / 2, 54);

    // Título quebrado em linhas
    ctx.fillStyle = '#2d2419';
    ctx.font = 'bold 26px Georgia, serif';
    const words = title.slice(0, 80).split(/\s+/);
    const lines: string[] = [];
    let current = '';
    for (const word of words) {
      const test = current ? `${current} ${word}` : word;
      if (ctx.measureText(test).width > w - 76 && current) {
        lines.push(current);
        current = word;
      } else {
        current = test;
      }
      if (lines.length >= 4) break;
    }
    if (current && lines.length < 4) lines.push(current);

    let y = 135;
    for (const line of lines) {
      ctx.fillText(line, w / 2, y);
      y += 34;
    }

    // Linha divisória
    ctx.strokeStyle = '#c8b89a';
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(96, y + 10);
    ctx.lineTo(w - 96, y + 10);
    ctx.stroke();

    // Prévia do texto da 1ª página
    if (snippet) {
      ctx.fillStyle = '#5c4d3a';
      ctx.font = '14px Georgia, serif';
      ctx.textAlign = 'left';
      const sWords = snippet.split(/\s+/);
      let sLine = '';
      let sy = y + 42;
      for (const word of sWords) {
        const test = sLine ? `${sLine} ${word}` : word;
        if (ctx.measureText(test).width > w - 72 && sLine) {
          ctx.fillText(sLine, 36, sy);
          sLine = word;
          sy += 22;
          if (sy > h - 46) break;
        } else {
          sLine = test;
        }
      }
      if (sLine && sy <= h - 46) ctx.fillText(sLine, 36, sy);
    }

    const out = canvas.toDataURL('image/jpeg', 0.84);
    return out.length <= MAX_COVER_DATA_URL_LEN ? out : null;
  } catch {
    return null;
  }
}
