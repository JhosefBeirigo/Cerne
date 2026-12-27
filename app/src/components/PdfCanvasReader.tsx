import * as pdfjsLib from 'pdfjs-dist';
import { useEffect, useRef, useState } from 'react';
import type { ReaderTheme } from './ReaderView';

// Empacota o worker localmente no bundle Vite (100% offline, zero CDN externa).
pdfjsLib.GlobalWorkerOptions.workerSrc = new URL(
  'pdfjs-dist/build/pdf.worker.min.mjs',
  import.meta.url,
).toString();

const MAX_CANVAS_PIXELS = 16_000_000; // 16 MP teto anti-OOM em páginas pôster

export interface PdfCanvasReaderProps {
  data: ArrayBuffer;
  currentPage: number;
  maxWidth: number;
  theme: ReaderTheme;
  onLoadedPages: (numPages: number) => void;
}

export default function PdfCanvasReader({
  data,
  currentPage,
  maxWidth,
  theme,
  onLoadedPages,
}: PdfCanvasReaderProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const onLoadedPagesRef = useRef(onLoadedPages);
  onLoadedPagesRef.current = onLoadedPages;

  const [pdfDoc, setPdfDoc] = useState<pdfjsLib.PDFDocumentProxy | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [rendering, setRendering] = useState(true);

  // Carrega o documento PDF a partir dos bytes em memória.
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
      setPdfDoc(null);
      void loadingTask.destroy().catch(() => {});
    };
  }, [data]);

  // Renderiza a página atual no <canvas> com escala HiDPI e teto de área.
  useEffect(() => {
    if (!pdfDoc || !canvasRef.current) return;
    let cancelled = false;
    let renderTask: pdfjsLib.RenderTask | null = null;
    let loadedPage: pdfjsLib.PDFPageProxy | null = null;
    setRendering(true);

    const safePage = Math.max(1, Math.min(pdfDoc.numPages, currentPage));
    void pdfDoc
      .getPage(safePage)
      .then((page) => {
        if (cancelled || !canvasRef.current) {
          page.cleanup();
          return;
        }
        loadedPage = page;
        const baseViewport = page.getViewport({ scale: 1 });
        let targetScale = Math.max(0.5, Math.min(3.0, maxWidth / baseViewport.width));
        const dpr = Math.min(window.devicePixelRatio || 1, 2);
        const area = baseViewport.width * targetScale * dpr * (baseViewport.height * targetScale * dpr);
        if (area > MAX_CANVAS_PIXELS) {
          targetScale *= Math.sqrt(MAX_CANVAS_PIXELS / area);
        }
        const viewport = page.getViewport({ scale: targetScale * dpr });

        const canvas = canvasRef.current;
        canvas.width = Math.max(1, Math.floor(viewport.width));
        canvas.height = Math.max(1, Math.floor(viewport.height));
        canvas.style.width = `${Math.max(1, Math.floor(viewport.width / dpr))}px`;
        canvas.style.height = `${Math.max(1, Math.floor(viewport.height / dpr))}px`;

        renderTask = page.render({ canvas, viewport });
        return renderTask.promise.then(() => {
          if (!cancelled) setRendering(false);
        });
      })
      .catch((err: unknown) => {
        if (!cancelled && (err as { name?: string })?.name !== 'RenderingCancelledException') {
          setError('Falha ao renderizar esta página do PDF.');
          setRendering(false);
        }
      });

    return () => {
      cancelled = true;
      if (renderTask) {
        renderTask.cancel();
      }
      if (loadedPage) {
        loadedPage.cleanup();
      }
    };
  }, [pdfDoc, currentPage, maxWidth]);

  if (error) {
    return (
      <div className="rounded-xl border border-warn/30 bg-warn-soft p-6 text-center text-xs text-warn">
        {error}
      </div>
    );
  }

  const canvasFilter =
    theme === 'sepia'
      ? 'sepia(0.28) contrast(0.95)'
      : theme === 'dark' || theme === 'amoled'
        ? 'invert(0.88) hue-rotate(180deg)'
        : 'none';

  return (
    <div className="relative flex flex-col items-center">
      {rendering && (
        <div className="mb-3 text-[11px] opacity-60">Renderizando página {currentPage}...</div>
      )}
      <canvas
        ref={canvasRef}
        className="rounded-lg shadow-xl transition-opacity duration-150"
        style={{
          filter: canvasFilter,
          opacity: rendering ? 0.65 : 1,
        }}
      />
    </div>
  );
}
