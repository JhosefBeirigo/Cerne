import {
  ArrowLeft,
  Bookmark,
  BookOpen,
  ChevronLeft,
  ChevronRight,
  Edit3,
  ExternalLink,
  Eye,
  Keyboard,
  List,
  Lock,
  RotateCw,
  ScrollText,
  Search,
  Settings2,
  X,
} from 'lucide-react';
import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { LibraryDocument } from '../lib/cerneApi';
import { invokeCommand, isTauriRuntime } from '../lib/tauriBridge';
import { READER_FONTS, getReaderFontCss, normalizeReaderFontId } from '../lib/readerFonts';
import type { EpubBookHandle } from './EpubBookReader';
import { WordLookupPopover } from './WordLookupPopover';

const PdfCanvasReader = lazy(() => import('./PdfCanvasReader'));
const EpubBookReader = lazy(() => import('./EpubBookReader'));
const MarkdownNoteReader = lazy(() => import('./MarkdownNoteReader'));
const SpreadsheetPreviewReader = lazy(() => import('./SpreadsheetPreviewReader'));

export type ReaderTheme = 'paper' | 'sepia' | 'dark' | 'amoled';

interface ReaderPrefs {
  theme: ReaderTheme;
  fontFamily: string;
  fontSize: number;
  maxWidth: number;
  lineHeight: number;
  marginX: number;
  layoutMode: 'paged' | 'scroll';
  epubColumns?: 'auto' | 1 | 2;
}

const DEFAULT_PREFS: ReaderPrefs = {
  theme: 'sepia',
  fontFamily: 'noto-serif',
  fontSize: 18,
  maxWidth: 700,
  lineHeight: 1.75,
  marginX: 32,
  layoutMode: 'paged',
};

const READER_THEME_STYLES: Record<
  ReaderTheme,
  { bg: string; panel: string; text: string; muted: string; border: string; label: string; swatch: string }
> = {
  paper: {
    bg: '#faf8f3',
    panel: '#f1ede4',
    text: '#1f1c18',
    muted: '#6e655a',
    border: '#ded7c9',
    label: 'Papel',
    swatch: '#faf8f3',
  },
  sepia: {
    bg: '#f4ecd8',
    panel: '#eadec2',
    text: '#3b2f21',
    muted: '#7a654a',
    border: '#d6c6a4',
    label: 'Sépia',
    swatch: '#f4ecd8',
  },
  dark: {
    bg: '#1c1b18',
    panel: '#252320',
    text: '#e8e2d8',
    muted: '#9b9284',
    border: '#36332e',
    label: 'Escuro',
    swatch: '#1c1b18',
  },
  amoled: {
    bg: '#000000',
    panel: '#0e0e0e',
    text: '#dcdcdc',
    muted: '#808080',
    border: '#262626',
    label: 'AMOLED',
    swatch: '#000000',
  },
};

function parsePrefs(raw: string | null): ReaderPrefs {
  try {
    if (raw) {
      const parsed = JSON.parse(raw) as Record<string, unknown>;
      if (parsed && typeof parsed === 'object') {
        const theme =
          typeof parsed.theme === 'string' && parsed.theme in READER_THEME_STYLES
            ? (parsed.theme as ReaderTheme)
            : DEFAULT_PREFS.theme;
        const fontFamily = normalizeReaderFontId(parsed.fontFamily);
        const clamp = (v: unknown, min: number, max: number, fallback: number) =>
          typeof v === 'number' && Number.isFinite(v) ? Math.min(max, Math.max(min, v)) : fallback;
        return {
          theme,
          fontFamily,
          fontSize: clamp(parsed.fontSize, 12, 40, DEFAULT_PREFS.fontSize),
          maxWidth: clamp(parsed.maxWidth, 520, 960, DEFAULT_PREFS.maxWidth),
          lineHeight: clamp(parsed.lineHeight, 1.4, 2.1, DEFAULT_PREFS.lineHeight),
          marginX: clamp(parsed.marginX, 16, 80, DEFAULT_PREFS.marginX),
          layoutMode: parsed.layoutMode === 'scroll' ? 'scroll' : 'paged',
          epubColumns:
            parsed.epubColumns === 1 || parsed.epubColumns === 2 ? parsed.epubColumns : 'auto',
        };
      }
    }
  } catch {
    // ignore
  }
  return DEFAULT_PREFS;
}

function loadPrefs(): ReaderPrefs {
  if (isTauriRuntime()) return DEFAULT_PREFS;
  try {
    return parsePrefs(localStorage.getItem('cerne-reader-prefs'));
  } catch {
    return DEFAULT_PREFS;
  }
}

function buildSamplePages(doc: LibraryDocument): string[] {
  if (doc.format === 'MD' || doc.format === 'TXT') {
    return [doc.excerpt];
  }
  return [
    `${doc.excerpt}\n\nEste é o modo de leitura nativa do Cerne. Quando conectado ao streaming do Tauri v2, os capítulos do EPUB (sanitizados por allowlist) e as páginas do PDF serão carregados sob demanda — inclusive diretamente do contêiner cifrado do Cofre E2EE usando leitura aleatória (ContainerReader).`,
    `Capítulo seguinte — Continuidade entre dispositivos.\n\nSua posição de leitura (página atual, percentual e referência CFI/página) é sincronizada de forma offline-first entre Linux e Android usando merge LWW (last-write-wins) por relógio lógico híbrido (ReadingV1 em crates/sync-engine).`,
    `Modo foco e conforto visual.\n\nClique no centro da página para ocultar todas as barras e ler sem distrações. Use o ícone de ajustes no canto superior direito para alternar entre Papel, Sépia, Escuro e AMOLED, fonte serifada ou sans-serif, tamanho do texto, largura da coluna e entrelinha.`,
  ];
}

interface ReaderViewProps {
  document: LibraryDocument;
  previewBuffer?: ArrayBuffer | null;
  onClose: () => void;
  onUpdateProgress: (
    id: string,
    percent: number,
    page: number,
    totalPages: number,
    cfi?: string,
  ) => void;
  onUpdateContent: (id: string, content: string) => void;
  onLibraryChanged?: () => void;
}

