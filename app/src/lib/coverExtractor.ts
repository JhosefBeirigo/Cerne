/** Extração automática de capas (1ª página de PDF via `pdfjs-dist` e capa interna de EPUB via `epubjs`). */

const MAX_COVER_DATA_URL_LEN = 2 * 1024 * 1024; // 2 MiB base64

export async function extractPdfCover(data: ArrayBuffer): Promise<string | null> {
  try {
    const pdfjsLib = await import('pdfjs-dist');
    pdfjsLib.GlobalWorkerOptions.workerSrc = new URL(
      'pdfjs-dist/build/pdf.worker.min.mjs',
      import.meta.url,
    ).toString();

    const loadingTask = pdfjsLib.getDocument({
      data: new Uint8Array(data.slice(0)),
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
  let binary = '';
  const chunk = 0x8000;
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

export async function extractEpubCover(data: ArrayBuffer): Promise<string | null> {
  try {
    const { default: ePub } = await import('epubjs');
    const book = ePub(data.slice(0));
    try {
      await book.ready;

      // 1) Tenta o caminho oficial da capa declarado no OPF (EPUB 2 e EPUB 3).
      const zip = (
        book.archive as unknown as {
          zip?: {
            files?: Record<string, { dir?: boolean; async?: (t: 'uint8array') => Promise<Uint8Array> }>;
          };
        }
      )?.zip;
      const zipFiles = zip?.files;

      const tryZipEntry = async (targetPath: string): Promise<string | null> => {
        if (!zipFiles) return null;
        const clean = targetPath.replace(/^\/+/, '');
        const entry =
          zipFiles[clean] ??
          Object.entries(zipFiles).find(
            ([k, v]) => !v.dir && k.toLowerCase().endsWith(clean.toLowerCase()),
          )?.[1];
        if (!entry || entry.dir || typeof entry.async !== 'function') return null;
        const bytes = await entry.async('uint8array');
        return normalizeCoverBytes(bytes);
      };

      const declaredCover = await book.loaded.cover.catch(() => null);
      if (declaredCover && typeof declaredCover === 'string') {
        const fromZip = await tryZipEntry(declaredCover);
        if (fromZip) return fromZip;
      }

      // 2) Fallback via book.coverUrl() (detecta MIME por magic bytes, sem depender de blob.type).
      const blobUrl = await book.coverUrl().catch(() => null);
      if (blobUrl && blobUrl.startsWith('blob:')) {
        try {
          const resp = await fetch(blobUrl);
          const buf = new Uint8Array(await resp.arrayBuffer());
          const normalized = await normalizeCoverBytes(buf);
          if (normalized) return normalized;
        } catch {
          // segue para fallback por nome de arquivo
        }
      }

      // 3) Fallback heurístico: procura imagem com "cover"/"capa" dentro do ZIP do EPUB.
      if (zipFiles) {
        const imageExts = ['.jpg', '.jpeg', '.png', '.webp'];
        const candidates = Object.entries(zipFiles)
          .filter(([k, v]) => {
            if (v.dir) return false;
            const lower = k.toLowerCase();
            return imageExts.some((ext) => lower.endsWith(ext));
          })
          .map(([k]) => k);
        const namedCover = candidates.find((k) => /cover|capa/i.test(k));
        if (namedCover) {
          const fromNamed = await tryZipEntry(namedCover);
          if (fromNamed) return fromNamed;
        }
      }

      return null;
    } finally {
      const urlCache = (book.archive as unknown as { urlCache?: Record<string, string> })?.urlCache;
      if (urlCache) {
        for (const u of Object.values(urlCache)) {
          if (typeof u === 'string' && u.startsWith('blob:')) URL.revokeObjectURL(u);
        }
      }
      book.destroy();
    }
  } catch {
    return null;
  }
}
