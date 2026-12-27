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

export async function extractEpubCover(data: ArrayBuffer): Promise<string | null> {
  try {
    const { default: ePub } = await import('epubjs');
    const book = ePub(data.slice(0));
    try {
      const blobUrl = await book.coverUrl();
      if (!blobUrl || !blobUrl.startsWith('blob:')) return null;
      const resp = await fetch(blobUrl);
      const blob = await resp.blob();
      if (!['image/png', 'image/jpeg', 'image/webp'].includes(blob.type)) return null;
      if (blob.size > 3 * 1024 * 1024) return null;
      const dataUrl = await new Promise<string | null>((resolve) => {
        const reader = new FileReader();
        reader.onload = () =>
          resolve(typeof reader.result === 'string' ? reader.result : null);
        reader.onerror = () => resolve(null);
        reader.readAsDataURL(blob);
      });
      return dataUrl && dataUrl.length <= MAX_COVER_DATA_URL_LEN ? dataUrl : null;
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