export function ReaderView({
  document,
  previewBuffer,
  onClose,
  onUpdateProgress,
  onUpdateContent,
  onLibraryChanged,
}: ReaderViewProps) {
  const isEditable = document.format === 'MD' || document.format === 'TXT';
  const isBinaryBook = document.format === 'PDF' || document.format === 'EPUB';
  const [prefs, setPrefs] = useState<ReaderPrefs>(loadPrefs);
  const [prefsHydrated, setPrefsHydrated] = useState<boolean>(() => !isTauriRuntime());
  const [chromeVisible, setChromeVisible] = useState(() => document.format !== 'EPUB');
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [bookmarksOpen, setBookmarksOpen] = useState(false);
  const [lookupText, setLookupText] = useState<string | null>(null);
  const lookupTextRef = useRef<string | null>(null);
  lookupTextRef.current = lookupText;
  const liveSelectionRef = useRef<string>('');
  const [readerToast, setReaderToast] = useState<string | null>(null);
  const showReaderToast = useCallback((msg: string) => {
    setReaderToast(msg);
    window.setTimeout(() => {
      setReaderToast((cur) => (cur === msg ? null : cur));
    }, 3200);
  }, []);

  useEffect(() => {
    const onWordLookup = (e: Event) => {
      const detail = (e as CustomEvent<string>).detail;
      if (typeof detail === 'string' && detail.trim()) {
        const clean = detail.trim();
        liveSelectionRef.current = clean;
        setLookupText(clean);
      }
    };
    const onSelectionUpdate = (e: Event) => {
      const detail = (e as CustomEvent<string>).detail;
      if (typeof detail === 'string' && detail.trim()) {
        const clean = detail.trim();
        liveSelectionRef.current = clean;
        // Abre/atualiza o popover sempre que há seleção real (inclusive quando Android dispara pointercancel antes de 500ms).
        if (lookupTextRef.current !== null || clean.length >= 2) {
          setLookupText(clean);
        }
      }
    };
    window.addEventListener('cerne-word-lookup', onWordLookup);
    window.addEventListener('cerne-selection-update', onSelectionUpdate);

    // Sincroniza seleção de texto fora do iframe (PDF, MD, TXT, DOCX, etc.)
    let selTimer: number | null = null;
    const onDocSelectionChange = () => {
      if (selTimer !== null) window.clearTimeout(selTimer);
      selTimer = window.setTimeout(() => {
        const activeEl = window.document.activeElement as HTMLElement | null;
        if (
          activeEl &&
          (activeEl.tagName === 'INPUT' ||
            activeEl.tagName === 'TEXTAREA' ||
            activeEl.isContentEditable ||
            activeEl.closest('[data-cerne-popover="true"]'))
        ) {
          selTimer = null;
          return;
        }
        const sel = window.getSelection?.()?.toString().trim() ?? '';
        if (sel) {
          liveSelectionRef.current = sel;
          if (lookupTextRef.current !== null || sel.length >= 2) {
            setLookupText(sel);
          }
        }
        selTimer = null;
      }, 120);
    };
    window.document.addEventListener('selectionchange', onDocSelectionChange);

    // Clique longo (500ms) fora do iframe EPUB (PDF com camada de texto, MD, TXT, DOCX, etc.)
    let lpTimer: number | null = null;
    let lpStart: { x: number; y: number } | null = null;
    const clearLp = () => {
      if (lpTimer !== null) {
        window.clearTimeout(lpTimer);
        lpTimer = null;
      }
      lpStart = null;
    };
    const extractWord = (x: number, y: number): string => {
      const sel = window.getSelection?.()?.toString().trim() ?? '';
      if (sel) return sel;
      const docAny = window.document as unknown as {
        caretRangeFromPoint?: (cx: number, cy: number) => Range | null;
        caretPositionFromPoint?: (
          cx: number,
          cy: number,
        ) => { offsetNode: Node; offset: number } | null;
      };
      let node: Node | null = null;
      let offset = 0;
      if (typeof docAny.caretRangeFromPoint === 'function') {
        const r = docAny.caretRangeFromPoint(x, y);
        if (r) {
          node = r.startContainer;
          offset = r.startOffset;
        }
      } else if (typeof docAny.caretPositionFromPoint === 'function') {
        const p = docAny.caretPositionFromPoint(x, y);
        if (p) {
          node = p.offsetNode;
          offset = p.offset;
        }
      }
      if (!node || node.nodeType !== Node.TEXT_NODE) return '';
      const txt = node.textContent ?? '';
      let start = offset;
      let end = offset;
      while (start > 0 && /[\p{L}\p{N}'’-]/u.test(txt[start - 1])) start--;
      while (end < txt.length && /[\p{L}\p{N}'’-]/u.test(txt[end])) end++;
      return txt.slice(start, end).trim();
    };
    const onPointerDown = (pe: PointerEvent) => {
      const target = pe.target as HTMLElement | null;
      if (target?.closest('button, input, textarea, select, header, footer, [data-cerne-popover="true"]')) return;
      if (pe.pointerType === 'mouse' && pe.button !== 0) return;
      clearLp();
      lpStart = { x: pe.clientX, y: pe.clientY };
      const sx = pe.clientX;
      const sy = pe.clientY;
      lpTimer = window.setTimeout(() => {
        const w = extractWord(sx, sy);
        if (w) setLookupText(w);
        lpTimer = null;
      }, 500);
    };
    const onPointerMove = (pe: PointerEvent) => {
      if (!lpStart) return;
      if (Math.hypot(pe.clientX - lpStart.x, pe.clientY - lpStart.y) > 10) clearLp();
    };
    window.addEventListener('pointerdown', onPointerDown, { passive: true });
    window.addEventListener('pointermove', onPointerMove, { passive: true });
    window.addEventListener('pointerup', clearLp, { passive: true });
    window.addEventListener('pointercancel', clearLp, { passive: true });

    return () => {
      clearLp();
      if (selTimer !== null) window.clearTimeout(selTimer);
      window.document.removeEventListener('selectionchange', onDocSelectionChange);
      window.removeEventListener('cerne-word-lookup', onWordLookup);
      window.removeEventListener('cerne-selection-update', onSelectionUpdate);
      window.removeEventListener('pointerdown', onPointerDown);
      window.removeEventListener('pointermove', onPointerMove);
      window.removeEventListener('pointerup', clearLp);
      window.removeEventListener('pointercancel', clearLp);
    };
  }, []);

  const handleSaveQuote = useCallback(
    async (quote: string, comment?: string) => {
      if (!isTauriRuntime()) {
        showReaderToast('Salvar citações disponível no app instalado.');
        return;
      }
      if (document.zone !== 'public') {
        showReaderToast('Citações diretas estão disponíveis para livros da Zona Pública.');
        return;
      }
      const iframeSel = epubRef.current?.getSelectionText?.() ?? '';
      const domSel = window.getSelection?.()?.toString().trim() ?? '';
      const effectiveQuote = (iframeSel || domSel || liveSelectionRef.current || quote).trim();
      if (!effectiveQuote) {
        showReaderToast('Selecione um trecho antes de salvar.');
        return;
      }
      try {
        const res = await invokeCommand<{
          note_id: string;
          note_title: string;
          created: boolean;
        }>('save_book_quote', {
          bookTitle: document.title,
          quote: effectiveQuote,
          author: document.author ?? null,
          page: currentPageRef.current > 0 ? currentPageRef.current : null,
          comment: comment?.trim() || null,
        });
        showReaderToast(
          res.created
            ? `Citação salva em nova nota: "${res.note_title}"`
            : `Citação adicionada em "${res.note_title}"`,
        );
        onLibraryChanged?.();
        liveSelectionRef.current = '';
        setLookupText(null);
      } catch (err) {
        showReaderToast(typeof err === 'string' ? err : 'Falha ao salvar citação.');
      }
    },
    [document.zone, document.title, document.author, showReaderToast, onLibraryChanged],
  );

  const totalPagesForExternalRef = useRef(0);
  const handleOpenExternal = useCallback(() => {
    if (!isTauriRuntime() || document.zone !== 'public') return;
    const tp = totalPagesForExternalRef.current > 0
      ? totalPagesForExternalRef.current
      : (document.totalPages ?? 0);
    void invokeCommand<string>('open_in_external_viewer', {
      fileId: document.id,
      page: currentPageRef.current > 0 ? currentPageRef.current : null,
      percent: tp > 0
        ? Math.round((currentPageRef.current / tp) * 100)
        : document.readingPercent,
    })
      .then((msg) => showReaderToast(msg))
      .catch((err) =>
        showReaderToast(
          typeof err === 'string' ? err : 'Falha ao abrir em visualizador externo.',
        ),
      );
  }, [document.id, document.zone, document.readingPercent, document.totalPages, showReaderToast]);
  const [bookmarks, setBookmarks] = useState<{ page: number; label: string; createdAt: number }[]>([]);
  const [bookNote, setBookNote] = useState('');
  const [annotationsLoaded, setAnnotationsLoaded] = useState(false);
  const [annotationsSaveErr, setAnnotationsSaveErr] = useState<string | null>(null);
  const annotationsDirtyRef = useRef(false);
  const pendingAnnotationsRef = useRef<{ docId: string; payload: string } | null>(null);
  const bookmarksOpenRef = useRef(bookmarksOpen);
  bookmarksOpenRef.current = bookmarksOpen;
  const shortcutsOpenRef = useRef(shortcutsOpen);
  shortcutsOpenRef.current = shortcutsOpen;

  // Carrega marcadores e anotação do livro (apenas Zona Pública para não vazar metadados do Cofre).
  useEffect(() => {
    setAnnotationsLoaded(false);
    setAnnotationsSaveErr(null);
    setBookmarksOpen(false);
    setBookmarks([]);
    setBookNote('');
    annotationsDirtyRef.current = false;
    if (document.zone !== 'public') return;
    const key = `reader.notes.${document.id}`;
    const applyRaw = (raw: string | null) => {
      if (!raw) return;
      try {
        const parsed = JSON.parse(raw) as {
          bookmarks?: unknown[];
          note?: unknown;
        };
        if (Array.isArray(parsed.bookmarks)) {
          const dedup = new Map<number, { page: number; label: string; createdAt: number }>();
          for (const rawItem of parsed.bookmarks) {
            const b = rawItem as { page?: unknown; label?: unknown; createdAt?: unknown };
            if (
              typeof b?.page === 'number' &&
              Number.isInteger(b.page) &&
              b.page >= 1 &&
              typeof b?.label === 'string' &&
              typeof b?.createdAt === 'number' &&
              Number.isFinite(b.createdAt)
            ) {
              dedup.set(b.page, {
                page: b.page,
                label: b.label.slice(0, 64),
                createdAt: b.createdAt,
              });
            }
          }
          setBookmarks(
            Array.from(dedup.values())
              .sort((a, b) => a.page - b.page)
              .slice(0, 200),
          );
        }
        if (typeof parsed.note === 'string') setBookNote(parsed.note.slice(0, 32_000));
      } catch {
        // ignore JSON inválido
      }
    };
    if (isTauriRuntime()) {
      let cancelled = false;
      void invokeCommand<string | null>('get_setting', { key })
        .then((raw) => {
          if (!cancelled) {
            applyRaw(raw);
            setAnnotationsLoaded(true);
          }
        })
        .catch(() => {
          // Não marca annotationsLoaded em erro transitório para nunca sobrescrever dados salvos.
          if (!cancelled) {
            setAnnotationsSaveErr('Falha ao carregar notas salvas deste documento.');
          }
        });
      return () => {
        cancelled = true;
        if (pendingAnnotationsRef.current) {
          const pending = pendingAnnotationsRef.current;
          pendingAnnotationsRef.current = null;
          void invokeCommand('set_setting', {
            key: `reader.notes.${pending.docId}`,
            value: pending.payload,
          }).catch(() => {});
        }
      };
    }
    try {
      applyRaw(localStorage.getItem(key));
    } catch {
      // ignore
    }
    setAnnotationsLoaded(true);
  }, [document.id, document.zone]);

  useEffect(() => {
    if (!annotationsLoaded || !annotationsDirtyRef.current || document.zone !== 'public') return;
    const payload = JSON.stringify({ bookmarks, note: bookNote });
    if (new Blob([payload]).size > 64 * 1024) {
      setAnnotationsSaveErr('Limite de 64 KB atingido.');
      return;
    }
    setAnnotationsSaveErr(null);
    pendingAnnotationsRef.current = { docId: document.id, payload };
    const timer = window.setTimeout(() => {
      const pending = pendingAnnotationsRef.current;
      pendingAnnotationsRef.current = null;
      if (!pending) return;
      if (isTauriRuntime()) {
        void invokeCommand('set_setting', {
          key: `reader.notes.${pending.docId}`,
          value: pending.payload,
        }).catch(() => setAnnotationsSaveErr('Falha ao salvar nota.'));
        return;
      }
      try {
        localStorage.setItem(`reader.notes.${pending.docId}`, pending.payload);
      } catch {
        setAnnotationsSaveErr('Falha ao salvar nota.');
      }
    }, 300);
    return () => window.clearTimeout(timer);
  }, [bookmarks, bookNote, annotationsLoaded, document.id, document.zone]);
  const [mode, setMode] = useState<'read' | 'edit'>('read');
  const [splitPreview, setSplitPreview] = useState(false);
  const [fullContent, setFullContent] = useState(document.excerpt);
  const [draft, setDraft] = useState(document.excerpt);
  const [binaryData, setBinaryData] = useState<ArrayBuffer | null>(previewBuffer ?? null);
  const [binaryLoading, setBinaryLoading] = useState(false);
  const [binaryError, setBinaryError] = useState<string | null>(null);
  const [gotoOpen, setGotoOpen] = useState(false);
  const [gotoInput, setGotoInput] = useState('');
  const [pdfPageCount, setPdfPageCount] = useState<number | null>(null);
  const [pdfRotation, setPdfRotation] = useState<number>(0);
  const [epubTotalPages, setEpubTotalPages] = useState<number | null>(null);
  const [savedLabel, setSavedLabel] = useState<'Salvo' | 'Salvando...'>('Salvo');
  const epubRef = useRef<EpubBookHandle>(null);
  const scrollContainerRef = useRef<HTMLDivElement | null>(null);

  const pages = useMemo(
    () => (isEditable ? [fullContent] : buildSamplePages(document)),
    [isEditable, fullContent, document],
  );
  const totalPages =
    pdfPageCount ??
    epubTotalPages ??
    (document.totalPages && document.totalPages > 0 ? document.totalPages : pages.length);
  totalPagesForExternalRef.current = totalPages;
  const initialPage = useMemo(() => {
    // Não clampa contra as 3 páginas de exemplo antes de o PDF/EPUB informar o total real.
    if (document.currentPage && document.currentPage >= 1) {
      return document.format === 'PDF' || document.format === 'EPUB'
        ? document.currentPage
        : Math.min(document.currentPage, totalPages);
    }
    if (document.readingPercent > 0) {
      return Math.max(1, Math.round((document.readingPercent / 100) * totalPages));
    }
    return 1;
  }, [document.currentPage, document.readingPercent, document.format, totalPages]);

  const [currentPage, setCurrentPage] = useState(initialPage);

  const toggleCurrentBookmark = useCallback(() => {
    if (document.zone !== 'public' || !annotationsLoaded) return;
    annotationsDirtyRef.current = true;
    const unit = document.format === 'EPUB' ? 'Cap.' : 'Pág.';
    setBookmarks((prev) => {
      if (prev.some((b) => b.page === currentPage)) {
        return prev.filter((b) => b.page !== currentPage);
      }
      return [
        ...prev,
        { page: currentPage, label: `${unit} ${currentPage}`, createdAt: Date.now() },
      ]
        .sort((a, b) => a.page - b.page)
        .slice(0, 200);
    });
  }, [document.zone, document.format, currentPage, annotationsLoaded]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let cancelled = false;
    void invokeCommand<string | null>('get_setting', { key: 'reader.prefs' })
      .then((raw) => {
        if (!cancelled) {
          if (raw) setPrefs(parsePrefs(raw));
          setPrefsHydrated(true);
        }
      })
      .catch(() => {
        if (!cancelled) setPrefsHydrated(true);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (!prefsHydrated) return;
    const serialized = JSON.stringify(prefs);
    if (isTauriRuntime()) {
      void invokeCommand('set_setting', { key: 'reader.prefs', value: serialized }).catch(() => {});
      return;
    }
    try {
      localStorage.setItem('cerne-reader-prefs', serialized);
    } catch {
      // ignore
    }
  }, [prefs, prefsHydrated]);

  useEffect(() => {
    setFullContent(document.excerpt);
    setDraft(document.excerpt);
    setBinaryData(previewBuffer ?? null);
    setBinaryLoading(false);
    setBinaryError(null);
    setPdfPageCount(null);
    setPdfRotation(0);
    setEpubTotalPages(null);
    setCurrentPage(initialPage);
    setMode('read');
    setChromeVisible(document.format !== 'EPUB');
    if (isTauriRuntime() && isEditable) {
      let cancelled = false;
      if (document.zone === 'public') {
        void invokeCommand<string>('read_note_content', { fileId: document.id })
          .then((text) => {
            if (!cancelled) {
              setFullContent(text);
              setDraft(text);
            }
          })
          .catch(() => {});
      } else {
        void invokeCommand<ArrayBuffer>('vault_read_file', { entryId: document.id })
          .then((buf) => {
            if (!cancelled) {
              const text = new TextDecoder().decode(new Uint8Array(buf));
              setFullContent(text);
              setDraft(text);
            }
          })
          .catch(() => {});
      }
      return () => {
        cancelled = true;
      };
    }
    if (isTauriRuntime() && isBinaryBook) {
      // PDFs da Zona Pública usam renderização nativa página-a-página (MuPDF/Poppler), sem carregar o arquivo inteiro na RAM do WebView.
      if (document.format === 'PDF' && document.zone === 'public') {
        return;
      }
      let cancelled = false;
      setBinaryLoading(true);
      setBinaryError(null);
      const cmd = document.zone === 'vault' ? 'vault_read_file' : 'read_document_bytes';
      const args = document.zone === 'vault' ? { entryId: document.id } : { fileId: document.id };
      void invokeCommand<ArrayBuffer | Uint8Array>(cmd, args)
        .then((raw) => {
          if (cancelled) return;
          const buf: ArrayBuffer | null =
            raw instanceof ArrayBuffer
              ? raw
              : ArrayBuffer.isView(raw)
                ? new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength).slice().buffer
                : null;
          if (buf && buf.byteLength > 0) {
            setBinaryData(buf);
          } else {
            setBinaryError('Arquivo vazio ou ilegível.');
          }
          setBinaryLoading(false);
        })
        .catch((err) => {
          if (!cancelled) {
            const detail = typeof err === 'string' && err.trim() ? ` (${err.trim()})` : '';
            setBinaryError(`Não foi possível abrir o arquivo local${detail}.`);
            setBinaryLoading(false);
          }
        });
      return () => {
        cancelled = true;
      };
    }
  }, [document.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const handleLoadedPdfPages = useCallback((numPages: number) => {
    setPdfPageCount(numPages);
    setCurrentPage((cur) => Math.max(1, Math.min(numPages, cur)));
  }, []);

  const handlePdfVisiblePageChange = useCallback(
    (p: number) => {
      setCurrentPage(p);
      onUpdateProgress(
        document.id,
        Math.round((p / Math.max(1, totalPages)) * 100),
        p,
        totalPages,
      );
    },
    [document.id, onUpdateProgress, totalPages],
  );

  const handlePdfFallbackRequestBytes = useCallback(() => {
    if (binaryData || !isTauriRuntime() || document.zone !== 'public') return;
    setBinaryLoading(true);
    void invokeCommand<ArrayBuffer>('read_document_bytes', { fileId: document.id })
      .then((buf) => {
        if (buf instanceof ArrayBuffer && buf.byteLength > 0) {
          setBinaryData(buf);
        } else {
          setBinaryError('Arquivo PDF vazio ou ilegível.');
        }
      })
      .catch(() => setBinaryError('Não foi possível abrir o PDF local.'))
      .finally(() => setBinaryLoading(false));
  }, [binaryData, document.id, document.zone]);

  const [initialCfi, setInitialCfi] = useState<string | undefined>(undefined);
  const [cfiLoaded, setCfiLoaded] = useState(
    () => !(document.format === 'EPUB' && isTauriRuntime() && document.zone === 'public'),
  );
  const settingsOpenRef = useRef(settingsOpen);
  settingsOpenRef.current = settingsOpen;

  useEffect(() => {
    setInitialCfi(undefined);
    if (document.format !== 'EPUB' || !isTauriRuntime() || document.zone !== 'public') {
      setCfiLoaded(true);
      return;
    }
    setCfiLoaded(false);
    let cancelled = false;
    void invokeCommand<string | null>('get_setting', { key: `reader.cfi.${document.id}` })
      .then((cfi) => {
        if (!cancelled && cfi && cfi.trim()) setInitialCfi(cfi.trim());
      })
      .catch(() => {})
      .finally(() => {
        if (!cancelled) setCfiLoaded(true);
      });
    return () => {
      cancelled = true;
    };
  }, [document.id, document.format, document.zone]);

  const handleEpubProgress = useCallback(
    (percent: number, page: number, total: number, cfi?: string) => {
      setCurrentPage(page);
      setEpubTotalPages(total);
      onUpdateProgress(document.id, percent, page, total, cfi);
    },
    [document.id, onUpdateProgress],
  );

  const handleToggleChrome = useCallback(() => {
    // Fecha qualquer popover aberto antes de ocultar as barras (seguro no React 18 StrictMode).
    if (bookmarksOpenRef.current || shortcutsOpenRef.current || settingsOpenRef.current) {
      setBookmarksOpen(false);
      setShortcutsOpen(false);
      setSettingsOpen(false);
      return;
    }
    setChromeVisible((v) => !v);
  }, []);

  // Auto-save local para notas Markdown/TXT (só dispara quando draft diverge do conteúdo salvo).
  useEffect(() => {
    if (!isEditable || mode !== 'edit' || draft === fullContent) return;
    setSavedLabel('Salvando...');
    const timer = window.setTimeout(() => {
      setFullContent(draft);
      onUpdateContent(document.id, draft);
      setSavedLabel('Salvo');
    }, 350);
    return () => window.clearTimeout(timer);
  }, [draft, fullContent, isEditable, mode, document.id, onUpdateContent]);

  // Ctrl+Scroll para zoom estilo SumatraPDF (PDF: largura/zoom, EPUB/Notas: tamanho da fonte).
  useEffect(() => {
    if (isEditable && mode === 'edit') return;
    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey && !e.metaKey) return;
      e.preventDefault();
      const delta = e.deltaY < 0 ? 1 : -1;
      if (document.format === 'PDF') {
        setPrefs((p) => ({
          ...p,
          maxWidth: Math.min(1600, Math.max(400, p.maxWidth + delta * 80)),
        }));
      } else {
        setPrefs((p) => ({
          ...p,
          fontSize: Math.min(40, Math.max(12, p.fontSize + delta * 2)),
        }));
      }
    };
    window.addEventListener('wheel', onWheel, { passive: false });
    return () => window.removeEventListener('wheel', onWheel);
  }, [document.format, isEditable, mode]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (mode === 'edit') {
        if (e.key === 'Escape') {
          if (draft !== fullContent) {
            setFullContent(draft);
            onUpdateContent(document.id, draft);
          }
          setMode('read');
        }
        return;
      }
      if (e.key === 'Escape') {
        if (bookmarksOpen) {
          setBookmarksOpen(false);
        } else if (shortcutsOpen) {
          setShortcutsOpen(false);
        } else if (settingsOpen) {
          setSettingsOpen(false);
        } else {
          onClose();
        }
        return;
      }

      // Atalhos com Ctrl/Meta (padrão SumatraPDF / leitores PDF/EPUB).
      if ((e.ctrlKey || e.metaKey) && !e.altKey) {
        if (e.key === '1') {
          // Ajustar página inteira (Fit Page)
          e.preventDefault();
          const fitWidth = Math.max(460, Math.min(820, Math.round((window.innerHeight - 130) * 0.72)));
          setPrefs((p) => ({ ...p, maxWidth: fitWidth }));
          return;
        }
        if (e.key === '2') {
          // Ajustar largura (Fit Width)
          e.preventDefault();
          const wide = Math.max(640, Math.min(1600, window.innerWidth - 96));
          setPrefs((p) => ({ ...p, maxWidth: wide }));
          return;
        }
        if (e.key === '3') {
          // Largura confortável de leitura
          e.preventDefault();
          setPrefs((p) => ({ ...p, maxWidth: 720 }));
          return;
        }
        if (e.key === '0') {
          // Reset de zoom
          e.preventDefault();
          setPrefs((p) => ({
            ...p,
            maxWidth: DEFAULT_PREFS.maxWidth,
            fontSize: DEFAULT_PREFS.fontSize,
          }));
          return;
        }
        if (e.key === '+' || e.key === '=') {
          e.preventDefault();
          if (document.format === 'PDF') {
            setPrefs((p) => ({ ...p, maxWidth: Math.min(1600, p.maxWidth + 80) }));
          } else {
            setPrefs((p) => ({ ...p, fontSize: Math.min(40, p.fontSize + 2) }));
          }
          return;
        }
        if (e.key === '-') {
          e.preventDefault();
          if (document.format === 'PDF') {
            setPrefs((p) => ({ ...p, maxWidth: Math.max(400, p.maxWidth - 80) }));
          } else {
            setPrefs((p) => ({ ...p, fontSize: Math.max(12, p.fontSize - 2) }));
          }
          return;
        }
        if (e.key.toLowerCase() === 'g' && !isEditable) {
          e.preventDefault();
          setGotoInput(String(currentPage));
          setGotoOpen(true);
          return;
        }
        return;
      }

      if (e.defaultPrevented || e.altKey) return;
      const el = e.target as HTMLElement | null;
      const tag = el?.tagName;
      if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || tag === 'BUTTON' || el?.isContentEditable) return;

      if (e.key === '?') {
        e.preventDefault();
        setShortcutsOpen((o) => !o);
        return;
      }
      if (isEditable) return;

      if (e.key === 'b' || e.key === 'B') {
        e.preventDefault();
        toggleCurrentBookmark();
        return;
      }
      if (e.key === 'f' || e.key === 'F') {
        e.preventDefault();
        handleToggleChrome();
        return;
      }
      if (e.key === 'r' || e.key === 'R') {
        e.preventDefault();
        setPrefs((p) => ({ ...p, layoutMode: p.layoutMode === 'scroll' ? 'paged' : 'scroll' }));
        return;
      }
      if (e.key === 'g' || e.key === 'G') {
        e.preventDefault();
        setGotoInput(String(currentPage));
        setGotoOpen(true);
        return;
      }
      if (e.key === 'Home') {
        e.preventDefault();
        if (document.format === 'EPUB' && binaryData && epubRef.current) {
          epubRef.current.goToChapter(0);
        } else {
          setCurrentPage(1);
          onUpdateProgress(document.id, Math.round((1 / totalPages) * 100), 1, totalPages);
          scrollContainerRef.current?.scrollTo({ top: 0, behavior: 'smooth' });
        }
        return;
      }
      if (e.key === 'End') {
        e.preventDefault();
        if (document.format === 'EPUB' && binaryData && epubRef.current) {
          epubRef.current.goToChapter(totalPages - 1);
        } else {
          setCurrentPage(totalPages);
          onUpdateProgress(document.id, 100, totalPages, totalPages);
        }
        return;
      }
      if (e.key === ' ') {
        e.preventDefault();
        const dir = e.shiftKey ? -1 : 1;
        if (prefs.layoutMode === 'scroll' && scrollContainerRef.current) {
          scrollContainerRef.current.scrollBy({
            top: dir * Math.round(window.innerHeight * 0.8),
            behavior: 'smooth',
          });
        } else if (document.format === 'EPUB' && binaryData && epubRef.current) {
          if (dir > 0) epubRef.current.next();
          else epubRef.current.prev();
        } else {
          const clamped = Math.max(1, Math.min(totalPages, currentPage + dir));
          setCurrentPage(clamped);
          onUpdateProgress(document.id, Math.round((clamped / totalPages) * 100), clamped, totalPages);
        }
        return;
      }
      if (e.key === 'j' || e.key === 'k') {
        const dir = e.key === 'j' ? 1 : -1;
        if (prefs.layoutMode === 'scroll' && scrollContainerRef.current) {
          scrollContainerRef.current.scrollBy({ top: dir * 180, behavior: 'smooth' });
        } else if (document.format === 'EPUB' && binaryData && epubRef.current) {
          if (dir > 0) epubRef.current.next();
          else epubRef.current.prev();
        } else {
          const clamped = Math.max(1, Math.min(totalPages, currentPage + dir));
          setCurrentPage(clamped);
          onUpdateProgress(document.id, Math.round((clamped / totalPages) * 100), clamped, totalPages);
        }
        return;
      }
      if (e.key === 'ArrowRight') {
        if (window.getSelection()?.toString()) return;
        if (document.format === 'EPUB' && binaryData && epubRef.current) {
          epubRef.current.next();
          return;
        }
        const clamped = Math.max(1, Math.min(totalPages, currentPage + 1));
        setCurrentPage(clamped);
        onUpdateProgress(document.id, Math.round((clamped / totalPages) * 100), clamped, totalPages);
      } else if (e.key === 'ArrowLeft') {
        if (window.getSelection()?.toString()) return;
        if (document.format === 'EPUB' && binaryData && epubRef.current) {
          epubRef.current.prev();
          return;
        }
        const clamped = Math.max(1, Math.min(totalPages, currentPage - 1));
        setCurrentPage(clamped);
        onUpdateProgress(document.id, Math.round((clamped / totalPages) * 100), clamped, totalPages);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    mode,
    draft,
    fullContent,
    binaryData,
    document.format,
    document.id,
    settingsOpen,
    shortcutsOpen,
    bookmarksOpen,
    toggleCurrentBookmark,
    isEditable,
    currentPage,
    totalPages,
    prefs.layoutMode,
    handleToggleChrome,
    onClose,
    onUpdateContent,
    onUpdateProgress,
  ]);

  const flushDraft = () => {
    if (isEditable && mode === 'edit' && draft !== fullContent) {
      setFullContent(draft);
      onUpdateContent(document.id, draft);
      setSavedLabel('Salvo');
    }
  };

  const handleClose = () => {
    flushDraft();
    onClose();
  };

  const handleToggleMode = () => {
    if (mode === 'edit') {
      flushDraft();
      setMode('read');
    } else {
      setMode('edit');
    }
  };

  const goToPage = (next: number) => {
    const clamped = Math.max(1, Math.min(totalPages, next));
    if (document.format === 'EPUB' && binaryData && epubRef.current) {
      epubRef.current.goToChapter(clamped - 1);
      return;
    }
    setCurrentPage(clamped);
    const pct = Math.round((clamped / totalPages) * 100);
    onUpdateProgress(document.id, pct, clamped, totalPages);
  };

  // Alterna tela cheia imersiva no Android apenas ao montar/desmontar o leitor (evita flicker ao mudar totalPages).
  useEffect(() => {
    const win = window as unknown as {
      __cerneReaderActive?: boolean;
      CerneAndroid?: {
        setReaderActive?: (active: boolean) => void;
        setVolumePagingEnabled?: (enabled: boolean) => void;
      };
    };
    win.__cerneReaderActive = true;
    win.CerneAndroid?.setReaderActive?.(true);
    return () => {
      win.__cerneReaderActive = false;
      win.CerneAndroid?.setVolumePagingEnabled?.(false);
      win.CerneAndroid?.setReaderActive?.(false);
    };
  }, []);

  useEffect(() => {
    const win = window as unknown as {
      CerneAndroid?: { setVolumePagingEnabled?: (enabled: boolean) => void };
    };
    const anyOverlayOpen = gotoOpen || settingsOpen || bookmarksOpen || shortcutsOpen;
    win.CerneAndroid?.setVolumePagingEnabled?.(!isEditable && mode === 'read' && !anyOverlayOpen);
    return () => {
      win.CerneAndroid?.setVolumePagingEnabled?.(false);
    };
  }, [isEditable, mode, gotoOpen, settingsOpen, bookmarksOpen, shortcutsOpen]);

  const currentPageRef = useRef(currentPage);
  currentPageRef.current = currentPage;

  // Registra o callback de paginação por Volume +/- enquanto o leitor estiver aberto.
  useEffect(() => {
    const win = window as unknown as {
      __cernePageFlip?: (dir: 'up' | 'down') => void;
    };
    const flipPage = (dir: 'up' | 'down') => {
      if (isEditable || mode === 'edit') return;
      if (document.format === 'EPUB') {
        if (dir === 'up') epubRef.current?.prev();
        else epubRef.current?.next();
        return;
      }
      const cur = currentPageRef.current;
      const next = dir === 'up' ? Math.max(1, cur - 1) : Math.min(totalPages, cur + 1);
      if (next === cur) return;
      setCurrentPage(next);
      onUpdateProgress(document.id, Math.round((next / totalPages) * 100), next, totalPages);
    };
    win.__cernePageFlip = flipPage;
    const onVolumeKey = (ev: Event) => {
      flipPage((ev as CustomEvent<'up' | 'down'>).detail);
    };
    window.addEventListener('cerne-volume-key', onVolumeKey);
    return () => {
      delete win.__cernePageFlip;
      window.removeEventListener('cerne-volume-key', onVolumeKey);
    };
  }, [document.format, document.id, totalPages, onUpdateProgress, isEditable, mode]);

  const t = READER_THEME_STYLES[prefs.theme];
  const visibleText = pages[(currentPage - 1) % pages.length];
  const progressPct = Math.round((currentPage / totalPages) * 100);
  const isEpub = document.format === 'EPUB';

  return (
    <div
      className="cerne-fade-in fixed inset-0 z-50 flex flex-col overflow-hidden transition-colors duration-200"
      style={{
        backgroundColor: t.bg,
        color: t.text,
        paddingTop: isEpub ? 0 : 'var(--cerne-cutout-top, env(safe-area-inset-top))',
        paddingBottom: isEpub ? 0 : 'var(--cerne-cutout-bottom, env(safe-area-inset-bottom))',
        paddingLeft: 'var(--cerne-cutout-left, env(safe-area-inset-left))',
        paddingRight: 'var(--cerne-cutout-right, env(safe-area-inset-right))',
      }}
    >
      {/* Barra superior (overlay flutuante no EPUB estilo Moon+ Reader; barra fina Sumatra no PDF) */}
      <header
        className={`${
          isEpub ? 'absolute inset-x-0 top-0 z-30 shadow-lg' : 'relative'
        } flex shrink-0 items-center justify-between gap-1.5 overflow-hidden border-b px-2 transition-[transform,opacity] duration-200 sm:gap-3 sm:px-4 ${
          chromeVisible ? 'translate-y-0 opacity-100' : 'pointer-events-none -translate-y-full opacity-0'
        }`}
        style={{
          backgroundColor: t.panel,
          borderColor: t.border,
          paddingTop: isEpub ? 'var(--cerne-cutout-top, env(safe-area-inset-top))' : undefined,
          minHeight: isEpub
            ? 'calc(2.75rem + var(--cerne-cutout-top, env(safe-area-inset-top)))'
            : '2.75rem',
        }}
      >
        <div className="flex min-w-0 items-center gap-1.5 sm:gap-3">
          <button
            onClick={handleClose}
            className="flex shrink-0 items-center gap-1 rounded-lg px-1.5 py-1.5 text-xs font-medium transition hover:opacity-75 sm:gap-1.5 sm:px-2"
            style={{ color: t.muted }}
            aria-label="Voltar para biblioteca"
          >
            <ArrowLeft className="h-4 w-4" />
            <span className="hidden sm:inline">Biblioteca</span>
          </button>
          <div className="min-w-0">
            <div className="flex items-center gap-1.5">
              <span className="truncate text-sm font-semibold">{document.title}</span>
              {document.zone === 'vault' && <Lock className="h-3 w-3 shrink-0 opacity-70" />}
            </div>
            {document.author && (
              <div className="truncate text-[11px]" style={{ color: t.muted }}>
                {document.author}
              </div>
            )}
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-1 sm:gap-1.5">
          {isEditable && (
            <>
              <span className="mr-1 text-[11px]" style={{ color: t.muted }}>
                {mode === 'edit' ? savedLabel : ''}
              </span>
              {mode === 'edit' && document.format === 'MD' && (
                <button
                  type="button"
                  onClick={() => setSplitPreview((s) => !s)}
                  className={`hidden items-center gap-1 rounded-lg border px-2 py-1.5 text-xs font-medium transition hover:opacity-80 lg:flex ${
                    splitPreview ? 'bg-accent-soft text-accent' : ''
                  }`}
                  style={{ borderColor: t.border }}
                  title="Alternar prévia lado a lado"
                >
                  Split
                </button>
              )}
              <button
                onClick={handleToggleMode}
                className="flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-xs font-medium transition hover:opacity-80"
                style={{ borderColor: t.border }}
              >
                {mode === 'read' ? (
                  <>
                    <Edit3 className="h-3.5 w-3.5" />
                    Editar
                  </>
                ) : (
                  <>
                    <Eye className="h-3.5 w-3.5" />
                    Ler
                  </>
                )}
              </button>
            </>
          )}
          {isEpub && (
            <>
              <button
                onClick={() => epubRef.current?.openToc()}
                className="flex h-9 w-9 items-center justify-center rounded-lg border transition hover:opacity-80 sm:h-auto sm:w-auto sm:p-1.5"
                style={{ borderColor: t.border }}
                title="Sumário de capítulos"
                aria-label="Sumário de capítulos"
              >
                <List className="h-4 w-4" />
              </button>
              <button
                onClick={() => epubRef.current?.openSearch()}
                className="flex h-9 w-9 items-center justify-center rounded-lg border transition hover:opacity-80 sm:h-auto sm:w-auto sm:p-1.5"
                style={{ borderColor: t.border }}
                title="Buscar neste livro"
                aria-label="Buscar neste livro"
              >
                <Search className="h-4 w-4" />
              </button>
            </>
          )}
          {!isEditable && (
            <button
              onClick={() =>
                setPrefs((p) => ({
                  ...p,
                  layoutMode: p.layoutMode === 'scroll' ? 'paged' : 'scroll',
                }))
              }
              className="mr-1 hidden items-center gap-1 rounded-lg border px-2 py-1 text-xs font-medium transition hover:opacity-80 sm:flex"
              style={{ borderColor: t.border }}
              title={
                prefs.layoutMode === 'scroll'
                  ? 'Mudar para leitura por páginas/capítulos'
                  : 'Mudar para leitura em rolagem contínua'
              }
            >
              {prefs.layoutMode === 'scroll' ? (
                <>
                  <ScrollText className="h-3.5 w-3.5" />
                  <span>Rolagem</span>
                </>
              ) : (
                <>
                  <BookOpen className="h-3.5 w-3.5" />
                  <span>Páginas</span>
                </>
              )}
            </button>
          )}
          <div
            className="mr-1 hidden items-center overflow-hidden rounded-lg border sm:flex"
            style={{ borderColor: t.border }}
          >
            {document.format === 'PDF' ? (
              <>
                <button
                  onClick={() => setPrefs((p) => ({ ...p, maxWidth: Math.max(420, p.maxWidth - 80) }))}
                  className="px-2 py-1 text-xs font-medium transition hover:opacity-80"
                  title="Reduzir zoom (Ctrl -)"
                  aria-label="Reduzir zoom"
                >
                  −
                </button>
                <span
                  className="border-x px-1.5 py-1 text-[10px] tabular-nums"
                  style={{ borderColor: t.border, color: t.muted }}
                >
                  {Math.round((prefs.maxWidth / 700) * 100)}%
                </span>
                <button
                  onClick={() => setPrefs((p) => ({ ...p, maxWidth: Math.min(1600, p.maxWidth + 80) }))}
                  className="px-2 py-1 text-xs font-semibold transition hover:opacity-80"
                  title="Aumentar zoom (Ctrl +)"
                  aria-label="Aumentar zoom"
                >
                  +
                </button>
                <button
                  onClick={() => setPdfRotation((r) => (r + 90) % 360)}
                  className="border-l px-2 py-1 text-xs transition hover:opacity-80"
                  style={{ borderColor: t.border }}
                  title={`Girar página (${pdfRotation}°)`}
                  aria-label="Girar página"
                >
                  <RotateCw className="h-3.5 w-3.5" />
                </button>
              </>
            ) : (
              <>
                <button
                  onClick={() => setPrefs((p) => ({ ...p, fontSize: Math.max(12, p.fontSize - 2) }))}
                  className="px-2 py-1 text-xs font-medium transition hover:opacity-80"
                  title="Diminuir fonte"
                  aria-label="Diminuir fonte"
                >
                  A-
                </button>
                <span
                  className="border-x px-1.5 py-1 text-[10px] tabular-nums"
                  style={{ borderColor: t.border, color: t.muted }}
                >
                  {prefs.fontSize}
                </span>
                <button
                  onClick={() => setPrefs((p) => ({ ...p, fontSize: Math.min(40, p.fontSize + 2) }))}
                  className="px-2 py-1 text-xs font-semibold transition hover:opacity-80"
                  title="Aumentar fonte"
                  aria-label="Aumentar fonte"
                >
                  A+
                </button>
              </>
            )}
          </div>
          {!isEditable && document.zone === 'public' && isTauriRuntime() && (
            <button
              onClick={handleOpenExternal}
              className="hidden rounded-lg border p-1.5 transition hover:opacity-80 sm:inline-flex"
              style={{ borderColor: t.border }}
              title="Abrir em visualizador externo (exporta página/.sdr)"
              aria-label="Abrir em visualizador externo"
            >
              <ExternalLink className="h-4 w-4" />
            </button>
          )}
          {!isEditable && document.zone === 'public' && (
            <button
              onClick={() => {
                setSettingsOpen(false);
                setShortcutsOpen(false);
                setBookmarksOpen((o) => !o);
              }}
              className="relative flex h-9 w-9 items-center justify-center rounded-lg border transition hover:opacity-80 sm:h-auto sm:w-auto sm:p-1.5"
              style={{ borderColor: t.border }}
              title="Marcadores e anotações (B para marcar)"
              aria-label="Marcadores e anotações"
            >
              <Bookmark
                className="h-4 w-4"
                fill={bookmarks.some((b) => b.page === currentPage) ? 'currentColor' : 'none'}
              />
              {bookmarks.length > 0 && (
                <span className="absolute -right-1 -top-1 flex h-3.5 min-w-[14px] items-center justify-center rounded-full bg-accent px-0.5 text-[9px] font-bold text-accent-ink">
                  {bookmarks.length}
                </span>
              )}
            </button>
          )}
          <button
            onClick={() => {
              setBookmarksOpen(false);
              setSettingsOpen(false);
              setShortcutsOpen((o) => !o);
            }}
            className="hidden rounded-lg border p-1.5 transition hover:opacity-80 sm:inline-flex"
            style={{ borderColor: t.border }}
            title="Atalhos de teclado (?)"
            aria-label="Atalhos de teclado"
          >
            <Keyboard className="h-4 w-4" />
          </button>
          <button
            onClick={() => {
              setBookmarksOpen(false);
              setShortcutsOpen(false);
              setSettingsOpen((o) => !o);
            }}
            className="flex h-9 w-9 items-center justify-center rounded-lg border transition hover:opacity-80 sm:h-auto sm:w-auto sm:p-1.5"
            style={{ borderColor: t.border }}
            title="Aparência da leitura"
            aria-label="Aparência da leitura"
          >
            <Settings2 className="h-4 w-4" />
          </button>
        </div>
      </header>

      {/* Painel de marcadores e anotações por livro (bottom-sheet no mobile, popover no desktop) */}
      {bookmarksOpen && chromeVisible && document.zone === 'public' && (
        <>
          <div
            className="fixed inset-0 z-40 bg-black/40 sm:hidden"
            onClick={() => setBookmarksOpen(false)}
            aria-hidden="true"
          />
          <div
            className="cerne-pop fixed inset-x-0 bottom-0 z-50 max-h-[75dvh] space-y-3 overflow-y-auto rounded-t-2xl border-t p-4 text-xs shadow-2xl sm:inset-x-auto sm:bottom-auto sm:right-24 sm:top-16 sm:max-h-[70dvh] sm:w-72 sm:rounded-2xl sm:border"
            style={{
              backgroundColor: t.panel,
              borderColor: t.border,
              color: t.text,
              paddingBottom: 'max(1rem, env(safe-area-inset-bottom))',
            }}
          >
          <div className="flex items-center justify-between">
            <span className="text-[11px] font-semibold uppercase tracking-wider" style={{ color: t.muted }}>
              Marcadores &amp; Nota
            </span>
            <button
              onClick={toggleCurrentBookmark}
              className="rounded-md bg-accent px-2 py-0.5 text-[10px] font-medium text-accent-ink transition hover:opacity-90"
            >
              {bookmarks.some((b) => b.page === currentPage) ? 'Remover atual' : '+ Marcar aqui'}
            </button>
          </div>

          {bookmarks.length === 0 ? (
            <div className="py-1 text-[11px] opacity-60">
              Nenhum marcador ainda. Pressione <kbd className="rounded border px-1 font-mono text-[10px]" style={{ borderColor: t.border }}>B</kbd> para marcar.
            </div>
          ) : (
            <div className="max-h-36 space-y-1 overflow-y-auto pr-1">
              {bookmarks.map((bm) => (
                <div
                  key={bm.page}
                  className="flex items-center justify-between rounded-lg border px-2 py-1 text-[11px]"
                  style={{ borderColor: t.border }}
                >
                  <button
                    onClick={() => {
                      goToPage(bm.page);
                      setBookmarksOpen(false);
                    }}
                    className="flex-1 truncate text-left font-medium hover:underline"
                  >
                    {bm.label}
                  </button>
                  <button
                    onClick={() => {
                      annotationsDirtyRef.current = true;
                      setBookmarks((prev) => prev.filter((x) => x.page !== bm.page));
                    }}
                    className="ml-2 opacity-60 hover:opacity-100"
                    aria-label="Remover marcador"
                  >
                    <X className="h-3 w-3" />
                  </button>
                </div>
              ))}
            </div>
          )}

          <div className="border-t pt-2.5" style={{ borderColor: t.border }}>
            <label className="mb-1 block text-[10px] font-semibold uppercase tracking-wider" style={{ color: t.muted }}>
              Anotações deste livro
            </label>
            <textarea
              value={bookNote}
              onChange={(e) => {
                annotationsDirtyRef.current = true;
                setBookNote(e.target.value);
              }}
              maxLength={32_000}
              rows={4}
              placeholder="Ideias, citações ou resumo..."
              className="w-full resize-none rounded-lg border bg-transparent p-2 text-[11px] outline-none"
              style={{ borderColor: t.border, color: t.text }}
            />
            {annotationsSaveErr && (
              <div className="mt-1 text-[10px] text-warn">{annotationsSaveErr}</div>
            )}
          </div>
          </div>
        </>
      )}

      {/* Guia rápido de atalhos (estilo SumatraPDF / KOReader) */}
      {shortcutsOpen && chromeVisible && (
        <div
          className="cerne-pop fixed right-14 z-50 max-h-[70dvh] w-72 overflow-y-auto rounded-2xl border p-4 text-xs shadow-2xl"
          style={{
            backgroundColor: t.panel,
            borderColor: t.border,
            color: t.text,
            top: 'calc(4rem + var(--cerne-cutout-top, env(safe-area-inset-top)))',
          }}
        >
          <div className="mb-2.5 flex items-center justify-between">
            <span className="text-[11px] font-semibold uppercase tracking-wider" style={{ color: t.muted }}>
              Atalhos de leitura
            </span>
            <button
              onClick={() => setShortcutsOpen(false)}
              className="text-[11px] opacity-65 hover:opacity-100"
            >
              Esc
            </button>
          </div>
          <div className="space-y-1.5 text-[11px]">
            {[
              ['Ctrl + Scroll', 'Aumentar / diminuir zoom'],
              ['Ctrl + + / - / 0', 'Zoom + / - / padrão'],
              ['Ctrl + 1', 'Ajustar página inteira'],
              ['Ctrl + 2', 'Ajustar à largura da tela'],
              ['Ctrl + 3', 'Largura de leitura (720px)'],
              ['← / → ou Espaço', 'Página / capítulo / rolar'],
              ['j / k', 'Rolar suavemente'],
              ['Home / End', 'Início / fim do documento'],
              ['g / Ctrl + G', 'Ir para página / capítulo'],
              ['r', 'Alternar Rolagem / Páginas'],
              ['f', 'Modo foco (ocultar barras)'],
              ...(isEditable || document.zone !== 'public'
                ? []
                : [
                    [
                      'b',
                      document.format === 'EPUB'
                        ? 'Marcar / desmarcar capítulo atual'
                        : 'Marcar / desmarcar página atual',
                    ],
                  ]),
              ['?', 'Mostrar / ocultar este guia'],
            ].map(([keys, desc]) => (
              <div key={keys} className="flex items-center justify-between gap-2">
                <span className="opacity-80">{desc}</span>
                <kbd
                  className="shrink-0 rounded border px-1.5 py-0.5 font-mono text-[10px]"
                  style={{ borderColor: t.border }}
                >
                  {keys}
                </kbd>
              </div>
            ))}
          </div>
        </div>
      )}

      {/* Painel de customização independente (bottom-sheet no mobile, popover no desktop) */}
      {settingsOpen && chromeVisible && (
        <>
          <div
            className="fixed inset-0 z-40 bg-black/40 sm:hidden"
            onClick={() => setSettingsOpen(false)}
            aria-hidden="true"
          />
          <div
            className="cerne-pop fixed inset-x-0 bottom-0 z-50 max-h-[78dvh] space-y-4 overflow-y-auto rounded-t-2xl border-t p-4 text-xs shadow-2xl sm:inset-x-auto sm:bottom-auto sm:right-4 sm:top-16 sm:max-h-[70dvh] sm:w-72 sm:rounded-2xl sm:border"
            style={{
              backgroundColor: t.panel,
              borderColor: t.border,
              color: t.text,
              paddingBottom: 'max(1rem, env(safe-area-inset-bottom))',
            }}
          >
          <div>
            <div className="mb-2 text-[10px] font-semibold uppercase tracking-wider" style={{ color: t.muted }}>
              Tema de leitura
            </div>
            <div className="grid grid-cols-4 gap-1.5">
              {(Object.keys(READER_THEME_STYLES) as ReaderTheme[]).map((id) => {
                const opt = READER_THEME_STYLES[id];
                const active = prefs.theme === id;
                return (
                  <button
                    key={id}
                    onClick={() => setPrefs((p) => ({ ...p, theme: id }))}
                    className={`flex flex-col items-center gap-1 rounded-lg border p-1.5 text-[10px] transition ${
                      active ? 'ring-2 ring-accent' : ''
                    }`}
                    style={{ borderColor: t.border }}
                  >
                    <span
                      className="h-5 w-full rounded border border-black/15"
                      style={{ backgroundColor: opt.swatch }}
                    />
                    {opt.label}
                  </button>
                );
              })}
            </div>
          </div>

          {document.format !== 'PDF' && (
            <div>
              <div className="mb-2 text-[10px] font-semibold uppercase tracking-wider" style={{ color: t.muted }}>
                Tipografia (offline)
              </div>
              <div className="max-h-44 space-y-2 overflow-y-auto pr-1">
                {(
                  [
                    ['serif', 'Serifadas'],
                    ['sans', 'Sem serifa'],
                    ['mono', 'Monoespaçadas'],
                  ] as const
                ).map(([cat, title]) => (
                  <div key={cat}>
                    <div className="mb-1 text-[9px] uppercase tracking-wider" style={{ color: t.muted }}>
                      {title}
                    </div>
                    <div className="grid grid-cols-2 gap-1">
                      {READER_FONTS.filter((f) => f.category === cat).map((font) => (
                        <button
                          key={font.id}
                          onClick={() => setPrefs((p) => ({ ...p, fontFamily: font.id }))}
                          className={`truncate rounded-md border px-2 py-1 text-left text-[11px] transition ${
                            prefs.fontFamily === font.id ? 'ring-2 ring-accent font-semibold' : ''
                          }`}
                          style={{ borderColor: t.border, fontFamily: font.css }}
                          title={font.label}
                        >
                          {font.label}
                        </button>
                      ))}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}

          {document.format !== 'PDF' && (
            <SliderRow
              label={`Fonte (${prefs.fontSize}px)`}
              min={12}
              max={40}
              step={1}
              value={prefs.fontSize}
              muted={t.muted}
              onChange={(v) => setPrefs((p) => ({ ...p, fontSize: v }))}
            />
          )}
          <SliderRow
            label={
              document.format === 'PDF'
                ? `Zoom (${Math.round((prefs.maxWidth / 700) * 100)}%)`
                : `Coluna (${prefs.maxWidth}px)`
            }
            min={document.format === 'PDF' ? 420 : 520}
            max={document.format === 'PDF' ? 1600 : 960}
            step={20}
            value={prefs.maxWidth}
            muted={t.muted}
            onChange={(v) => setPrefs((p) => ({ ...p, maxWidth: v }))}
          />
          {document.format !== 'PDF' && (
            <>
              <SliderRow
                label={`Entrelinha (${prefs.lineHeight.toFixed(2)})`}
                min={1.4}
                max={2.1}
                step={0.05}
                value={prefs.lineHeight}
                muted={t.muted}
                onChange={(v) => setPrefs((p) => ({ ...p, lineHeight: v }))}
              />
              <SliderRow
                label={`Margem (${prefs.marginX}px)`}
                min={8}
                max={80}
                step={4}
                value={prefs.marginX}
                muted={t.muted}
                onChange={(v) => setPrefs((p) => ({ ...p, marginX: v }))}
              />
              {isEpub && (
                <div>
                  <div
                    className="mb-1.5 text-[10px] font-semibold uppercase tracking-wider"
                    style={{ color: t.muted }}
                  >
                    Colunas (telas largas)
                  </div>
                  <div className="grid grid-cols-3 gap-1">
                    {(
                      [
                        { id: 'auto', label: 'Auto' },
                        { id: 1, label: '1 col' },
                        { id: 2, label: '2 col' },
                      ] as const
                    ).map((opt) => {
                      const active = (prefs.epubColumns ?? 'auto') === opt.id;
                      return (
                        <button
                          key={String(opt.id)}
                          type="button"
                          onClick={() => setPrefs((p) => ({ ...p, epubColumns: opt.id }))}
                          className={`rounded-lg border py-1 text-[11px] font-medium transition ${
                            active ? 'ring-2 ring-accent' : 'opacity-75 hover:opacity-100'
                          }`}
                          style={{ borderColor: t.border }}
                        >
                          {opt.label}
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}
            </>
          )}
          {!isEditable && (
            <div className="space-y-1.5 border-t pt-3" style={{ borderColor: t.border }}>
              <div className="grid grid-cols-2 gap-1.5">
                <button
                  type="button"
                  onClick={() =>
                    setPrefs((p) => ({
                      ...p,
                      layoutMode: p.layoutMode === 'scroll' ? 'paged' : 'scroll',
                    }))
                  }
                  className="flex items-center justify-center gap-1.5 rounded-lg border px-2.5 py-2 text-[11px] font-medium transition hover:opacity-80"
                  style={{ borderColor: t.border }}
                >
                  {prefs.layoutMode === 'scroll' ? (
                    <>
                      <ScrollText className="h-3.5 w-3.5" />
                      Rolagem
                    </>
                  ) : (
                    <>
                      <BookOpen className="h-3.5 w-3.5" />
                      Páginas
                    </>
                  )}
                </button>
                {document.format === 'PDF' ? (
                  <button
                    type="button"
                    onClick={() => setPdfRotation((r) => (r + 90) % 360)}
                    className="flex items-center justify-center gap-1.5 rounded-lg border px-2.5 py-2 text-[11px] font-medium transition hover:opacity-80"
                    style={{ borderColor: t.border }}
                  >
                    <RotateCw className="h-3.5 w-3.5" />
                    Girar ({pdfRotation}°)
                  </button>
                ) : (
                  <button
                    type="button"
                    onClick={() => {
                      setSettingsOpen(false);
                      epubRef.current?.openToc();
                    }}
                    className="flex items-center justify-center gap-1.5 rounded-lg border px-2.5 py-2 text-[11px] font-medium transition hover:opacity-80"
                    style={{ borderColor: t.border }}
                  >
                    <List className="h-3.5 w-3.5" />
                    Sumário
                  </button>
                )}
              </div>
              {document.zone === 'public' && isTauriRuntime() && (
                <button
                  type="button"
                  onClick={() => {
                    setSettingsOpen(false);
                    handleOpenExternal();
                  }}
                  className="flex w-full items-center justify-center gap-1.5 rounded-lg border px-2.5 py-2 text-[11px] font-medium transition hover:opacity-80"
                  style={{ borderColor: t.border }}
                >
                  <ExternalLink className="h-3.5 w-3.5" />
                  Abrir em visualizador externo
                </button>
              )}
            </div>
          )}
          </div>
        </>
      )}

      {/* Área principal de leitura / edição (clique no centro alterna modo foco total) */}
      <div
        ref={scrollContainerRef}
        className={`flex-1 ${
          document.format === 'EPUB'
            ? 'flex min-h-0 flex-col overflow-hidden'
            : document.format === 'PDF'
              ? 'overflow-y-auto px-1 py-2 sm:px-6 sm:py-6'
              : 'overflow-y-auto px-4 py-4 sm:py-10'
        }`}
        style={
          document.format === 'PDF' || document.format === 'EPUB'
            ? undefined
            : {
                paddingLeft: `min(${prefs.marginX}px, 5vw)`,
                paddingRight: `min(${prefs.marginX}px, 5vw)`,
              }
        }
        onClick={() => {
          const selection = window.getSelection()?.toString();
          if (selection && selection.length > 0) return;
          if (mode === 'read') {
            handleToggleChrome();
          }
        }}
      >
        <div
          className={`mx-auto w-full transition-all ${
            document.format === 'EPUB'
              ? 'flex min-h-0 flex-1 flex-col'
              : ''
          }`}
          style={{
            maxWidth: document.format === 'EPUB' ? '100%' : prefs.maxWidth,
            fontFamily: getReaderFontCss(prefs.fontFamily),
            fontSize: prefs.fontSize,
            lineHeight: prefs.lineHeight,
          }}
        >
          {mode === 'edit' && isEditable ? (
            <div className="flex flex-col gap-3">
              <div
                className={
                  splitPreview && document.format === 'MD'
                    ? 'grid grid-cols-1 gap-6 lg:grid-cols-2'
                    : ''
                }
              >
                <textarea
                  autoFocus
                  value={draft}
                  onClick={(e) => e.stopPropagation()}
                  onChange={(e) => setDraft(e.target.value)}
                  className="min-h-[65vh] w-full resize-none bg-transparent outline-none"
                  style={{
                    color: t.text,
                    fontFamily: 'JetBrains Mono, ui-monospace, monospace',
                    fontSize: Math.max(13, prefs.fontSize - 2),
                    lineHeight: prefs.lineHeight,
                  }}
                  placeholder="Escreva sua nota..."
                />
                {splitPreview && document.format === 'MD' && (
                  <div
                    className="hidden min-h-[65vh] border-l pl-6 lg:block"
                    style={{ borderColor: t.border }}
                  >
                    <Suspense fallback={null}>
                      <MarkdownNoteReader
                        content={draft}
                        textColor={t.text}
                        borderColor={t.border}
                      />
                    </Suspense>
                  </div>
                )}
              </div>
              <div
                className="flex items-center justify-end gap-3 border-t pt-2 text-[11px] tabular-nums"
                style={{ borderColor: t.border, color: t.muted }}
              >
                <span>
                  {draft.trim() ? draft.trim().split(/\s+/).length : 0} palavras
                </span>
                <span>{draft.length} caracteres</span>
              </div>
            </div>
          ) : binaryLoading || (document.format === 'EPUB' && !cfiLoaded) ? (
            <div className="py-20 text-center text-xs opacity-65">Carregando documento...</div>
          ) : binaryError ? (
            <div className="rounded-xl border border-warn/30 bg-warn-soft p-6 text-center text-xs text-warn">
              {binaryError}
            </div>
          ) : document.format === 'PDF' &&
            ((isTauriRuntime() && document.zone === 'public') || binaryData) ? (
            <Suspense
              fallback={<div className="py-20 text-center text-xs opacity-65">Carregando leitor PDF...</div>}
            >
              <PdfCanvasReader
                data={binaryData}
                fileId={document.id}
                zone={document.zone}
                sizeBytes={document.sizeBytes}
                currentPage={currentPage}
                maxWidth={prefs.maxWidth}
                rotation={pdfRotation}
                theme={prefs.theme}
                layoutMode={prefs.layoutMode}
                onLoadedPages={handleLoadedPdfPages}
                onVisiblePageChange={handlePdfVisiblePageChange}
                onFallbackRequestBytes={handlePdfFallbackRequestBytes}
                onToggleZoom={() =>
                  setPrefs((p) => ({
                    ...p,
                    maxWidth: p.maxWidth >= 1000 ? 720 : 1120,
                  }))
                }
                onSwipePage={(delta) => goToPage(currentPage + delta)}
                onPinchZoom={(ratio) =>
                  setPrefs((p) => ({
                    ...p,
                    maxWidth: Math.min(1600, Math.max(420, Math.round(p.maxWidth * ratio))),
                  }))
                }
              />
            </Suspense>
          ) : document.format === 'EPUB' && binaryData && cfiLoaded ? (
            <Suspense
              fallback={<div className="py-20 text-center text-xs opacity-65">Carregando leitor EPUB...</div>}
            >
              <EpubBookReader
                ref={epubRef}
                data={binaryData}
                initialCfi={initialCfi}
                initialChapterIndex={
                  document.currentPage && document.currentPage > 0
                    ? document.currentPage - 1
                    : undefined
                }
                layoutMode={prefs.layoutMode}
                columns={prefs.epubColumns ?? 'auto'}
                bgColor={t.bg}
                textColor={t.text}
                fontFamily={getReaderFontCss(prefs.fontFamily)}
                fontSize={prefs.fontSize}
                lineHeight={prefs.lineHeight}
                marginX={prefs.marginX}
                maxWidth={prefs.maxWidth}
                onProgress={handleEpubProgress}
                onToggleChrome={handleToggleChrome}
                onScrollTop={() => scrollContainerRef.current?.scrollTo({ top: 0, behavior: 'auto' })}
              />
            </Suspense>
          ) : document.format === 'MD' && mode === 'read' ? (
            <Suspense
              fallback={<div className="py-20 text-center text-xs opacity-65">Carregando nota...</div>}
            >
              <MarkdownNoteReader
                content={fullContent || draft || visibleText}
                textColor={t.text}
                borderColor={t.border}
              />
            </Suspense>
          ) : (document.format === 'XLSX' ||
              document.format === 'XLS' ||
              document.format === 'ODS') &&
            binaryData ? (
            <Suspense
              fallback={<div className="py-20 text-center text-xs opacity-65">Lendo planilha...</div>}
            >
              <SpreadsheetPreviewReader
                data={binaryData}
                filename={document.logicalPath || document.title}
                textColor={t.text}
                borderColor={t.border}
                panelColor={t.panel}
              />
            </Suspense>
          ) : (
            <article className="select-text whitespace-pre-line">{visibleText}</article>
          )}
        </div>
      </div>

      {/* Diálogo inline "Ir para página/capítulo" (substitui window.prompt no Android) */}
      {gotoOpen && (
        <div
          className="cerne-fade-in fixed inset-0 z-[75] flex items-center justify-center bg-black/50 p-4"
          onClick={() => setGotoOpen(false)}
        >
          <form
            className="cerne-pop w-full max-w-xs space-y-3 rounded-2xl border p-4 shadow-2xl"
            style={{ backgroundColor: t.panel, borderColor: t.border, color: t.text }}
            onClick={(e) => e.stopPropagation()}
            onSubmit={(e) => {
              e.preventDefault();
              const parsed = Number.parseInt(gotoInput.trim(), 10);
              if (Number.isFinite(parsed)) {
                const clamped = Math.max(1, Math.min(totalPages, parsed));
                if (document.format === 'EPUB' && binaryData && epubRef.current) {
                  epubRef.current.goToChapter(clamped - 1);
                } else {
                  setCurrentPage(clamped);
                  onUpdateProgress(
                    document.id,
                    Math.round((clamped / totalPages) * 100),
                    clamped,
                    totalPages,
                  );
                }
              }
              setGotoOpen(false);
            }}
          >
            <div className="text-xs font-semibold">
              Ir para {document.format === 'EPUB' ? 'capítulo' : 'página'} (1–{totalPages})
            </div>
            <input
              type="number"
              min={1}
              max={totalPages}
              autoFocus
              value={gotoInput}
              onChange={(e) => setGotoInput(e.target.value)}
              className="w-full rounded-lg border bg-transparent px-3 py-2 text-xs outline-none"
              style={{ borderColor: t.border, color: t.text }}
            />
            <div className="flex justify-end gap-2 text-xs">
              <button
                type="button"
                onClick={() => setGotoOpen(false)}
                className="rounded-lg border px-3 py-1.5"
                style={{ borderColor: t.border }}
              >
                Cancelar
              </button>
              <button
                type="submit"
                className="rounded-lg bg-accent px-3 py-1.5 font-medium text-accent-ink"
              >
                Ir
              </button>
            </div>
          </form>
        </div>
      )}

      {/* Barra inferior de progresso (oculta no modo foco total ou edição) */}
      {!isEditable && (
        <footer
          className={`${
            isEpub ? 'absolute inset-x-0 bottom-0 z-30 shadow-lg' : 'relative'
          } flex h-11 shrink-0 items-center justify-between gap-2 border-t px-3 text-xs transition-[transform,opacity] duration-200 sm:h-12 sm:gap-4 sm:px-6 ${
            chromeVisible ? 'translate-y-0 opacity-100' : 'pointer-events-none translate-y-full opacity-0'
          }`}
          style={{
            backgroundColor: t.panel,
            borderColor: t.border,
            color: t.muted,
            paddingBottom: isEpub ? 'var(--cerne-cutout-bottom, env(safe-area-inset-bottom))' : undefined,
          }}
        >
          <button
            onClick={() => goToPage(currentPage - 1)}
            disabled={currentPage <= 1}
            className="flex shrink-0 items-center gap-1 rounded px-1.5 py-1 transition hover:opacity-80 disabled:opacity-30 sm:px-2"
            aria-label="Anterior"
          >
            <ChevronLeft className="h-4 w-4" />
            <span className="hidden sm:inline">Anterior</span>
          </button>

          <div className="flex min-w-0 flex-1 items-center gap-2 sm:gap-3">
            <input
              type="range"
              min={1}
              max={totalPages}
              value={currentPage}
              onChange={(e) => goToPage(Number(e.target.value))}
              className="min-w-0 flex-1 accent-accent"
              aria-label={document.format === 'EPUB' ? 'Capítulo atual' : 'Página atual'}
            />
            <span className="shrink-0 whitespace-nowrap text-right text-[11px] tabular-nums sm:w-28 sm:text-xs">
              {document.format === 'EPUB' ? 'cap.' : 'pág.'} {currentPage}/{totalPages} ({progressPct}%)
            </span>
          </div>

          <button
            onClick={() => goToPage(currentPage + 1)}
            disabled={currentPage >= totalPages}
            className="flex shrink-0 items-center gap-1 rounded px-1.5 py-1 transition hover:opacity-80 disabled:opacity-30 sm:px-2"
            aria-label="Próxima"
          >
            <span className="hidden sm:inline">Próxima</span>
            <ChevronRight className="h-4 w-4" />
          </button>
        </footer>
      )}

      <WordLookupPopover
        text={lookupText}
        onClose={() => setLookupText(null)}
        onSaveQuote={(q, comment) => void handleSaveQuote(q, comment)}
        onCopy={(txt) => {
          void navigator.clipboard?.writeText(txt).catch(() => {});
          showReaderToast('Texto copiado!');
        }}
        themeColors={t}
      />

      {readerToast && (
        <div className="pointer-events-none fixed left-1/2 top-16 z-50 -translate-x-1/2 rounded-xl border border-surface-border bg-surface-card/98 px-4 py-2 text-xs font-medium text-ink-primary shadow-xl">
          {readerToast}
        </div>
      )}
    </div>
  );
}

function SliderRow({
  label,
  min,
  max,
  step,
  value,
  muted,
  onChange,
}: {
  label: string;
  min: number;
  max: number;
  step: number;
  value: number;
  muted: string;
  onChange: (v: number) => void;
}) {
  return (
    <label className="block space-y-1">
      <div className="flex justify-between text-[11px]" style={{ color: muted }}>
        <span>{label}</span>
      </div>
      <input
        type="range"
        min={min}
        max={max}
        step={step}
        value={value}
        onChange={(e) => onChange(Number(e.target.value))}
        className="w-full accent-accent"
      />
    </label>
  );
}
