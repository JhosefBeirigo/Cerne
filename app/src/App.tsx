import {
  BookImage,
  BookOpen,
  ChevronDown,
  ChevronRight,
  CloudOff,
  FilePlus2,
  FolderUp,
  LayoutGrid,
  List,
  Menu,
  Plus,
  RefreshCw,
  Search,
  Settings,
  Sparkles,
  Star,
  Trash2,
  Upload,
  X,
} from 'lucide-react';
import {
  Suspense,
  lazy,
  useCallback,
  useDeferredValue,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import type { ConflictResolution } from './components/ConflictModal';
import { ConfirmHost, confirmAction } from './components/ConfirmDialog';
import { ContextMenu } from './components/ContextMenu';
import { DetailPanel } from './components/DetailPanel';
import { DocumentList } from './components/DocumentList';
import type { SanitizeCoverOptions } from './components/SanitizeLibraryModal';
import { SyncProgressCard, type SyncProgressEvent } from './components/SyncProgressCard';
import { Sidebar, type NavFilter } from './components/Sidebar';
import { ToastHost, emitToast } from './components/Toast';
import { DEFAULT_AUTO_RULES, type AutoRule, type MoveSuggestion } from './lib/autoOrganize';
import { fetchBookMetadataOnline, fetchCoverAsDataUrl } from './lib/metadataEnricher';
import {
  loadSavedSettings,
  loadSavedTheme,
  parseSettings,
  parseTheme,
  type AppSettings,
} from './lib/appSettings';
import { getBrowserLocalStorageSync, getKvSetting, setKvSetting } from './lib/kvStore';
import {
  ALL_FORMATS,
  INITIAL_DOCUMENTS,
  INITIAL_FOLDERS,
  type DocFormat,
  type FolderItem,
  type LibraryDocument,
  type SyncState,
  type ThemeId,
  type Zone,
} from './lib/cerneApi';
import { invokeCommand, isTauriRuntime, listenEvent } from './lib/tauriBridge';
import { getReaderFontCss, normalizeReaderFontId } from './lib/readerFonts';
import { extractEpubCover, extractPdfCover } from './lib/coverExtractor';
import { getCoverProtocolUrl, resizeCoverDataUrl, setCachedCover } from './lib/coverCache';
import { getStackGroups, matchesStackFilter } from './lib/sidebarStacks';

const AutoOrganizeModal = lazy(() =>
  import('./components/AutoOrganizeModal').then((m) => ({ default: m.AutoOrganizeModal })),
);
const CommandPalette = lazy(() =>
  import('./components/CommandPalette').then((m) => ({ default: m.CommandPalette })),
);
const ConflictModal = lazy(() =>
  import('./components/ConflictModal').then((m) => ({ default: m.ConflictModal })),
);
const FolderManagerView = lazy(() =>
  import('./components/FolderManagerView').then((m) => ({ default: m.FolderManagerView })),
);
const HelpModal = lazy(() =>
  import('./components/HelpModal').then((m) => ({ default: m.HelpModal })),
);
const NewNoteModal = lazy(() =>
  import('./components/NewNoteModal').then((m) => ({ default: m.NewNoteModal })),
);
const OnboardingModal = lazy(() =>
  import('./components/OnboardingModal').then((m) => ({ default: m.OnboardingModal })),
);
const ReaderView = lazy(() =>
  import('./components/ReaderView').then((m) => ({ default: m.ReaderView })),
);
const SanitizeLibraryModal = lazy(() =>
  import('./components/SanitizeLibraryModal').then((m) => ({ default: m.SanitizeLibraryModal })),
);
const SettingsModal = lazy(() =>
  import('./components/SettingsModal').then((m) => ({ default: m.SettingsModal })),
);
const VaultSetupModal = lazy(() =>
  import('./components/VaultSetupModal').then((m) => ({ default: m.VaultSetupModal })),
);
const VaultUnlockModal = lazy(() =>
  import('./components/VaultUnlockModal').then((m) => ({ default: m.VaultUnlockModal })),
);

type SortBy = 'recent' | 'title' | 'progress';

interface BackendLibrarySnapshot {
  folders: { id: string; name: string; zone: Zone }[];
  documents: {
    id: string;
    zone: Zone;
    title: string;
    logical_path: string;
    folder: string;
    format: DocFormat;
    size_bytes: number;
    created_at_ms?: number;
    updated_at_ms?: number;
    reading_updated_at_ms?: number | null;
    reading_percent: number;
    current_page?: number | null;
    total_pages?: number | null;
    downloaded: boolean;
    excerpt: string;
    cover_url?: string | null;
    has_cover?: boolean;
    cover_version?: number | null;
    deleted_at?: string | null;
  }[];
}

const RECENT_OPENED_STORAGE_KEY = 'ui.recentOpened.v1';

function parseRecentOpenedMap(raw: string | null): Record<string, number> {
  if (!raw) return {};
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    const out: Record<string, number> = {};
    if (parsed && typeof parsed === 'object') {
      for (const [k, v] of Object.entries(parsed)) {
        if (typeof v === 'number' && Number.isFinite(v) && v > 0) {
          out[k] = v;
        }
      }
    }
    return out;
  } catch {
    return {};
  }
}

function loadRecentOpenedMap(): Record<string, number> {
  return parseRecentOpenedMap(getBrowserLocalStorageSync(RECENT_OPENED_STORAGE_KEY));
}

function formatUpdatedAt(ms?: number, fallback = 'Local'): string {
  if (!ms || !Number.isFinite(ms) || ms <= 0) return fallback;
  const d = new Date(ms);
  const now = new Date();
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  const hh = String(d.getHours()).padStart(2, '0');
  const mm = String(d.getMinutes()).padStart(2, '0');
  if (sameDay) return `Hoje, ${hh}:${mm}`;
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (
    d.getFullYear() === yesterday.getFullYear() &&
    d.getMonth() === yesterday.getMonth() &&
    d.getDate() === yesterday.getDate()
  ) {
    return `Ontem, ${hh}:${mm}`;
  }
  return d.toLocaleDateString('pt-BR', { day: '2-digit', month: 'short' });
}

function mapBackendDoc(
  d: BackendLibrarySnapshot['documents'][number],
  favorite: boolean,
  recentOpenedMs = 0,
): LibraryDocument {
  const createdMs = d.created_at_ms ?? d.updated_at_ms ?? 0;
  const updatedMs = d.updated_at_ms ?? createdMs;
  const displayMs = Math.max(
    recentOpenedMs,
    d.reading_updated_at_ms ?? 0,
    createdMs,
    updatedMs,
  );
  return {
    id: d.id,
    zone: d.zone,
    title: d.title,
    logicalPath: d.logical_path,
    folder: d.folder,
    format: d.format,
    sizeBytes: d.size_bytes,
    updatedAt: formatUpdatedAt(displayMs, 'Local'),
    createdAtMs: createdMs || undefined,
    updatedAtMs: updatedMs || undefined,
    readingUpdatedAtMs: d.reading_updated_at_ms ?? undefined,
    readingPercent: Math.round(d.reading_percent),
    currentPage: d.current_page ?? undefined,
    totalPages: d.total_pages ?? undefined,
    downloaded: d.downloaded,
    favorite,
    excerpt: d.excerpt,
    coverUrl: d.cover_url ?? undefined,
    hasCover: Boolean(d.has_cover || d.cover_url),
    coverVersion: d.cover_version ?? undefined,
    deletedAt: d.deleted_at ?? undefined,
  };
}

function formatFromFilename(name: string): DocFormat {
  const lower = name.toLowerCase();
  if (lower.endsWith('.pdf')) return 'PDF';
  if (lower.endsWith('.epub')) return 'EPUB';
  if (lower.endsWith('.docx')) return 'DOCX';
  if (lower.endsWith('.md')) return 'MD';
  return 'TXT';
}

export function App() {
  const [settings, setSettings] = useState<AppSettings>(loadSavedSettings);
  const [folders, setFolders] = useState<FolderItem[]>(() =>
    isTauriRuntime() ? [] : INITIAL_FOLDERS,
  );
  const [documents, setDocuments] = useState<LibraryDocument[]>(() =>
    isTauriRuntime() ? [] : INITIAL_DOCUMENTS,
  );
  const documentsRef = useRef(documents);
  documentsRef.current = documents;
  const syncProviderRef = useRef(settings.syncProvider);
  syncProviderRef.current = settings.syncProvider;
  const openingDocIdRef = useRef<string | null>(null);
  const [activeFilter, setActiveFilter] = useState<NavFilter>({ kind: 'all' });
  const [formatFilter, setFormatFilter] = useState<DocFormat | 'ALL'>('ALL');
  const [sortBy, setSortBy] = useState<SortBy>('recent');
  const [recentOpenedMap, setRecentOpenedMap] = useState<Record<string, number>>(() =>
    loadRecentOpenedMap(),
  );
  const openDocumentInReader = useCallback((docId: string) => {
    const ts = Date.now();
    setRecentOpenedMap((prev) => {
      const next = { ...prev, [docId]: ts };
      setKvSetting(RECENT_OPENED_STORAGE_KEY, JSON.stringify(next));
      return next;
    });

    const target = documentsRef.current.find((d) => d.id === docId);
    const shouldPullSyncthing =
      isTauriRuntime() &&
      (syncProviderRef.current ?? 'local') === 'syncthing' &&
      target?.zone === 'public';

    if (!shouldPullSyncthing) {
      setReaderDocId(docId);
      return;
    }

    if (openingDocIdRef.current === docId) return;
    openingDocIdRef.current = docId;

    void Promise.race([
      invokeCommand<{
        progress_updated: number;
        metadata_updated?: number;
        covers_updated?: number;
      }>('syncthing_sync_progress').catch(() => null),
      new Promise<null>((resolve) => window.setTimeout(() => resolve(null), 1_200)),
    ])
      .then(async (res) => {
        if (
          res &&
          (res.progress_updated > 0 ||
            (res.metadata_updated ?? 0) > 0 ||
            (res.covers_updated ?? 0) > 0)
        ) {
          const snap = await invokeCommand<BackendLibrarySnapshot>('list_library').catch(
            () => null,
          );
          if (snap) {
            setFolders((prev) => [
              ...snap.folders,
              ...prev.filter((f) => f.zone === 'vault'),
            ]);
            setDocuments((prev) => {
              const favMap = new Map(prev.map((p) => [p.id, Boolean(p.favorite)]));
              return [
                ...snap.documents.map((d) => mapBackendDoc(d, favMap.get(d.id) ?? false)),
                ...prev.filter((d) => d.zone === 'vault'),
              ];
            });
          }
        }
      })
      .finally(() => {
        if (openingDocIdRef.current === docId) {
          openingDocIdRef.current = null;
        }
        setReaderDocId(docId);
      });
  }, []);
  const [searchQuery, setSearchQuery] = useState('');
  const [ftsMatchIds, setFtsMatchIds] = useState<Set<string> | null>(null);
  const [viewMode, setViewMode] = useState<'list' | 'grid'>(() => loadSavedSettings().defaultView);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [readerDocId, setReaderDocId] = useState<string | null>(null);
  const [conflictDocId, setConflictDocId] = useState<string | null>(null);
  const [hasVaultHeader, setHasVaultHeader] = useState<boolean>(() => !isTauriRuntime());
  const [vaultUnlocked, setVaultUnlocked] = useState(false);
  const [vaultModalOpen, setVaultModalOpen] = useState(false);
  const [vaultSetupOpen, setVaultSetupOpen] = useState(false);
  const [newNoteOpen, setNewNoteOpen] = useState(false);
  const [autoOrgOpen, setAutoOrgOpen] = useState(false);
  const [sanitizeOpen, setSanitizeOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [onboardingOpen, setOnboardingOpen] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [mobileNavOpen, setMobileNavOpen] = useState(false);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [mobileAddOpen, setMobileAddOpen] = useState(false);
  const mobileFileInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!mobileAddOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setMobileAddOpen(false);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [mobileAddOpen]);
  const [continueOpen, setContinueOpen] = useState<boolean>(() =>
    typeof window !== 'undefined' ? window.innerWidth >= 768 : true,
  );
  const [fileDropActive, setFileDropActive] = useState(false);
  const [importProgress, setImportProgress] = useState<{
    folder_name: string;
    current: number;
    total: number;
    filename: string;
    imported: number;
    skipped: number;
  } | null>(null);
  const [coverProgress, setCoverProgress] = useState<{
    current: number;
    total: number;
    filename?: string;
    mode?: string;
  } | null>(null);
  const [syncProgress, setSyncProgress] = useState<SyncProgressEvent | null>(null);
  const syncProgressTimerRef = useRef<number | null>(null);
  const coverCancelRef = useRef(false);
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
    doc: LibraryDocument;
  } | null>(null);
  const [rules, setRules] = useState<AutoRule[]>(DEFAULT_AUTO_RULES);
  const [undoSnapshot, setUndoSnapshot] = useState<{
    folders: FolderItem[];
    documents: LibraryDocument[];
  } | null>(null);
  const [syncState, setSyncState] = useState<SyncState>('offline');
  const [theme, setTheme] = useState<ThemeId>(loadSavedTheme);
  const [settingsHydrated, setSettingsHydrated] = useState<boolean>(() => !isTauriRuntime());
  const searchRef = useRef<HTMLInputElement>(null);
  const previewBuffersRef = useRef<Map<string, ArrayBuffer>>(new Map());

  const showToast = useCallback((text: string, onUndo?: () => void) => {
    emitToast(text, onUndo);
  }, []);

  // Ouve eventos de progresso em tempo real da importação nativa de pasta.
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let unlisten: (() => void) | null = null;
    void listenEvent<{
      folder_name: string;
      current: number;
      total: number;
      filename: string;
      imported: number;
      skipped: number;
    }>('import-progress', (payload) => {
      setImportProgress(payload);
    })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});
    return () => {
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let unlisten: (() => void) | null = null;
    void listenEvent<SyncProgressEvent>('sync-progress', (payload) => {
      if (syncProgressTimerRef.current !== null) {
        window.clearTimeout(syncProgressTimerRef.current);
        syncProgressTimerRef.current = null;
      }
      setSyncProgress(payload);
      if (payload.done) {
        syncProgressTimerRef.current = window.setTimeout(() => {
          setSyncProgress(null);
          syncProgressTimerRef.current = null;
        }, 4500);
      }
    })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});
    return () => {
      unlisten?.();
      if (syncProgressTimerRef.current !== null) {
        window.clearTimeout(syncProgressTimerRef.current);
        syncProgressTimerRef.current = null;
      }
    };
  }, []);

  // Hidrata dados reais e configurações do SQLite quando rodando dentro do shell Tauri v2.
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let cancelled = false;
    void (async () => {
      try {
        const [snap, vStatus, savedTheme, savedSettings, savedFavs, savedRecent] = await Promise.all([
          invokeCommand<BackendLibrarySnapshot>('list_library'),
          invokeCommand<{ has_header: boolean; unlocked: boolean }>('vault_status'),
          invokeCommand<string | null>('get_setting', { key: 'ui.theme' }).catch(() => null),
          invokeCommand<string | null>('get_setting', { key: 'ui.settings' }).catch(() => null),
          invokeCommand<string | null>('get_setting', { key: 'ui.favorites' }).catch(() => null),
          invokeCommand<string | null>('get_setting', { key: RECENT_OPENED_STORAGE_KEY }).catch(
            () => null,
          ),
        ]);
        if (cancelled) return;
        const hydratedRecent = parseRecentOpenedMap(savedRecent);
        if (Object.keys(hydratedRecent).length > 0) {
          setRecentOpenedMap(hydratedRecent);
        }
        let favIds = new Set<string>();
        if (savedFavs) {
          try {
            const parsed = JSON.parse(savedFavs);
            if (Array.isArray(parsed)) {
              favIds = new Set(parsed.filter((x): x is string => typeof x === 'string'));
            }
          } catch {
            // ignore
          }
        }
        setFolders(snap.folders);
        setDocuments(
          snap.documents.map((d) => mapBackendDoc(d, favIds.has(d.id), hydratedRecent[d.id] ?? 0)),
        );
        setHasVaultHeader(vStatus.has_header);
        setVaultUnlocked(vStatus.unlocked);
        if (savedTheme) setTheme(parseTheme(savedTheme));
        if (savedSettings) {
          const parsed = parseSettings(savedSettings);
          setSettings(parsed);
          setViewMode(parsed.defaultView);
        }
        setSettingsHydrated(true);
      } catch {
        if (!cancelled) {
          setSettingsHydrated(true);
          showToast('Falha ao carregar biblioteca do SQLite local');
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [showToast]);

  // Busca real via SQLite FTS5 (`search_library`) quando rodando em Tauri.
  useEffect(() => {
    if (!isTauriRuntime()) {
      setFtsMatchIds(null);
      return;
    }
    const q = searchQuery.trim();
    if (!q) {
      setFtsMatchIds(null);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      void invokeCommand<{ file_id: string }[]>('search_library', { query: q })
        .then((hits) => {
          if (!cancelled) {
            setFtsMatchIds(new Set(hits.map((h) => h.file_id)));
          }
        })
        .catch(() => {
          if (!cancelled) setFtsMatchIds(new Set());
        });
    }, 150);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [searchQuery]);

  useEffect(() => {
    if (!settingsHydrated) return;
    const serialized = JSON.stringify(settings);
    if (isTauriRuntime()) {
      void invokeCommand('set_setting', { key: 'ui.settings', value: serialized }).catch(() => {});
      return;
    }
    try {
      localStorage.setItem('cerne-settings', serialized);
    } catch {
      // ignore
    }
  }, [settings, settingsHydrated]);

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
    if (!settingsHydrated) return;
    if (isTauriRuntime()) {
      void invokeCommand('set_setting', { key: 'ui.theme', value: theme }).catch(() => {});
      return;
    }
    try {
      localStorage.setItem('cerne-theme', theme);
    } catch {
      // ignore
    }
  }, [theme, settingsHydrated]);

  // Exibe o assistente de configuração inicial na primeira execução do aplicativo.
  useEffect(() => {
    if (settingsHydrated && !settings.onboardingDone) {
      setOnboardingOpen(true);
    }
  }, [settingsHydrated, settings.onboardingDone]);

  // Sincronização automática do Syncthing: ao abrir, ao voltar para o app e periodicamente.
  useEffect(() => {
    if (!settingsHydrated || !isTauriRuntime()) return;
    if ((settings.syncProvider ?? 'local') !== 'syncthing') return;
    if (settings.autoSyncOnOpen === false) return;
    let cancelled = false;
    let lastRunMs = 0;
    const isAndroidDevice = /android/i.test(navigator.userAgent);

    const applyLibrarySnapshot = () => {
      void invokeCommand<BackendLibrarySnapshot>('list_library')
        .then((snap) => {
          if (cancelled) return;
          setFolders((prev) => [
            ...snap.folders,
            ...prev.filter((f) => f.zone === 'vault'),
          ]);
          setDocuments((prev) => {
            const favMap = new Map(prev.map((p) => [p.id, Boolean(p.favorite)]));
            return [
              ...snap.documents.map((d) => mapBackendDoc(d, favMap.get(d.id) ?? false)),
              ...prev.filter((d) => d.zone === 'vault'),
            ];
          });
        })
        .catch(() => {});
    };

    const runSyncthingSync = (notifyIfEmpty = false) => {
      if (cancelled || syncInFlightRef.current) return;
      const now = Date.now();
      if (now - lastRunMs < 8_000) return;
      lastRunMs = now;
      void invokeCommand<{
        saved_dir: string | null;
        detected_dir: string | null;
        display_dir?: string | null;
      }>('syncthing_get_bundle_info')
        .then(async (info) => {
          if (cancelled || syncInFlightRef.current) return;
          const dir = info.detected_dir || info.saved_dir;
          if (!dir) return;
          syncInFlightRef.current = true;
          setSyncState('syncing');
          if (isAndroidDevice) {
            const rep = await invokeCommand<{
              processed: number;
              skipped: number;
              covers: number;
              failed: number;
              progress_updated?: number;
            } | null>('syncthing_import_bundle', { sourceDir: info.display_dir || dir });
            if (cancelled || !rep) return;
            setSyncState(rep.failed === 0 ? 'synced' : 'offline');
            const prog = rep.progress_updated ?? 0;
            if (rep.processed > 0 || rep.covers > 0 || prog > 0) {
              applyLibrarySnapshot();
              const parts: string[] = [];
              if (rep.processed > 0) parts.push(`${rep.processed} livro(s) novo(s)`);
              if (rep.covers > 0) parts.push(`${rep.covers} capa(s)`);
              if (prog > 0) parts.push(`${prog} leitura(s) atualizada(s)`);
              showToast(`Syncthing · ${parts.join(' · ')}`);
            } else if (notifyIfEmpty) {
              showToast('Syncthing · Biblioteca já está em dia');
            }
          } else {
            const rep = await invokeCommand<{
              processed: number;
              skipped: number;
              covers: number;
              failed: number;
              progress_updated?: number;
            } | null>('syncthing_export_bundle', { targetDir: dir });
            if (cancelled || !rep) return;
            setSyncState(rep.failed === 0 ? 'synced' : 'offline');
            const prog = rep.progress_updated ?? 0;
            if (rep.processed > 0 || prog > 0) {
              applyLibrarySnapshot();
              if (prog > 0) {
                showToast(`Syncthing · ${prog} progresso(s) de leitura sincronizado(s)`);
              }
            }
          }
        })
        .catch(() => {
          if (!cancelled) setSyncState('offline');
        })
        .finally(() => {
          syncInFlightRef.current = false;
        });
    };

    if (!syncthingAutoSyncedRef.current) {
      syncthingAutoSyncedRef.current = true;
      runSyncthingSync(false);
    }

    const mins = Math.max(5, Math.min(120, settings.syncIntervalMinutes || 15));
    const timer = window.setInterval(() => runSyncthingSync(false), mins * 60_000);
    const onVisibility = () => {
      if (document.visibilityState !== 'visible') return;
      if (syncInFlightRef.current) return;
      // Evita corrida: se o cooldown já venceu, roda sync completo (que inclui progresso);
      // caso contrário, faz apenas o sync leve de progresso.
      if (Date.now() - lastRunMs >= 8_000) {
        runSyncthingSync(false);
      } else {
        void invokeCommand<{
          progress_updated: number;
          metadata_updated?: number;
          covers_updated?: number;
        }>('syncthing_sync_progress')
          .then((r) => {
            if (
              !cancelled &&
              (r.progress_updated > 0 ||
                (r.metadata_updated ?? 0) > 0 ||
                (r.covers_updated ?? 0) > 0)
            ) {
              applyLibrarySnapshot();
            }
          })
          .catch(() => {});
      }
    };
    document.addEventListener('visibilitychange', onVisibility);

    return () => {
      cancelled = true;
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [
    settingsHydrated,
    settings.syncProvider,
    settings.autoSyncOnOpen,
    settings.syncIntervalMinutes,
    showToast,
  ]);

  // Sync automático em segundo plano conforme `settings.syncIntervalMinutes`.
  useEffect(() => {
    if (!settingsHydrated || !isTauriRuntime()) return;
    let cancelled = false;
    const mins = Math.max(5, Math.min(120, settings.syncIntervalMinutes || 15));
    const timer = window.setInterval(() => {
      if (cancelled || syncInFlightRef.current) return;
      void invokeCommand<{ connected: boolean }>('gdrive_status')
        .then((st) => {
          if (cancelled || !st.connected || syncInFlightRef.current) return;
          syncInFlightRef.current = true;
          void invokeCommand<{
            uploaded_count: number;
            applied_changes: number;
            conflict_count: number;
            pending_outbox: number;
            progress_updated?: number;
          }>('gdrive_sync_now')
            .then((res) => {
              if (cancelled) return;
              setSyncState(res.pending_outbox === 0 ? 'synced' : 'offline');
              if (
                res.applied_changes > 0 ||
                res.conflict_count > 0 ||
                (res.progress_updated ?? 0) > 0
              ) {
                void invokeCommand<BackendLibrarySnapshot>('list_library')
                  .then((snap) => {
                    if (cancelled) return;
                    setFolders((prev) => [
                      ...snap.folders,
                      ...prev.filter((f) => f.zone === 'vault'),
                    ]);
                    setDocuments((prev) => {
                      const favMap = new Map(prev.map((p) => [p.id, Boolean(p.favorite)]));
                      return [
                        ...snap.documents.map((d) => mapBackendDoc(d, favMap.get(d.id) ?? false)),
                        ...prev.filter((d) => d.zone === 'vault'),
                      ];
                    });
                  })
                  .catch(() => {});
              }
            })
            .catch(() => {
              if (!cancelled) setSyncState('offline');
            })
            .finally(() => {
              syncInFlightRef.current = false;
            });
        })
        .catch(() => {});
    }, mins * 60_000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [settingsHydrated, settings.syncIntervalMinutes]);

  // Aplica fonte e escala global da interface ao vivo (`rem` raiz + variável CSS `--font-ui`).
  useEffect(() => {
    const uiFontId = normalizeReaderFontId(settings.uiFontFamily ?? 'noto-sans');
    const uiSize = Math.min(
      24,
      Math.max(12, Number.isFinite(settings.uiFontSize) ? settings.uiFontSize : 16),
    );
    document.documentElement.style.fontSize = `${uiSize}px`;
    document.documentElement.style.setProperty('--font-ui', getReaderFontCss(uiFontId));
  }, [settings.uiFontFamily, settings.uiFontSize]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'F1') {
        e.preventDefault();
        setHelpOpen((o) => !o);
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        if (readerDocId || vaultModalOpen || vaultSetupOpen) return;
        e.preventDefault();
        setPaletteOpen((open) => !open);
      }
      if (
        e.key === 'Escape' &&
        !paletteOpen &&
        !readerDocId &&
        !conflictDocId &&
        !settingsOpen &&
        !helpOpen &&
        !autoOrgOpen &&
        !newNoteOpen &&
        !vaultModalOpen &&
        !vaultSetupOpen
      ) {
        if (mobileNavOpen) {
          setMobileNavOpen(false);
        } else {
          setSelectedId(null);
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    paletteOpen,
    readerDocId,
    conflictDocId,
    settingsOpen,
    helpOpen,
    autoOrgOpen,
    sanitizeOpen,
    newNoteOpen,
    vaultModalOpen,
    vaultSetupOpen,
    mobileNavOpen,
  ]);

  // Suporte ao gesto/botão Voltar do Android: fecha o overlay do topo antes de sair do app.
  const hasOverlayOpen = Boolean(
    readerDocId ||
      paletteOpen ||
      settingsOpen ||
      helpOpen ||
      autoOrgOpen ||
      sanitizeOpen ||
      newNoteOpen ||
      conflictDocId ||
      vaultModalOpen ||
      vaultSetupOpen ||
      onboardingOpen ||
      contextMenu ||
      mobileNavOpen ||
      selectedId,
  );
  const backSentinelRef = useRef(false);
  useEffect(() => {
    if (hasOverlayOpen && !backSentinelRef.current) {
      window.history.pushState({ cerneOverlay: true }, '');
      backSentinelRef.current = true;
    } else if (!hasOverlayOpen && backSentinelRef.current) {
      backSentinelRef.current = false;
    }
  }, [hasOverlayOpen]);

  useEffect(() => {
    const onPopState = () => {
      if (!hasOverlayOpen) return;
      backSentinelRef.current = false;
      if (contextMenu) setContextMenu(null);
      else if (paletteOpen) setPaletteOpen(false);
      else if (helpOpen) setHelpOpen(false);
      else if (settingsOpen) setSettingsOpen(false);
      else if (autoOrgOpen) setAutoOrgOpen(false);
      else if (sanitizeOpen) setSanitizeOpen(false);
      else if (newNoteOpen) setNewNoteOpen(false);
      else if (conflictDocId) setConflictDocId(null);
      else if (vaultSetupOpen) setVaultSetupOpen(false);
      else if (vaultModalOpen) setVaultModalOpen(false);
      else if (onboardingOpen) setOnboardingOpen(false);
      else if (readerDocId) setReaderDocId(null);
      else if (mobileNavOpen) setMobileNavOpen(false);
      else if (selectedId) setSelectedId(null);
    };
    window.addEventListener('popstate', onPopState);
    return () => window.removeEventListener('popstate', onPopState);
  }, [
    hasOverlayOpen,
    contextMenu,
    paletteOpen,
    helpOpen,
    settingsOpen,
    autoOrgOpen,
    sanitizeOpen,
    newNoteOpen,
    conflictDocId,
    vaultSetupOpen,
    vaultModalOpen,
    onboardingOpen,
    readerDocId,
    mobileNavOpen,
    selectedId,
  ]);

  const continueReadingDocs = useMemo(
    () =>
      documents
        .filter(
          (d) =>
            d.zone === 'public' &&
            !d.deletedAt &&
            d.format !== 'PDF' &&
            d.readingPercent > 0 &&
            d.readingPercent < 100,
        )
        .slice(0, 3),
    [documents],
  );

  const deferredSearchQuery = useDeferredValue(searchQuery);

  const filteredDocuments = useMemo(() => {
    const q = deferredSearchQuery.trim().toLowerCase();
    const list = documents.filter((doc) => {
      if (doc.zone === 'vault' && !vaultUnlocked) return false;

      if (activeFilter.kind === 'trash') {
        if (!doc.deletedAt) return false;
      } else {
        if (doc.deletedAt) return false;
        if (formatFilter !== 'ALL' && doc.format !== formatFilter) return false;
        if (activeFilter.kind === 'all' && doc.zone !== 'public') return false;
        if (activeFilter.kind === 'recent' && doc.zone !== 'public') return false;
        if (activeFilter.kind === 'favorites' && !doc.favorite) return false;
        if (activeFilter.kind === 'conflicts' && !doc.conflict) return false;
        if (activeFilter.kind === 'folder' && doc.folder !== activeFilter.folderId) return false;
        if (
          activeFilter.kind === 'stack' &&
          !matchesStackFilter(
            doc,
            settings.stacksPreset ?? 'detailed',
            folders,
            activeFilter.groupId,
            activeFilter.childId,
          )
        ) {
          return false;
        }
        if (activeFilter.kind === 'format') {
          if (doc.zone !== 'public') return false;
          if (activeFilter.format === 'XLSX') {
            if (!['XLSX', 'ODS', 'XLS'].includes(doc.format)) return false;
          } else if (activeFilter.format === 'DOCX') {
            if (!['DOCX', 'ODT', 'HTML'].includes(doc.format)) return false;
          } else if (activeFilter.format === 'MD') {
            if (!['MD', 'TXT'].includes(doc.format)) return false;
          } else if (doc.format !== activeFilter.format) {
            return false;
          }
        }
      }

      if (!q) return true;
      if (ftsMatchIds !== null && doc.zone === 'public') {
        return ftsMatchIds.has(doc.id);
      }
      return (
        doc.title.toLowerCase().includes(q) ||
        (doc.author?.toLowerCase().includes(q) ?? false) ||
        doc.logicalPath.toLowerCase().includes(q) ||
        doc.excerpt.toLowerCase().includes(q)
      );
    });

    if (activeFilter.kind !== 'recent' && sortBy === 'title') {
      return [...list].sort((a, b) => a.title.localeCompare(b.title, 'pt-BR'));
    }
    if (activeFilter.kind !== 'recent' && sortBy === 'progress') {
      return [...list].sort((a, b) => b.readingPercent - a.readingPercent);
    }
    // Ordena "Mais recentes" pela atividade real mais recente: abertura/leitura OU data de
    // importação (`createdAtMs`), sem deixar renomeações/sanitizações em lote bagunçarem a ordem.
    const recentActivityTs = (d: LibraryDocument) =>
      Math.max(
        recentOpenedMap[d.id] ?? 0,
        d.readingUpdatedAtMs ?? 0,
        d.createdAtMs ?? 0,
      );
    return [...list].sort((a, b) => {
      const aTs = recentActivityTs(a);
      const bTs = recentActivityTs(b);
      if (bTs !== aTs) return bTs - aTs;
      const mtimeDiff = (b.updatedAtMs ?? 0) - (a.updatedAtMs ?? 0);
      if (mtimeDiff !== 0) return mtimeDiff;
      return a.title.localeCompare(b.title, 'pt-BR');
    });
  }, [
    documents,
    activeFilter,
    formatFilter,
    sortBy,
    deferredSearchQuery,
    vaultUnlocked,
    ftsMatchIds,
    folders,
    settings.stacksPreset,
    recentOpenedMap,
  ]);

  const selectedDoc = useMemo(
    () => filteredDocuments.find((d) => d.id === selectedId) ?? null,
    [filteredDocuments, selectedId],
  );

  const isNotesActiveView = useMemo(
    () =>
      (activeFilter.kind === 'format' && activeFilter.format === 'MD') ||
      (activeFilter.kind === 'stack' &&
        (activeFilter.groupId === 'notas' ||
          activeFilter.childId === 'notas' ||
          activeFilter.childId === 'citacoes')) ||
      (activeFilter.kind === 'folder' &&
        /^(notas|citações|citacoes)$/i.test(
          folders.find((f) => f.id === activeFilter.folderId)?.name ?? '',
        )),
    [activeFilter, folders],
  );
  const effectiveViewMode: 'list' | 'grid' = isNotesActiveView ? 'list' : viewMode;

  const conflictDoc = useMemo(
    () =>
      documents.find(
        (d) => d.id === conflictDocId && (d.zone === 'public' || vaultUnlocked),
      ) ?? null,
    [documents, conflictDocId, vaultUnlocked],
  );

  const heading = useMemo(() => {
    switch (activeFilter.kind) {
      case 'all':
        return 'Biblioteca';
      case 'recent':
        return 'Recentes';
      case 'favorites':
        return 'Favoritos';
      case 'conflicts':
        return 'Conflitos';
      case 'trash':
        return 'Lixeira (90 dias)';
      case 'format':
        return activeFilter.format;
      case 'stack': {
        const g = getStackGroups(settings.stacksPreset ?? 'detailed').find(
          (item) => item.id === activeFilter.groupId,
        );
        if (!g) return 'Pilhas';
        if (!activeFilter.childId) return g.label;
        const c = g.children.find((item) => item.id === activeFilter.childId);
        return c ? `${g.label} / ${c.label}` : g.label;
      }
      case 'folder':
        return folders.find((f) => f.id === activeFilter.folderId)?.name ?? 'Pasta';
    }
  }, [activeFilter, folders, settings.stacksPreset]);

  const hydrateVault = useCallback(async () => {
    if (!isTauriRuntime()) return;
    try {
      const vsnap = await invokeCommand<BackendLibrarySnapshot>('vault_list');
      setFolders((prev) => [...prev.filter((f) => f.zone !== 'vault'), ...vsnap.folders]);
      setDocuments((prev) => [
        ...prev.filter((d) => d.zone !== 'vault'),
        ...vsnap.documents.map((d) => ({
          id: d.id,
          zone: 'vault' as const,
          title: d.title,
          logicalPath: d.logical_path,
          folder: d.folder,
          format: d.format,
          sizeBytes: d.size_bytes,
          updatedAt: 'Cifrado',
          readingPercent: 0,
          downloaded: true,
          excerpt: '',
        })),
      ]);
      if (vsnap.folders[0]) {
        setActiveFilter({ kind: 'folder', folderId: vsnap.folders[0].id });
      }
    } catch {
      showToast('Não foi possível carregar o catálogo cifrado do Cofre');
    }
  }, [showToast]);

  const handleLockVault = () => {
    if (isTauriRuntime()) {
      void invokeCommand('vault_lock').catch(() => {});
      // Remove da RAM todos os metadados/documentos do Cofre ao trancar.
      setDocuments((prev) => prev.filter((d) => d.zone !== 'vault'));
      setFolders((prev) => prev.filter((f) => f.zone !== 'vault'));
    }
    previewBuffersRef.current.clear();
    setSearchQuery('');
    setFtsMatchIds(null);
    setVaultUnlocked(false);
    setNewNoteOpen(false);
    setReaderDocId(null);
    setConflictDocId(null);
    setContextMenu(null);
    setSelectedId(null);
    setUndoSnapshot(null);
    if (
      activeFilter.kind === 'folder' &&
      folders.find((f) => f.id === activeFilter.folderId)?.zone === 'vault'
    ) {
      setActiveFilter({ kind: 'all' });
    }
    showToast('Cofre E2EE trancado');
  };

  // Sincroniza auto-lock por inatividade do backend (5 min) limpando a RAM do React.
  useEffect(() => {
    if (!vaultUnlocked || !isTauriRuntime()) return;
    let cancelled = false;
    const timer = window.setInterval(() => {
      void invokeCommand<{ has_header: boolean; unlocked: boolean }>('vault_status')
        .then((status) => {
          if (cancelled || status.unlocked) return;
          setDocuments((prev) => prev.filter((d) => d.zone !== 'vault'));
          setFolders((prev) => prev.filter((f) => f.zone !== 'vault'));
          previewBuffersRef.current.clear();
          setSearchQuery('');
          setFtsMatchIds(null);
          setVaultUnlocked(false);
          setNewNoteOpen(false);
          setReaderDocId(null);
          setConflictDocId(null);
          setContextMenu(null);
          setSelectedId(null);
          setUndoSnapshot(null);
          setActiveFilter((cur) => {
            if (cur.kind !== 'folder') return cur;
            const f = folders.find((item) => item.id === cur.folderId);
            return f?.zone === 'vault' ? { kind: 'all' } : cur;
          });
          showToast('Cofre E2EE trancado automaticamente por inatividade');
        })
        .catch(() => {});
    }, 30_000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [vaultUnlocked, showToast, folders]);

  const handleOpenVaultAction = () => {
    if (!hasVaultHeader) {
      setVaultSetupOpen(true);
    } else {
      setVaultModalOpen(true);
    }
  };

  const handleCreateFolder = (zone: Zone) => {
    const name = window.prompt(
      zone === 'vault' ? 'Nome da nova pasta no Cofre:' : 'Nome da nova pasta:',
    );
    const trimmed = name?.trim();
    if (!trimmed) return;
    if (isTauriRuntime() && zone === 'public') {
      void invokeCommand<{ id: string; name: string; zone: Zone }>('create_folder', {
        name: trimmed,
      })
        .then((created) => {
          setFolders((prev) => [...prev, created]);
          setActiveFilter({ kind: 'folder', folderId: created.id });
          showToast(`Pasta "${created.name}" criada`);
        })
        .catch(() => showToast('Não foi possível criar a pasta'));
      return;
    }
    const id = `${zone}-${Date.now()}`;
    setFolders((prev) => [...prev, { id, name: trimmed, zone }]);
    setActiveFilter({ kind: 'folder', folderId: id });
    showToast(`Pasta "${trimmed}" criada`);
  };

  const handleRenameFolder = (id: string, name: string) => {
    const folder = folders.find((f) => f.id === id);
    if (!folder) return;
    const applyRename = () => {
      setFolders((prev) => prev.map((f) => (f.id === id ? { ...f, name } : f)));
      setDocuments((prev) =>
        prev.map((d) => {
          if (d.folder !== id) return d;
          const filename = d.logicalPath.split('/').pop() ?? d.logicalPath;
          return { ...d, logicalPath: `${name}/${filename}` };
        }),
      );
      showToast(`Pasta renomeada para "${name}"`);
    };
    if (isTauriRuntime() && folder.zone === 'public') {
      void invokeCommand('rename_folder', { folderId: id, name })
        .then(applyRename)
        .catch(() => showToast('Não foi possível renomear a pasta no banco'));
      return;
    }
    applyRename();
  };

  const handleDeleteFolder = (id: string) => {
    const target = folders.find((f) => f.id === id);
    if (!target) return;
    if (isTauriRuntime() && target.zone === 'public') {
      void invokeCommand('delete_folder', { folderId: id })
        .then(() => {
          setFolders((prev) => prev.filter((f) => f.id !== id));
          setDocuments((prev) => prev.filter((d) => d.folder !== id));
          if (activeFilter.kind === 'folder' && activeFilter.folderId === id) {
            setActiveFilter({ kind: 'all' });
          }
          showToast(`Pasta "${target.name}" e seus itens excluídos`);
        })
        .catch(() => showToast('Não foi possível excluir a pasta'));
      return;
    }
    setFolders((prev) => prev.filter((f) => f.id !== id));
    setDocuments((prev) =>
      prev.map((d) => (d.folder === id ? { ...d, deletedAt: 'Hoje' } : d)),
    );
    if (activeFilter.kind === 'folder' && activeFilter.folderId === id) {
      setActiveFilter({ kind: 'all' });
    }
    showToast(`Pasta "${target.name}" excluída (itens enviados à Lixeira)`);
  };

  const handleMoveDocument = (docId: string, folderId: string) => {
    const doc = documents.find((d) => d.id === docId);
    const target = folders.find((f) => f.id === folderId);
    if (!doc || !target) return;
    // Isolamento estrito: nunca cruzar fronteira Pública <-> Cofre por drag-and-drop!
    if (doc.zone !== target.zone) {
      showToast('Não é permitido mover arquivos entre a Zona Pública e o Cofre E2EE');
      return;
    }
    const applyMove = () => {
      setDocuments((prev) =>
        prev.map((d) => {
          if (d.id !== docId) return d;
          const filename = d.logicalPath.split('/').pop() ?? d.logicalPath;
          return {
            ...d,
            folder: folderId,
            logicalPath: `${target.name}/${filename}`,
          };
        }),
      );
      showToast(`Movido para "${target.name}"`);
    };
    if (isTauriRuntime() && target.zone === 'public') {
      void invokeCommand('move_document', { fileId: docId, targetFolderId: folderId })
        .then(() => {
          applyMove();
          scheduleSyncthingProgressPush(false);
        })
        .catch(() => showToast('Não foi possível mover o arquivo no banco'));
      return;
    }
    applyMove();
  };

  const handleRenameDocument = (docId: string, directTitle?: string) => {
    const doc = documents.find((d) => d.id === docId);
    if (!doc) return;
    const next = (directTitle ?? window.prompt('Novo título:', doc.title))?.trim();
    if (!next) return;
    if (isTauriRuntime() && doc.zone === 'public') {
      const ext = doc.logicalPath.includes('.') ? doc.logicalPath.split('.').pop() : '';
      const nextFilename = ext && !next.endsWith(`.${ext}`) ? `${next}.${ext}` : next;
      void invokeCommand<string>('rename_document', { fileId: docId, title: nextFilename })
        .then((newRel) => {
          setDocuments((prev) =>
            prev.map((d) => (d.id === docId ? { ...d, title: next, logicalPath: newRel } : d)),
          );
          scheduleSyncthingProgressPush(false);
          if (!directTitle) showToast(`Renomeado para "${next}"`);
        })
        .catch(() => showToast('Não foi possível renomear o documento'));
      return;
    }
    setDocuments((prev) => prev.map((d) => (d.id === docId ? { ...d, title: next } : d)));
    if (!directTitle) showToast(`Renomeado para "${next}"`);
  };

  const handleDeleteDocument = (docId: string) => {
    const doc = documents.find((d) => d.id === docId);
    if (!doc) return;
    if (isTauriRuntime() && doc.zone === 'vault') {
      void invokeCommand('vault_delete_entry', { entryId: docId })
        .then(() => {
          setDocuments((prev) => prev.filter((d) => d.id !== docId));
          if (selectedId === docId) setSelectedId(null);
          showToast(`"${doc.title}" removido do Cofre E2EE`);
        })
        .catch(() => showToast('Não foi possível remover o item do Cofre'));
      return;
    }
    if (doc.deletedAt) {
      // Exclusão permanente a partir da Lixeira.
      const finishPurge = () => {
        setDocuments((prev) => prev.filter((d) => d.id !== docId));
        if (selectedId === docId) setSelectedId(null);
        showToast(`"${doc.title}" excluído permanentemente`);
      };
      if (isTauriRuntime() && doc.zone === 'public') {
        void invokeCommand('delete_document', { fileId: docId })
          .then(finishPurge)
          .catch(() => showToast('Não foi possível excluir o documento permanentemente'));
        return;
      }
      finishPurge();
      return;
    }
    // Soft delete -> Lixeira (com desfazer).
    const applyTrash = () => {
      setDocuments((prev) =>
        prev.map((d) => (d.id === docId ? { ...d, deletedAt: 'Hoje' } : d)),
      );
      if (selectedId === docId) setSelectedId(null);
      showToast(`"${doc.title}" movido para a Lixeira`, () => {
        handleRestoreDocument(docId);
      });
    };
    if (isTauriRuntime() && doc.zone === 'public') {
      void invokeCommand<boolean>('trash_document', { fileId: docId })
        .then((ok) => {
          if (ok) applyTrash();
          else showToast('Documento não encontrado');
        })
        .catch(() => showToast('Não foi possível mover para a Lixeira'));
      return;
    }
    applyTrash();
  };

  const handleRestoreDocument = (docId: string) => {
    const doc = documents.find((d) => d.id === docId);
    const applyRestore = () => {
      setDocuments((prev) =>
        prev.map((d) => (d.id === docId ? { ...d, deletedAt: undefined } : d)),
      );
      if (doc) showToast(`"${doc.title}" restaurado`);
    };
    if (isTauriRuntime() && doc?.zone === 'public') {
      void invokeCommand<boolean>('restore_document', { fileId: docId })
        .then((ok) => {
          if (ok) applyRestore();
          else showToast('Não foi possível restaurar o documento');
        })
        .catch(() => showToast('Não foi possível restaurar o documento'));
      return;
    }
    applyRestore();
  };

  const handleEmptyTrash = () => {
    const trashedDocs = documents.filter(
      (d) => d.deletedAt && (d.zone === 'public' || vaultUnlocked),
    );
    if (trashedDocs.length === 0) return;
    void confirmAction({
      title: 'Esvaziar lixeira',
      message: `Esvaziar ${trashedDocs.length} item(ns) da Lixeira permanentemente? Esta ação não pode ser desfeita.`,
      confirmLabel: 'Esvaziar',
      destructive: true,
    }).then((confirmed) => {
      if (!confirmed) return;
      if (isTauriRuntime()) {
        const publicTrashed = trashedDocs.filter((d) => d.zone === 'public');
        void Promise.allSettled(
          publicTrashed.map((doc) =>
            invokeCommand('delete_document', { fileId: doc.id }).then(() => doc.id),
          ),
        ).then((results) => {
          const deletedIds = new Set<string>();
          let failed = 0;
          for (const r of results) {
            if (r.status === 'fulfilled') deletedIds.add(r.value);
            else failed++;
          }
          setDocuments((prev) => prev.filter((d) => !deletedIds.has(d.id)));
          setSelectedId(null);
          showToast(
            failed > 0
              ? `${deletedIds.size} removidos; ${failed} falharam`
              : 'Lixeira esvaziada',
          );
        });
        return;
      }
      const idSet = new Set(trashedDocs.map((d) => d.id));
      setDocuments((prev) => prev.filter((d) => !idSet.has(d.id)));
      setSelectedId(null);
      showToast('Lixeira esvaziada');
    });
  };

  const handleResolveConflict = (docId: string, resolution: ConflictResolution) => {
    const doc = documents.find((d) => d.id === docId);
    if (!doc) return;
    if (resolution === 'keep_both') {
      const conflictPath = /\.[^./]+$/.test(doc.logicalPath)
        ? doc.logicalPath.replace(/(\.[^./]+)$/, ' (conflito-remoto)$1')
        : `${doc.logicalPath} (conflito-remoto)`;
      const copy: LibraryDocument = {
        ...doc,
        id: `conf-${Date.now()}`,
        title: `${doc.title} (versão remota)`,
        logicalPath: conflictPath,
        conflict: undefined,
        conflictRemoteExcerpt: undefined,
        excerpt: doc.conflictRemoteExcerpt ?? doc.excerpt,
      };
      setDocuments((prev) => [
        copy,
        ...prev.map((d) =>
          d.id === docId ? { ...d, conflict: undefined, conflictRemoteExcerpt: undefined } : d,
        ),
      ]);
      showToast('Ambas as versões foram preservadas');
      return;
    }
    setDocuments((prev) =>
      prev.map((d) => {
        if (d.id !== docId) return d;
        return {
          ...d,
          conflict: undefined,
          excerpt:
            resolution === 'keep_remote' && d.conflictRemoteExcerpt
              ? d.conflictRemoteExcerpt
              : d.excerpt,
          conflictRemoteExcerpt: undefined,
        };
      }),
    );
    showToast(
      resolution === 'keep_local'
        ? 'Conflito resolvido (versão local mantida)'
        : 'Conflito resolvido (versão remota mantida)',
    );
    const remainingConflicts = documents.filter((d) => d.id !== docId && d.conflict && !d.deletedAt);
    if (activeFilter.kind === 'conflicts' && remainingConflicts.length === 0) {
      setActiveFilter({ kind: 'all' });
    }
  };

  const handleImportFiles = (fileList: FileList | File[], explicitFolder?: FolderItem) => {
    const activeFolder =
      activeFilter.kind === 'folder'
        ? folders.find((f) => f.id === activeFilter.folderId)
        : undefined;
    const targetFolder =
      explicitFolder ??
      (activeFolder && (activeFolder.zone === 'public' || vaultUnlocked) ? activeFolder : undefined) ??
      folders.find((f) => f.zone === 'public');
    if (!targetFolder) {
      showToast('Crie uma pasta na Biblioteca antes de importar arquivos');
      return;
    }

    const filesArr = Array.from(fileList);
    if (filesArr.length === 0) return;
    if (isTauriRuntime() && targetFolder.zone === 'public') {
      void (async () => {
        const added: LibraryDocument[] = [];
        let failed = 0;
        setImportProgress({
          folder_name: targetFolder.name,
          current: 0,
          total: filesArr.length,
          imported: 0,
          skipped: 0,
          filename: filesArr[0]?.name ?? '',
        });
        for (let idx = 0; idx < filesArr.length; idx++) {
          const file = filesArr[idx];
          setImportProgress({
            folder_name: targetFolder.name,
            current: idx + 1,
            total: filesArr.length,
            imported: added.length,
            skipped: failed,
            filename: file.name,
          });
          if (file.size > 64 * 1024 * 1024) {
            failed++;
            continue;
          }
          try {
            // Envio em chunks de 512 KB (base64) evita criar um Array JS de 50M+ inteiros
            // e evita travamentos/GCs de 200MB+ no JavaBridge do Android.
            const CHUNK_SIZE = 512 * 1024;
            const uploadId = await invokeCommand<string>('import_file_init');
            try {
              for (let offset = 0; offset < file.size; offset += CHUNK_SIZE) {
                const sliceBuf = await file.slice(offset, offset + CHUNK_SIZE).arrayBuffer();
                const bytes = new Uint8Array(sliceBuf);
                let binary = '';
                const step = 0x8000;
                for (let i = 0; i < bytes.length; i += step) {
                  binary += String.fromCharCode(...bytes.subarray(i, i + step));
                }
                const chunkB64 = btoa(binary);
                await invokeCommand('import_file_chunk', {
                  uploadId,
                  chunkB64,
                });
                const pctInFile = Math.min(99, Math.round(((offset + bytes.length) / Math.max(1, file.size)) * 100));
                setImportProgress({
                  folder_name: targetFolder.name,
                  current: idx + 1,
                  total: filesArr.length,
                  imported: added.length,
                  skipped: failed,
                  filename: `${file.name} (${pctInFile}%)`,
                });
              }
            } catch (chunkErr) {
              void invokeCommand('import_file_abort', { uploadId }).catch(() => {});
              throw chunkErr;
            }
            const created = await invokeCommand<BackendLibrarySnapshot['documents'][number]>(
              'import_file_commit',
              {
                uploadId,
                filename: file.name,
                folderId: targetFolder.id,
              },
            );
            const importedNow = created.created_at_ms ?? created.updated_at_ms ?? Date.now();
            added.push({
              id: created.id,
              zone: created.zone,
              title: created.title,
              logicalPath: created.logical_path,
              folder: created.folder,
              format: created.format,
              sizeBytes: created.size_bytes,
              updatedAt: 'Agora',
              createdAtMs: importedNow,
              updatedAtMs: created.updated_at_ms ?? importedNow,
              readingPercent: 0,
              downloaded: true,
              excerpt: created.excerpt,
            });
            // Extrai capa automaticamente apenas para arquivos menores (<= 20 MB) para não estourar RAM no Android.
            if ((created.format === 'PDF' || created.format === 'EPUB') && file.size <= 20 * 1024 * 1024) {
              void file
                .arrayBuffer()
                .then((buf) =>
                  (created.format === 'PDF' ? extractPdfCover(buf) : extractEpubCover(buf)).then(
                    (coverUrl) => {
                      if (!coverUrl) return;
                      void resizeCoverDataUrl(coverUrl).then((compactCover) =>
                        invokeCommand('save_cover', {
                          fileId: created.id,
                          coverDataUrl: compactCover,
                        })
                          .then(() => {
                            const coverVersion = Date.now();
                            setCachedCover(created.id, compactCover);
                            setDocuments((prev) =>
                              prev.map((d) =>
                                d.id === created.id
                                  ? { ...d, hasCover: true, coverVersion }
                                  : d,
                              ),
                            );
                          })
                          .catch(() => {}),
                      );
                    },
                  ),
                )
                .catch(() => {});
            }
          } catch {
            failed++;
          }
        }
        setImportProgress(null);
        if (added.length > 0) {
          setDocuments((prev) => [...added, ...prev]);
          setSelectedId(added[0].id);
        }
        if (failed > 0) {
          showToast(`${added.length} importado(s); ${failed} falharam`);
        } else if (added.length > 0) {
          showToast(
            added.length === 1
              ? `"${added[0].title}" importado e indexado`
              : `${added.length} arquivos importados e indexados`,
          );
        }
      })();
      return;
    }

    if (isTauriRuntime() && targetFolder.zone === 'vault') {
      void (async () => {
        const added: LibraryDocument[] = [];
        let failed = 0;
        setImportProgress({
          folder_name: targetFolder.name,
          current: 0,
          total: filesArr.length,
          imported: 0,
          skipped: 0,
          filename: filesArr[0]?.name ?? '',
        });
        for (let idx = 0; idx < filesArr.length; idx++) {
          const file = filesArr[idx];
          setImportProgress({
            folder_name: targetFolder.name,
            current: idx + 1,
            total: filesArr.length,
            imported: added.length,
            skipped: failed,
            filename: file.name,
          });
          if (file.size > 64 * 1024 * 1024) {
            failed++;
            continue;
          }
          try {
            const CHUNK_SIZE = 512 * 1024;
            const uploadId = await invokeCommand<string>('import_file_init');
            try {
              for (let offset = 0; offset < file.size; offset += CHUNK_SIZE) {
                const sliceBuf = await file.slice(offset, offset + CHUNK_SIZE).arrayBuffer();
                const bytes = new Uint8Array(sliceBuf);
                let binary = '';
                const step = 0x8000;
                for (let i = 0; i < bytes.length; i += step) {
                  binary += String.fromCharCode(...bytes.subarray(i, i + step));
                }
                const chunkB64 = btoa(binary);
                await invokeCommand('import_file_chunk', { uploadId, chunkB64 });
                const pctInFile = Math.min(99, Math.round(((offset + bytes.length) / Math.max(1, file.size)) * 100));
                setImportProgress({
                  folder_name: targetFolder.name,
                  current: idx + 1,
                  total: filesArr.length,
                  imported: added.length,
                  skipped: failed,
                  filename: `${file.name} (${pctInFile}%)`,
                });
              }
            } catch (chunkErr) {
              void invokeCommand('import_file_abort', { uploadId }).catch(() => {});
              throw chunkErr;
            }
            const created = await invokeCommand<BackendLibrarySnapshot['documents'][number]>(
              'vault_put_file_commit',
              {
                uploadId,
                logicalPath: `${targetFolder.name}/${file.name}`,
              },
            );
            added.push({
              id: created.id,
              zone: 'vault',
              title: created.title,
              logicalPath: created.logical_path,
              folder: created.folder,
              format: created.format,
              sizeBytes: created.size_bytes,
              updatedAt: 'Cifrado',
              readingPercent: 0,
              downloaded: true,
              excerpt: '',
            });
          } catch {
            failed++;
          }
        }
        setImportProgress(null);
        if (added.length > 0) {
          setDocuments((prev) => [...added, ...prev]);
          setSelectedId(added[0].id);
        }
        showToast(
          failed > 0
            ? `${added.length} cifrado(s) no Cofre; ${failed} falharam`
            : `${added.length} arquivo(s) cifrado(s) no Cofre E2EE`,
        );
      })();
      return;
    }

    const imported: LibraryDocument[] = filesArr.map((file, idx) => {
      const format = formatFromFilename(file.name);
      const title = file.name.replace(/\.[^.]+$/, '');
      const id = `imp-${Date.now()}-${idx}`;
      if (format === 'PDF' || format === 'EPUB') {
        void file
          .arrayBuffer()
          .then((buf) => {
            previewBuffersRef.current.set(id, buf);
          })
          .catch(() => {});
      }
      const importedNow = Date.now();
      return {
        id,
        zone: targetFolder.zone,
        title,
        logicalPath: `${targetFolder.name}/${file.name}`,
        folder: targetFolder.id,
        format,
        sizeBytes: file.size,
        updatedAt: 'Agora',
        createdAtMs: importedNow,
        updatedAtMs: importedNow,
        readingPercent: 0,
        downloaded: true,
        excerpt: `Arquivo importado localmente (${file.name}).`,
      };
    });
    setDocuments((prev) => [...imported, ...prev]);
    if (imported[0]) setSelectedId(imported[0].id);
    showToast(
      imported.length === 1
        ? `"${imported[0].title}" importado`
        : `${imported.length} arquivos importados`,
    );
  };

  const handleCreateNote = async (payload: {
    title: string;
    content: string;
    folderId: string;
    zone: Zone;
  }): Promise<boolean> => {
    if (isTauriRuntime() && payload.zone === 'public') {
      try {
        const created = await invokeCommand<BackendLibrarySnapshot['documents'][number]>(
          'create_note',
          {
            title: payload.title,
            content: payload.content,
            folderId: payload.folderId,
          },
        );
        const createdNow = created.created_at_ms ?? created.updated_at_ms ?? Date.now();
        const newDoc: LibraryDocument = {
          id: created.id,
          zone: created.zone,
          title: created.title,
          logicalPath: created.logical_path,
          folder: created.folder,
          format: created.format,
          sizeBytes: created.size_bytes,
          updatedAt: 'Agora',
          createdAtMs: createdNow,
          updatedAtMs: created.updated_at_ms ?? createdNow,
          readingPercent: 0,
          downloaded: true,
          excerpt: payload.content,
        };
        setDocuments((prev) => [newDoc, ...prev]);
        setActiveFilter({ kind: 'folder', folderId: payload.folderId });
        setSelectedId(newDoc.id);
        showToast(`Nota "${newDoc.title}" salva no library.db`);
        return true;
      } catch {
        showToast('Não foi possível salvar a nota');
        return false;
      }
    }

    if (isTauriRuntime() && payload.zone === 'vault') {
      const folderName = folders.find((f) => f.id === payload.folderId)?.name ?? 'Cofre';
      const filename = payload.title.toLowerCase().endsWith('.md')
        ? payload.title
        : `${payload.title}.md`;
      try {
        const bytes = Array.from(new TextEncoder().encode(payload.content));
        const created = await invokeCommand<BackendLibrarySnapshot['documents'][number]>(
          'vault_put_file',
          {
            logicalPath: `${folderName}/${filename}`,
            bytes,
          },
        );
        const newDoc: LibraryDocument = {
          id: created.id,
          zone: 'vault',
          title: created.title,
          logicalPath: created.logical_path,
          folder: created.folder,
          format: created.format,
          sizeBytes: created.size_bytes,
          updatedAt: 'Cifrado',
          readingPercent: 0,
          downloaded: true,
          excerpt: payload.content,
        };
        setDocuments((prev) => [newDoc, ...prev]);
        setActiveFilter({ kind: 'folder', folderId: created.folder });
        setSelectedId(newDoc.id);
        showToast(`Nota "${newDoc.title}" cifrada no Cofre E2EE`);
        return true;
      } catch {
        showToast('Não foi possível cifrar a nota no Cofre');
        return false;
      }
    }

    const folderName = folders.find((f) => f.id === payload.folderId)?.name ?? 'Notas';
    const newDoc: LibraryDocument = {
      id: `note-${Date.now()}`,
      zone: payload.zone,
      title: payload.title,
      logicalPath: `${folderName}/${payload.title}.md`,
      folder: payload.folderId,
      format: 'MD',
      sizeBytes: Math.max(128, new Blob([payload.content]).size),
      updatedAt: 'Agora',
      readingPercent: 0,
      downloaded: true,
      excerpt: payload.content,
    };
    setDocuments((prev) => [newDoc, ...prev]);
    setActiveFilter({ kind: 'folder', folderId: payload.folderId });
    setSelectedId(newDoc.id);
    showToast(`Nota "${newDoc.title}" criada`);
    return true;
  };

  const handleUndoOrganize = useCallback(() => {
    if (!undoSnapshot) return;
    const prevFolderIds = new Map(undoSnapshot.documents.map((d) => [d.id, d.folder]));
    const currentDocs = documentsRef.current;
    if (isTauriRuntime()) {
      for (const cur of currentDocs) {
        if (cur.zone !== 'public') continue;
        const origFolderId = prevFolderIds.get(cur.id);
        if (origFolderId && origFolderId !== cur.folder) {
          void invokeCommand('move_document', {
            fileId: cur.id,
            targetFolderId: origFolderId,
          }).catch(() => {});
        }
      }
    }
    setFolders(undoSnapshot.folders);
    setDocuments(undoSnapshot.documents);
    setUndoSnapshot(null);
    showToast('Organização desfeita');
  }, [undoSnapshot, showToast]);

  const handleExtractMissingCovers = useCallback(async (options?: SanitizeCoverOptions) => {
    if (!isTauriRuntime() || coverProgress !== null) return;
    const allowedFormats = new Set(
      (options?.formats ?? ['PDF', 'EPUB']).map((f) => f.toUpperCase()),
    );
    const onlineSet = new Set((options?.onlineFormats ?? []).map((f) => f.toUpperCase()));
    const skipSet = new Set(options?.skipIds ?? []);
    const targets = documentsRef.current.filter(
      (d) =>
        d.zone === 'public' &&
        !d.deletedAt &&
        !d.coverUrl &&
        !d.hasCover &&
        !skipSet.has(d.id) &&
        (d.format === 'PDF' || d.format === 'EPUB') &&
        allowedFormats.has(d.format.toUpperCase()),
    );
    if (targets.length === 0) {
      showToast('Todos os arquivos selecionados já possuem capa!');
      return;
    }
    coverCancelRef.current = false;
    setCoverProgress({ current: 0, total: targets.length });
    let generated = 0;
    for (let i = 0; i < targets.length; i++) {
      if (coverCancelRef.current) break;
      const doc = targets[i];
      const useOnline = onlineSet.has(doc.format.toUpperCase());
      setCoverProgress({
        current: i + 1,
        total: targets.length,
        filename: doc.title,
        mode: useOnline ? 'online' : 'offline',
      });
      try {
        let coverUrl: string | null = null;
        if (useOnline) {
          const meta = await fetchBookMetadataOnline(doc.title, doc.author).catch(() => null);
          if (meta?.coverUrl) {
            const dataUrl = await fetchCoverAsDataUrl(meta.coverUrl).catch(() => null);
            if (dataUrl && !coverCancelRef.current) {
              const compactCover = await resizeCoverDataUrl(dataUrl);
              coverUrl = compactCover;
              await invokeCommand('save_cover', {
                fileId: doc.id,
                coverDataUrl: compactCover,
              }).catch(() => {});
            }
          }
        }
        if (!coverUrl && doc.format === 'PDF') {
          coverUrl = await invokeCommand<string | null>('extract_pdf_cover_native', {
            fileId: doc.id,
          }).catch(() => null);
        }
        if (!coverUrl) {
          const raw = await invokeCommand<ArrayBuffer | Uint8Array | number[]>(
            'read_document_bytes',
            { fileId: doc.id },
          );
          const buf =
            raw instanceof ArrayBuffer
              ? raw
              : raw instanceof Uint8Array
                ? (raw.buffer.slice(raw.byteOffset, raw.byteOffset + raw.byteLength) as ArrayBuffer)
                : new Uint8Array(raw).buffer;
          coverUrl =
            doc.format === 'PDF' ? await extractPdfCover(buf) : await extractEpubCover(buf);
          if (coverUrl && !coverCancelRef.current) {
            const compactCover = await resizeCoverDataUrl(coverUrl);
            coverUrl = compactCover;
            await invokeCommand('save_cover', {
              fileId: doc.id,
              coverDataUrl: compactCover,
            }).catch(() => {});
          }
        }
        if (coverUrl && !coverCancelRef.current) {
          const coverVersion = Date.now();
          setCachedCover(doc.id, coverUrl);
          setDocuments((prev) =>
            prev.map((d) =>
              d.id === doc.id ? { ...d, hasCover: true, coverVersion } : d,
            ),
          );
          try {
            const raw = await getKvSetting('ui.sanitize.doneCovers.v1');
            const arr = raw ? (JSON.parse(raw) as unknown[]) : [];
            const s = new Set(arr.filter((v): v is string => typeof v === 'string'));
            s.add(doc.id);
            setKvSetting('ui.sanitize.doneCovers.v1', JSON.stringify(Array.from(s)));
          } catch {
            // ignore storage errors
          }
          generated++;
        }
      } catch {
        // segue para o próximo arquivo sem travar a fila
      }
      // Cede o event loop para manter a interface fluida enquanto trabalha em segundo plano.
      await new Promise((r) => window.setTimeout(r, 25));
    }
    setCoverProgress(null);
    showToast(
      coverCancelRef.current
        ? `Extração pausada · ${generated} capas salvas`
        : `${generated} capa(s) extraída(s) automaticamente!`,
    );
  }, [coverProgress, showToast]);

  const handleApplyMoves = (moves: MoveSuggestion[]) => {
    const prevSnap = { folders, documents };
    setUndoSnapshot(prevSnap);
    const nextFolders = [...folders];
    for (const move of moves) {
      if (!nextFolders.some((f) => f.id === move.toFolderId)) {
        nextFolders.push({ id: move.toFolderId, name: move.toFolderName, zone: 'public' });
      }
    }
    setFolders(nextFolders);
    const moveMap = new Map(moves.map((m) => [m.docId, m]));
    setDocuments((prev) =>
      prev.map((doc) => {
        const mv = moveMap.get(doc.id);
        if (!mv) return doc;
        const filename = doc.logicalPath.split('/').pop() ?? doc.logicalPath;
        return {
          ...doc,
          folder: mv.toFolderId,
          logicalPath: `${mv.toFolderName}/${filename}`,
        };
      }),
    );
    if (isTauriRuntime()) {
      void (async () => {
        const folderIdMap = new Map<string, string>();
        for (const f of folders) {
          if (f.zone === 'public') folderIdMap.set(f.id, f.id);
        }
        for (const move of moves) {
          const doc = documentsRef.current.find((d) => d.id === move.docId);
          if (!doc || doc.zone !== 'public') continue;
          if (!folderIdMap.has(move.toFolderId)) {
            try {
              const created = await invokeCommand<{ id: string }>('create_folder', {
                name: move.toFolderName,
              });
              folderIdMap.set(move.toFolderId, created.id);
              setFolders((prev) =>
                prev.map((f) => (f.id === move.toFolderId ? { ...f, id: created.id } : f)),
              );
              setDocuments((prev) =>
                prev.map((d) =>
                  d.folder === move.toFolderId ? { ...d, folder: created.id } : d,
                ),
              );
            } catch {
              continue;
            }
          }
          const realFolderId = folderIdMap.get(move.toFolderId);
          if (!realFolderId) continue;
          void invokeCommand('move_document', {
            fileId: move.docId,
            targetFolderId: realFolderId,
          }).catch(() => {});
        }
      })();
    }
    showToast(
      `${moves.length} ${moves.length === 1 ? 'item organizado' : 'itens organizados'}`,
      () => {
        setFolders(prevSnap.folders);
        setDocuments(prevSnap.documents);
        setUndoSnapshot(null);
      },
    );
  };

  const handleCreateTermFolder = (term: string, docIds: string[]) => {
    const prevSnap = { folders, documents };
    setUndoSnapshot(prevSnap);
    const folderName = term.charAt(0).toUpperCase() + term.slice(1);
    const existing = folders.find(
      (f) => f.zone === 'public' && f.name.toLowerCase() === folderName.toLowerCase(),
    );
    const targetId = existing?.id ?? `term-${term}-${Date.now()}`;
    if (!existing) {
      setFolders((prev) => [...prev, { id: targetId, name: folderName, zone: 'public' }]);
    }
    const idSet = new Set(docIds);
    setDocuments((prev) =>
      prev.map((doc) => {
        if (!idSet.has(doc.id) || doc.zone !== 'public') return doc;
        const filename = doc.logicalPath.split('/').pop() ?? doc.logicalPath;
        return { ...doc, folder: targetId, logicalPath: `${folderName}/${filename}` };
      }),
    );
    setActiveFilter({ kind: 'folder', folderId: targetId });
    if (isTauriRuntime()) {
      void (async () => {
        let realFolderId = existing?.id;
        if (!realFolderId) {
          try {
            const created = await invokeCommand<{ id: string }>('create_folder', {
              name: folderName,
            });
            realFolderId = created.id;
            setFolders((prev) =>
              prev.map((f) => (f.id === targetId ? { ...f, id: created.id } : f)),
            );
            setDocuments((prev) =>
              prev.map((d) => (d.folder === targetId ? { ...d, folder: created.id } : d)),
            );
            setActiveFilter((cur) =>
              cur.kind === 'folder' && cur.folderId === targetId
                ? { kind: 'folder', folderId: created.id }
                : cur,
            );
          } catch {
            return;
          }
        }
        for (const did of docIds) {
          const doc = documentsRef.current.find((d) => d.id === did);
          if (doc?.zone === 'public') {
            void invokeCommand('move_document', {
              fileId: did,
              targetFolderId: realFolderId,
            }).catch(() => {});
          }
        }
      })();
    }
    showToast(`Pasta "${folderName}" criada com ${docIds.length} itens`, () => {
      setFolders(prevSnap.folders);
      setDocuments(prevSnap.documents);
      setUndoSnapshot(null);
    });
  };

  const handleToggleFavorite = (id: string) => {
    const target = documents.find((d) => d.id === id);
    if (!target) return;
    const nextDocs = documents.map((d) => (d.id === id ? { ...d, favorite: !d.favorite } : d));
    setDocuments(nextDocs);
    if (isTauriRuntime() && target.zone === 'public') {
      const favIds = nextDocs.filter((d) => d.zone === 'public' && d.favorite).map((d) => d.id);
      void invokeCommand('set_setting', {
        key: 'ui.favorites',
        value: JSON.stringify(favIds),
      }).catch(() => showToast('Não foi possível salvar favorito'));
    }
  };

  const handleUpdateCover = (id: string, coverUrl: string) => {
    const doc = documents.find((d) => d.id === id);
    const applyCover = (finalUrl: string) => {
      const coverVersion = finalUrl ? Date.now() : undefined;
      setCachedCover(id, finalUrl || null);
      setDocuments((prev) =>
        prev.map((d) =>
          d.id === id
            ? {
                ...d,
                coverUrl: isTauriRuntime() ? undefined : finalUrl || undefined,
                hasCover: Boolean(finalUrl),
                coverVersion,
              }
            : d,
        ),
      );
      showToast(finalUrl ? 'Capa atualizada' : 'Capa removida');
    };
    if (isTauriRuntime() && doc?.zone === 'public') {
      void (coverUrl ? resizeCoverDataUrl(coverUrl) : Promise.resolve(''))
        .then((compactCover) =>
          invokeCommand('save_cover', { fileId: id, coverDataUrl: compactCover }).then(() => {
            applyCover(compactCover);
            scheduleSyncthingProgressPush(false);
          }),
        )
        .catch(() => showToast('Não foi possível salvar a capa'));
      return;
    }
    applyCover(coverUrl);
  };

  const syncInFlightRef = useRef(false);
  const syncthingAutoSyncedRef = useRef(false);
  const progressTimersRef = useRef<Map<string, number>>(new Map());
  const pendingProgressRef = useRef<
    Map<string, { fileId: string; percent: number; page: number; totalPages: number; cfi?: string }>
  >(new Map());
  const syncthingProgressTimerRef = useRef<number | null>(null);
  const progressDirtyForSyncRef = useRef(false);

  const scheduleSyncthingProgressPush = useCallback((immediate = false) => {
    if (!isTauriRuntime() || (syncProviderRef.current ?? 'local') !== 'syncthing') return;
    if (syncthingProgressTimerRef.current !== null) {
      window.clearTimeout(syncthingProgressTimerRef.current);
      syncthingProgressTimerRef.current = null;
    }
    const run = () => {
      syncthingProgressTimerRef.current = null;
      progressDirtyForSyncRef.current = false;
      void invokeCommand<{ progress_updated: number }>('syncthing_sync_progress').catch(() => {});
    };
    if (immediate) {
      run();
    } else {
      syncthingProgressTimerRef.current = window.setTimeout(run, 2_000);
    }
  }, []);

  const flushPendingProgress = useCallback(() => {
    if (!isTauriRuntime()) return;
    const promises: Promise<boolean>[] = [];
    for (const [id, timer] of progressTimersRef.current.entries()) {
      window.clearTimeout(timer);
      progressTimersRef.current.delete(id);
    }
    for (const [id, item] of pendingProgressRef.current.entries()) {
      pendingProgressRef.current.delete(id);
      promises.push(
        invokeCommand<boolean>('update_reading_progress', {
          fileId: item.fileId,
          percent: item.percent,
          page: item.page,
          totalPages: item.totalPages,
          cfi: item.cfi ?? null,
        }).catch(() => false),
      );
    }
    if (promises.length > 0) {
      void Promise.all(promises).then((results) => {
        if (results.some(Boolean) || progressDirtyForSyncRef.current) {
          scheduleSyncthingProgressPush(true);
        }
      });
    } else if (progressDirtyForSyncRef.current) {
      scheduleSyncthingProgressPush(true);
    }
  }, [scheduleSyncthingProgressPush]);

  // Garante envio imediato ao bloquear a tela ou trocar de app no Android com livro aberto.
  useEffect(() => {
    if (!isTauriRuntime()) return;
    const onHide = () => {
      if (document.visibilityState === 'hidden') {
        flushPendingProgress();
      }
    };
    const onPageHide = () => {
      flushPendingProgress();
    };
    document.addEventListener('visibilitychange', onHide);
    window.addEventListener('pagehide', onPageHide);
    return () => {
      document.removeEventListener('visibilitychange', onHide);
      window.removeEventListener('pagehide', onPageHide);
    };
  }, [flushPendingProgress]);

  const handleUpdateProgress = useCallback(
    (id: string, percent: number, page: number, totalPages: number, cfi?: string) => {
      const target = documentsRef.current.find((d) => d.id === id);
      setDocuments((prev) =>
        prev.map((d) =>
          d.id === id ? { ...d, readingPercent: percent, currentPage: page, totalPages } : d,
        ),
      );
      if (isTauriRuntime() && target?.zone === 'public') {
        const payload = { fileId: id, percent, page, totalPages, cfi };
        pendingProgressRef.current.set(id, payload);
        const prevTimer = progressTimersRef.current.get(id);
        if (prevTimer !== undefined) {
          window.clearTimeout(prevTimer);
        }
        const timer = window.setTimeout(() => {
          pendingProgressRef.current.delete(id);
          progressTimersRef.current.delete(id);
          void invokeCommand<boolean>('update_reading_progress', {
            fileId: payload.fileId,
            percent: payload.percent,
            page: payload.page,
            totalPages: payload.totalPages,
            cfi: payload.cfi ?? null,
          })
            .then((changed) => {
              if (changed) {
                progressDirtyForSyncRef.current = true;
                scheduleSyncthingProgressPush(false);
              }
            })
            .catch(() => {});
        }, 350);
        progressTimersRef.current.set(id, timer);
      }
    },
    [scheduleSyncthingProgressPush],
  );

  const handleUpdateContent = useCallback(
    (id: string, content: string) => {
      const sizeBytes = new Blob([content]).size;
      const targetDoc = documentsRef.current.find((d) => d.id === id);
      setDocuments((prev) =>
        prev.map((d) =>
          d.id === id ? { ...d, excerpt: content, sizeBytes, updatedAt: 'Agora' } : d,
        ),
      );
      if (isTauriRuntime()) {
        if (targetDoc?.zone === 'vault') {
          const bytes = Array.from(new TextEncoder().encode(content));
          void invokeCommand('vault_put_file', {
            logicalPath: targetDoc.logicalPath,
            bytes,
            entryId: id,
          }).catch(() => showToast('Não foi possível salvar a nota cifrada no Cofre'));
        } else {
          void invokeCommand('update_note', { fileId: id, content }).catch(() =>
            showToast('Não foi possível salvar a edição no banco'),
          );
        }
      }
    },
    [showToast],
  );

  const readerDoc = useMemo(
    () =>
      documents.find(
        (d) => d.id === readerDocId && (d.zone === 'public' || vaultUnlocked),
      ) ?? null,
    [documents, readerDocId, vaultUnlocked],
  );

  const handleToggleSync = () => {
    if (!isTauriRuntime()) {
      setSyncState((prev) => {
        if (prev === 'offline') return 'syncing';
        if (prev === 'syncing') return 'synced';
        return 'offline';
      });
      return;
    }
    if (syncInFlightRef.current || syncState === 'syncing') return;

    const provider = settings.syncProvider ?? 'local';
    if (provider === 'local') {
      showToast('Modo "Só local" ativo. Escolha um provedor em Configurações.');
      setSettingsOpen(true);
      return;
    }

    const refreshLibrary = () => {
      void invokeCommand<BackendLibrarySnapshot>('list_library')
        .then((snap) => {
          setFolders((prev) => [
            ...snap.folders,
            ...prev.filter((f) => f.zone === 'vault'),
          ]);
          setDocuments((prev) => {
            const favMap = new Map(prev.map((p) => [p.id, Boolean(p.favorite)]));
            return [
              ...snap.documents.map((d) => mapBackendDoc(d, favMap.get(d.id) ?? false)),
              ...prev.filter((d) => d.zone === 'vault'),
            ];
          });
        })
        .catch(() => {});
    };

    if (provider === 'syncthing') {
      syncInFlightRef.current = true;
      setSyncState('syncing');
      const isAndroidDevice = /android/i.test(navigator.userAgent);
      void invokeCommand<{
        saved_dir: string | null;
        detected_dir: string | null;
        has_manifest: boolean;
      }>('syncthing_get_bundle_info')
        .then(async (info) => {
          const dir = info.detected_dir || info.saved_dir;
          if (!dir) {
            setSyncState('offline');
            showToast('Escolha a pasta do Syncthing em Configurações → Sincronização.');
            setSettingsOpen(true);
            return;
          }
          if (isAndroidDevice) {
            const rep = await invokeCommand<{
              processed: number;
              skipped: number;
              covers: number;
              failed: number;
              progress_updated?: number;
            } | null>('syncthing_import_bundle', { sourceDir: dir });
            if (rep) {
              setSyncState(rep.failed === 0 ? 'synced' : 'offline');
              refreshLibrary();
              const prog = rep.progress_updated ? ` · ${rep.progress_updated} leitura(s)` : '';
              showToast(
                `Syncthing · ${rep.processed} novo(s) · ${rep.skipped} já presente(s) · ${rep.covers} capa(s)${prog}`,
              );
            } else {
              setSyncState('offline');
            }
          } else {
            const rep = await invokeCommand<{
              processed: number;
              skipped: number;
              covers: number;
              failed: number;
              progress_updated?: number;
            } | null>('syncthing_export_bundle', { targetDir: dir });
            if (rep) {
              setSyncState(rep.failed === 0 ? 'synced' : 'offline');
              if (rep.progress_updated && rep.progress_updated > 0) {
                refreshLibrary();
              }
              const prog = rep.progress_updated ? ` · ${rep.progress_updated} leitura(s) recebida(s)` : '';
              showToast(
                `Syncthing sincronizado · ${rep.processed} novo(s) · ${rep.skipped} em dia · ${rep.covers} capa(s)${prog}`,
              );
            } else {
              setSyncState('offline');
            }
          }
        })
        .catch((err) => {
          setSyncState('offline');
          showToast(typeof err === 'string' && err.trim() ? err : 'Falha ao sincronizar Syncthing');
        })
        .finally(() => {
          syncInFlightRef.current = false;
        });
      return;
    }

    if (provider === 'webdav' || provider === 's3') {
      syncInFlightRef.current = true;
      setSyncState('syncing');
      const cmd = provider === 'webdav' ? 'webdav_sync_now' : 's3_sync_now';
      const label = provider === 'webdav' ? 'WebDAV' : 'S3';
      void invokeCommand<{
        uploaded: number;
        skipped: number;
        failed: number;
        progress_updated?: number;
      }>(cmd)
        .then((r) => {
          setSyncState(r.failed === 0 ? 'synced' : 'offline');
          if (r.progress_updated && r.progress_updated > 0) {
            refreshLibrary();
          }
          const prog = r.progress_updated ? ` · ${r.progress_updated} leitura(s)` : '';
          showToast(
            `${label} · ${r.uploaded} enviado(s) · ${r.skipped} ignorado(s) · ${r.failed} falha(s)${prog}`,
          );
        })
        .catch((err) => {
          setSyncState('offline');
          showToast(typeof err === 'string' && err.trim() ? err : `Falha ao sincronizar ${label}`);
        })
        .finally(() => {
          syncInFlightRef.current = false;
        });
      return;
    }

    syncInFlightRef.current = true;
    setSyncState('syncing');
    void invokeCommand<{
      uploaded_count: number;
      pulled_changes: number;
      applied_changes: number;
      conflict_count: number;
      pending_outbox: number;
      progress_updated?: number;
      cursor_reset: boolean;
    }>('gdrive_sync_now')
      .then((res) => {
        setSyncState(res.pending_outbox === 0 ? 'synced' : 'offline');
        if (
          res.applied_changes > 0 ||
          res.conflict_count > 0 ||
          (res.progress_updated ?? 0) > 0
        ) {
          refreshLibrary();
        }
        const prog = res.progress_updated ? ` · ${res.progress_updated} leitura(s)` : '';
        if (res.cursor_reset) {
          showToast(
            `Cursor do Drive expirou · ${res.uploaded_count} enviados · reconciliação necessária`,
          );
        } else if (res.conflict_count > 0) {
          showToast(
            `Sync · ${res.uploaded_count} enviados · ${res.applied_changes} aplicados · ${res.conflict_count} conflito(s)${prog}`,
          );
        } else {
          showToast(
            `Sync concluído · ${res.uploaded_count} enviados · ${res.applied_changes}/${res.pulled_changes} remotos aplicados · ${res.pending_outbox} pendentes${prog}`,
          );
        }
      })
      .catch((err) => {
        const msg = typeof err === 'string' && err.trim() ? err : 'Google Drive indisponível';
        if (!msg.toLowerCase().includes('em andamento')) {
          setSyncState('offline');
        }
        showToast(msg);
      })
      .finally(() => {
        syncInFlightRef.current = false;
      });
  };

  const handlersRef = useRef({
    handleOpenVaultAction,
    handleLockVault,
    handleCreateFolder,
    handleRenameFolder,
    handleDeleteFolder,
    handleMoveDocument,
    handleToggleSync,
    handleToggleFavorite,
    handleUpdateCover,
    handleDeleteDocument,
    handleRestoreDocument,
  });
  handlersRef.current = {
    handleOpenVaultAction,
    handleLockVault,
    handleCreateFolder,
    handleRenameFolder,
    handleDeleteFolder,
    handleMoveDocument,
    handleToggleSync,
    handleToggleFavorite,
    handleUpdateCover,
    handleDeleteDocument,
    handleRestoreDocument,
  };

  const stableOpenVaultAction = useCallback(() => handlersRef.current.handleOpenVaultAction(), []);
  const stableLockVault = useCallback(() => handlersRef.current.handleLockVault(), []);
  const stableCreateFolder = useCallback(
    (zone: Zone) => handlersRef.current.handleCreateFolder(zone),
    [],
  );
  const stableRenameFolder = useCallback(
    (id: string, name: string) => handlersRef.current.handleRenameFolder(id, name),
    [],
  );
  const stableDeleteFolder = useCallback(
    (id: string) => handlersRef.current.handleDeleteFolder(id),
    [],
  );
  const stableMoveDocument = useCallback(
    (docId: string, folderId: string) => handlersRef.current.handleMoveDocument(docId, folderId),
    [],
  );
  const stableToggleSync = useCallback(() => handlersRef.current.handleToggleSync(), []);
  const stableToggleFavorite = useCallback(
    (id: string) => handlersRef.current.handleToggleFavorite(id),
    [],
  );
  const stableUpdateCover = useCallback(
    (id: string, coverUrl: string) => handlersRef.current.handleUpdateCover(id, coverUrl),
    [],
  );
  const stableDeleteDocument = useCallback(
    (id: string) => handlersRef.current.handleDeleteDocument(id),
    [],
  );
  const stableRestoreDocument = useCallback(
    (id: string) => handlersRef.current.handleRestoreDocument(id),
    [],
  );

  const handleSelectSidebarFilter = useCallback((filter: NavFilter) => {
    setActiveFilter(filter);
    setMobileNavOpen(false);
  }, []);
  const handleOpenSettings = useCallback(() => setSettingsOpen(true), []);
  const handleOpenHelp = useCallback(() => setHelpOpen(true), []);
  const handleCloseMobileNav = useCallback(() => setMobileNavOpen(false), []);
  const handleDocumentContextMenu = useCallback(
    (e: React.MouseEvent, doc: LibraryDocument) =>
      setContextMenu({ x: e.clientX, y: e.clientY, doc }),
    [],
  );
  const handleCloseDetailPanel = useCallback(() => setSelectedId(null), []);
  const handleOpenConflict = useCallback((id: string) => setConflictDocId(id), []);

  // Atalhos de teclado da Biblioteca no desktop (/, Ctrl+F, Ctrl+N, Ctrl+\, setas, Enter, Delete).
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (
        readerDocId ||
        paletteOpen ||
        settingsOpen ||
        sanitizeOpen ||
        autoOrgOpen ||
        newNoteOpen ||
        helpOpen ||
        onboardingOpen ||
        vaultModalOpen ||
        vaultSetupOpen ||
        conflictDocId ||
        contextMenu ||
        Boolean(document.querySelector('[role="alertdialog"], [role="dialog"], [role="menu"]'))
      ) {
        return;
      }
      const target = e.target as HTMLElement | null;
      const inInput =
        target &&
        (target.tagName === 'INPUT' ||
          target.tagName === 'TEXTAREA' ||
          target.tagName === 'SELECT' ||
          target.isContentEditable);
      const inInteractiveControl =
        target && (target.tagName === 'BUTTON' || target.tagName === 'A');

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f') {
        e.preventDefault();
        searchRef.current?.focus();
        searchRef.current?.select();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key === '\\') {
        e.preventDefault();
        setSidebarCollapsed((c) => !c);
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'n') {
        e.preventDefault();
        setNewNoteOpen(true);
        return;
      }
      if (inInput) return;

      if (e.key === '/') {
        e.preventDefault();
        searchRef.current?.focus();
        return;
      }
      if (inInteractiveControl || filteredDocuments.length === 0) return;

      if (e.key === 'ArrowDown' || e.key === 'ArrowRight') {
        e.preventDefault();
        const idx = selectedId ? filteredDocuments.findIndex((d) => d.id === selectedId) : -1;
        const next = filteredDocuments[Math.min(filteredDocuments.length - 1, idx + 1)];
        if (next) setSelectedId(next.id);
      } else if (e.key === 'ArrowUp' || e.key === 'ArrowLeft') {
        e.preventDefault();
        const idx = selectedId ? filteredDocuments.findIndex((d) => d.id === selectedId) : 0;
        const prev = filteredDocuments[Math.max(0, idx - 1)];
        if (prev) setSelectedId(prev.id);
      } else if (e.key === 'Enter' && selectedId) {
        const doc = filteredDocuments.find((d) => d.id === selectedId);
        if (doc && !doc.deletedAt) {
          e.preventDefault();
          openDocumentInReader(doc.id);
        }
      } else if (e.key === 'Delete' && selectedId) {
        const doc = filteredDocuments.find((d) => d.id === selectedId);
        if (doc && !doc.deletedAt) {
          e.preventDefault();
          handlersRef.current.handleDeleteDocument(doc.id);
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    readerDocId,
    paletteOpen,
    settingsOpen,
    sanitizeOpen,
    autoOrgOpen,
    newNoteOpen,
    helpOpen,
    onboardingOpen,
    vaultModalOpen,
    vaultSetupOpen,
    conflictDocId,
    contextMenu,
    filteredDocuments,
    selectedId,
    openDocumentInReader,
  ]);

  const handleImportFolderDialog = useCallback(() => {
    void invokeCommand<{
      folder_id: string;
      folder_name: string;
      imported_count: number;
      skipped_count: number;
    } | null>('import_folder_dialog')
      .then(async (report) => {
        if (!report) return;
        const snap = await invokeCommand<BackendLibrarySnapshot>('list_library');
        setFolders((prev) => [...snap.folders, ...prev.filter((f) => f.zone === 'vault')]);
        setDocuments((prev) => {
          const favMap = new Map(prev.map((p) => [p.id, Boolean(p.favorite)]));
          return [
            ...snap.documents.map((d) =>
              mapBackendDoc(d, favMap.get(d.id) ?? false, recentOpenedMap[d.id] ?? 0),
            ),
            ...prev.filter((d) => d.zone === 'vault'),
          ];
        });
        setImportProgress(null);
        setActiveFilter({ kind: 'folder', folderId: report.folder_id });
        showToast(
          report.skipped_count > 0
            ? `Pasta "${report.folder_name}": ${report.imported_count} importado(s), ${report.skipped_count} ignorado(s)`
            : `Pasta "${report.folder_name}": ${report.imported_count} arquivo(s) importado(s)`,
        );
      })
      .catch((err) => {
        setImportProgress(null);
        showToast(typeof err === 'string' ? err : 'Falha ao importar pasta');
      });
  }, [recentOpenedMap, showToast]);

  const defaultNoteFolder = activeFilter.kind === 'folder' ? activeFilter.folderId : 'notas';
  const showContinueShelf =
    settings.showContinueShelf &&
    activeFilter.kind === 'all' &&
    !searchQuery.trim() &&
    continueReadingDocs.length > 0;

  return (
    <div
      className="relative flex h-[100dvh] w-full overflow-hidden bg-surface-bg text-ink-primary"
      onDragOver={(e) => {
        if (e.dataTransfer.types.includes('Files')) {
          e.preventDefault();
          setFileDropActive(true);
        }
      }}
      onDragLeave={(e) => {
        if (e.currentTarget === e.target) setFileDropActive(false);
      }}
      onDrop={(e) => {
        setFileDropActive(false);
        if (e.dataTransfer.files?.length > 0) {
          e.preventDefault();
          handleImportFiles(e.dataTransfer.files);
        }
      }}
    >
      {fileDropActive && (
        <div className="pointer-events-none fixed inset-0 z-50 flex items-center justify-center bg-black/50">
          <div className="rounded-2xl border-2 border-dashed border-accent bg-surface-card px-10 py-8 text-center shadow-2xl">
            <Upload className="mx-auto mb-2 h-8 w-8 text-accent" />
            <p className="text-sm font-semibold text-ink-primary">Solte para importar no Cerne</p>
            <p className="mt-1 text-xs text-ink-muted">PDF, EPUB, DOCX, MD ou TXT</p>
          </div>
        </div>
      )}

      <Sidebar
        folders={folders}
        documents={documents}
        activeFilter={activeFilter}
        onSelectFilter={handleSelectSidebarFilter}
        vaultUnlocked={vaultUnlocked}
        onOpenVaultModal={stableOpenVaultAction}
        onLockVault={stableLockVault}
        onCreateFolder={stableCreateFolder}
        onRenameFolder={stableRenameFolder}
        onDeleteFolder={stableDeleteFolder}
        onDropDocumentOnFolder={stableMoveDocument}
        syncState={syncState}
        onToggleSync={stableToggleSync}
        theme={theme}
        onChangeTheme={setTheme}
        onOpenSettings={handleOpenSettings}
        onOpenHelp={handleOpenHelp}
        stacksPreset={settings.stacksPreset ?? 'detailed'}
        mobileOpen={mobileNavOpen}
        onCloseMobile={handleCloseMobileNav}
        desktopCollapsed={sidebarCollapsed}
      />

      <main className="flex min-w-0 flex-1 flex-col">
        {/* Top bar sólida (sem backdrop-blur para manter 60fps no WebKitGTK/Android WebView) */}
        <header
          className="relative flex min-h-[3.5rem] shrink-0 items-center justify-between gap-1.5 bg-surface-bg/98 px-2.5 pb-1 pt-1 sm:gap-3 sm:px-6"
          style={{ paddingTop: 'max(0.25rem, env(safe-area-inset-top))' }}
        >
          <button
            onClick={() => setMobileNavOpen(true)}
            className="flex h-10 w-10 shrink-0 items-center justify-center rounded-lg text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary md:hidden"
            aria-label="Abrir menu"
            title="Menu"
          >
            <Menu className="h-5 w-5" />
          </button>
          <button
            onClick={() => setSidebarCollapsed((c) => !c)}
            className="hidden h-8 w-8 shrink-0 items-center justify-center rounded-lg text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary md:flex"
            aria-label={sidebarCollapsed ? 'Mostrar barra lateral' : 'Recolher barra lateral'}
            title={sidebarCollapsed ? 'Mostrar barra lateral (Ctrl+\\)' : 'Recolher barra lateral (Ctrl+\\)'}
          >
            <Menu className="h-4 w-4" />
          </button>
          <div className="flex min-w-0 flex-1 items-center gap-2 rounded-lg bg-surface-panel/70 px-3 py-1.5 transition focus-within:ring-1 focus-within:ring-accent/50">
            <Search className="h-4 w-4 shrink-0 text-ink-muted" />
            <input
              ref={searchRef}
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Escape' && searchQuery) {
                  e.preventDefault();
                  setSearchQuery('');
                }
              }}
              placeholder="Buscar..."
              className="w-full bg-transparent text-sm text-ink-primary outline-none placeholder:text-ink-muted"
            />
            {searchQuery && (
              <button
                type="button"
                onClick={() => {
                  setSearchQuery('');
                  searchRef.current?.focus();
                }}
                className="rounded p-0.5 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
                aria-label="Limpar busca"
                title="Limpar busca (Esc)"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            )}
            <button
              onClick={() => setPaletteOpen(true)}
              className="hidden rounded px-1.5 py-0.5 text-[10px] text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary sm:inline"
              title="Abrir paleta de comandos"
            >
              ⌘K
            </button>
          </div>

          {/* Ações mobile compactas: Sincronizar + menu rápido "+" (evita ícones apertados sem rótulo) */}
          <div className="flex shrink-0 items-center gap-1 md:hidden">
            <button
              type="button"
              onClick={handleToggleSync}
              className="flex h-10 w-10 items-center justify-center rounded-lg text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
              aria-label="Sincronizar biblioteca"
              title="Sincronizar"
            >
              {syncState === 'offline' ? (
                <CloudOff className="h-4 w-4" />
              ) : (
                <RefreshCw
                  className={`h-4 w-4 text-accent ${syncState === 'syncing' ? 'animate-spin' : ''}`}
                />
              )}
            </button>
            <button
              type="button"
              onClick={() => setMobileAddOpen((o) => !o)}
              aria-expanded={mobileAddOpen}
              aria-haspopup="menu"
              className="flex h-10 w-10 items-center justify-center rounded-lg bg-accent text-accent-ink transition hover:opacity-90"
              aria-label="Adicionar ou importar"
              title="Adicionar / Importar"
            >
              <Plus className="h-5 w-5" />
            </button>
            <input
              ref={mobileFileInputRef}
              type="file"
              multiple
              accept=".pdf,.epub,.docx,.odt,.xlsx,.ods,.xls,.html,.xhtml,.htm,.md,.txt"
              className="hidden"
              onChange={(e) => {
                if (e.target.files?.length) handleImportFiles(e.target.files);
                e.target.value = '';
              }}
            />
          </div>

          {mobileAddOpen && (
            <>
              <div
                className="fixed inset-0 z-30 md:hidden"
                onClick={() => setMobileAddOpen(false)}
              />
              <div className="cerne-pop absolute right-2.5 top-14 z-40 w-52 overflow-hidden rounded-xl border border-surface-border bg-surface-card p-1.5 text-xs shadow-2xl md:hidden">
                <button
                  type="button"
                  onClick={() => {
                    setMobileAddOpen(false);
                    mobileFileInputRef.current?.click();
                  }}
                  className="flex w-full items-center gap-2.5 rounded-lg px-3 py-2.5 text-left font-medium text-ink-primary transition hover:bg-surface-hover"
                >
                  <Upload className="h-4 w-4 text-accent" />
                  Importar arquivo
                </button>
                {isTauriRuntime() && (
                  <button
                    type="button"
                    onClick={() => {
                      setMobileAddOpen(false);
                      handleImportFolderDialog();
                    }}
                    className="flex w-full items-center gap-2.5 rounded-lg px-3 py-2.5 text-left text-ink-primary transition hover:bg-surface-hover"
                  >
                    <FolderUp className="h-4 w-4 text-ink-secondary" />
                    Importar pasta
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => {
                    setMobileAddOpen(false);
                    setNewNoteOpen(true);
                  }}
                  className="flex w-full items-center gap-2.5 rounded-lg px-3 py-2.5 text-left text-ink-primary transition hover:bg-surface-hover"
                >
                  <FilePlus2 className="h-4 w-4 text-ink-secondary" />
                  Nova nota
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setMobileAddOpen(false);
                    setAutoOrgOpen(true);
                  }}
                  className="flex w-full items-center gap-2.5 rounded-lg px-3 py-2.5 text-left text-ink-primary transition hover:bg-surface-hover"
                >
                  <Sparkles className="h-4 w-4 text-ink-secondary" />
                  Auto-organizar
                </button>
              </div>
            </>
          )}

          {/* Ações desktop */}
          <div className="hidden items-center gap-1.5 md:flex">
            <button
              onClick={() => setNewNoteOpen(true)}
              className="flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
              title="Nova nota"
            >
              <FilePlus2 className="h-3.5 w-3.5" />
              <span className="hidden md:inline">Nota</span>
            </button>
            <button
              onClick={() => setSanitizeOpen(true)}
              className="hidden items-center gap-1.5 rounded-lg px-2 py-1.5 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary md:flex"
              title="Sanitizar biblioteca (capas, nomes e duplicados)"
            >
              <BookImage className="h-3.5 w-3.5" />
              <span className="hidden lg:inline">
                {coverProgress ? `Capas ${coverProgress.current}/${coverProgress.total}` : 'Sanitizar'}
              </span>
            </button>
            <button
              onClick={() => setAutoOrgOpen(true)}
              className="flex items-center gap-1.5 rounded-lg px-2 py-1.5 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
              title="Auto-organizar"
            >
              <Sparkles className="h-3.5 w-3.5" />
              <span className="hidden md:inline">Organizar</span>
            </button>
            {isTauriRuntime() ? (
              <button
                onClick={handleImportFolderDialog}
                className="flex cursor-pointer items-center gap-1.5 rounded-lg border border-surface-border px-2.5 py-1.5 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
                title="Importar pasta com todos os arquivos dentro"
              >
                <FolderUp className="h-3.5 w-3.5" />
                <span className="hidden sm:inline">Pasta</span>
              </button>
            ) : (
              <label
                className="flex cursor-pointer items-center gap-1.5 rounded-lg border border-surface-border px-2.5 py-1.5 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
                title="Importar pasta com todos os arquivos dentro"
              >
                <FolderUp className="h-3.5 w-3.5" />
                <span className="hidden sm:inline">Pasta</span>
                <input
                  type="file"
                  multiple
                  {...({ webkitdirectory: '', directory: '' } as React.InputHTMLAttributes<HTMLInputElement>)}
                  className="hidden"
                  onChange={(e) => {
                    const raw = e.target.files;
                    if (raw?.length) {
                      const supportedExts = [
                        '.pdf',
                        '.epub',
                        '.docx',
                        '.odt',
                        '.xlsx',
                        '.ods',
                        '.xls',
                        '.html',
                        '.xhtml',
                        '.htm',
                        '.md',
                        '.txt',
                      ];
                      const filtered = Array.from(raw).filter((f) =>
                        supportedExts.some((ext) => f.name.toLowerCase().endsWith(ext)),
                      );
                      if (filtered.length === 0) {
                        showToast('Nenhum arquivo suportado encontrado na pasta');
                      } else {
                        handleImportFiles(filtered);
                      }
                    }
                    e.target.value = '';
                  }}
                />
              </label>
            )}
            <label
              className="flex cursor-pointer items-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 text-xs font-medium text-accent-ink transition hover:opacity-90"
              title="Importar arquivo"
            >
              <Upload className="h-3.5 w-3.5" />
              <span className="hidden sm:inline">Importar</span>
              <input
                type="file"
                multiple
                accept=".pdf,.epub,.docx,.odt,.xlsx,.ods,.xls,.html,.xhtml,.htm,.md,.txt"
                className="hidden"
                onChange={(e) => {
                  if (e.target.files?.length) handleImportFiles(e.target.files);
                  e.target.value = '';
                }}
              />
            </label>
          </div>
        </header>

        {/* Subheader: título + contagem + filtros compactos + ordenação + lista/grade */}
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-surface-border/70 px-3 py-2.5 sm:gap-3 sm:px-6">
          <div className="flex flex-wrap items-center gap-2 sm:gap-3">
            <h1 className="text-sm font-semibold text-ink-primary">{heading}</h1>
            <span className="text-[11px] tabular-nums text-ink-muted">
              {filteredDocuments.length}{' '}
              {filteredDocuments.length === 1 ? 'item' : 'itens'}
            </span>
            {activeFilter.kind !== 'trash' && (
              <>
                <select
                  value={formatFilter}
                  onChange={(e) => setFormatFilter(e.target.value as DocFormat | 'ALL')}
                  aria-label="Filtrar por tipo de arquivo"
                  className="min-h-[36px] rounded-md border border-surface-border bg-surface-card px-2 py-1 text-xs text-ink-primary outline-none transition hover:bg-surface-hover sm:min-h-0"
                >
                  <option value="ALL">Todos os tipos</option>
                  {ALL_FORMATS.map((fmt) => (
                    <option key={fmt} value={fmt}>
                      {fmt}
                    </option>
                  ))}
                </select>
                <select
                  value={sortBy}
                  onChange={(e) => setSortBy(e.target.value as SortBy)}
                  aria-label="Ordenar itens"
                  className="min-h-[36px] rounded-md border border-surface-border bg-surface-card px-2 py-1 text-xs text-ink-primary outline-none transition hover:bg-surface-hover sm:min-h-0"
                >
                  <option value="recent">Mais recentes</option>
                  <option value="title">A–Z</option>
                  <option value="progress">Progresso</option>
                </select>
                {(formatFilter !== 'ALL' || searchQuery.trim() !== '') && (
                  <button
                    type="button"
                    onClick={() => {
                      setFormatFilter('ALL');
                      setSearchQuery('');
                    }}
                    className="rounded-md px-2 py-1 text-[11px] font-medium text-accent transition hover:bg-accent-soft/60"
                  >
                    Limpar filtros
                  </button>
                )}
              </>
            )}
          </div>

          <div className="flex items-center gap-1">
            {activeFilter.kind === 'trash' && filteredDocuments.length > 0 && (
              <button
                onClick={handleEmptyTrash}
                className="mr-2 flex items-center gap-1 rounded-md bg-warn-soft px-2.5 py-1 text-xs font-medium text-warn transition hover:opacity-90"
              >
                <Trash2 className="h-3.5 w-3.5" />
                Esvaziar lixeira
              </button>
            )}
            <button
              onClick={() => setViewMode('list')}
              className={`flex h-9 w-9 items-center justify-center rounded-md transition sm:h-auto sm:w-auto sm:p-1.5 ${
                effectiveViewMode === 'list'
                  ? 'bg-surface-hover text-ink-primary'
                  : 'text-ink-muted hover:text-ink-primary'
              }`}
              aria-label="Visualização em lista"
            >
              <List className="h-4 w-4 sm:h-3.5 sm:w-3.5" />
            </button>
            <button
              onClick={() => setViewMode('grid')}
              className={`flex h-9 w-9 items-center justify-center rounded-md transition sm:h-auto sm:w-auto sm:p-1.5 ${
                effectiveViewMode === 'grid'
                  ? 'bg-surface-hover text-ink-primary'
                  : 'text-ink-muted hover:text-ink-primary'
              }`}
              aria-label="Visualização em grade com capas"
            >
              <LayoutGrid className="h-4 w-4 sm:h-3.5 sm:w-3.5" />
            </button>
          </div>
        </div>

        {/* Content */}
        {activeFilter.kind === 'folders' ? (
          <Suspense fallback={null}>
            <FolderManagerView
              folders={folders}
              documents={documents}
              onCreateFolder={handleCreateFolder}
              onRenameFolder={handleRenameFolder}
              onDeleteFolder={handleDeleteFolder}
              onMoveDocument={handleMoveDocument}
              onOpenAutoOrganize={() => setAutoOrgOpen(true)}
              onOpenDocument={(docId) => openDocumentInReader(docId)}
            />
          </Suspense>
        ) : (
        <div className="relative flex-1 overflow-y-auto" data-cerne-scroll-container="true">
          {showContinueShelf && (
            <section className="border-b border-surface-border/60 px-6 py-4">
              <button
                onClick={() => setContinueOpen((o) => !o)}
                className="flex items-center gap-1 text-[11px] font-medium uppercase tracking-wider text-ink-muted transition hover:text-ink-primary"
              >
                {continueOpen ? (
                  <ChevronDown className="h-3.5 w-3.5" />
                ) : (
                  <ChevronRight className="h-3.5 w-3.5" />
                )}
                Continuar lendo
              </button>
              {continueOpen && (
                <div className="mt-3 flex snap-x gap-3 overflow-x-auto pb-1 sm:grid sm:grid-cols-3 sm:overflow-visible sm:pb-0">
                  {continueReadingDocs.map((doc) => {
                    const shelfCover =
                      doc.coverUrl ??
                      (doc.hasCover ? getCoverProtocolUrl(doc.id, doc.coverVersion) : null);
                    return (
                    <button
                      key={doc.id}
                      onClick={() => openDocumentInReader(doc.id)}
                      className="group flex w-[78vw] max-w-[280px] shrink-0 snap-start items-center gap-3 rounded-xl border border-surface-border/80 bg-surface-card p-3 text-left transition hover:border-accent/50 hover:bg-surface-hover/50 sm:w-auto sm:max-w-none"
                    >
                      <div className="flex h-14 w-10 shrink-0 items-center justify-center overflow-hidden rounded-md border border-surface-border bg-surface-panel text-[9px] font-semibold text-ink-muted shadow-sm">
                        {shelfCover ? (
                          <img
                            src={shelfCover}
                            alt=""
                            loading="lazy"
                            decoding="async"
                            className="h-full w-full object-cover"
                          />
                        ) : (
                          doc.format
                        )}
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-start justify-between gap-2">
                          <span className="whitespace-normal break-words text-xs font-medium leading-snug text-ink-primary">
                            {doc.title}
                          </span>
                          <span className="shrink-0 text-[10px] font-semibold text-accent">
                            {doc.readingPercent}%
                          </span>
                        </div>
                        <div className="mt-1.5 h-1 w-full overflow-hidden rounded-full bg-surface-border">
                          <div
                            className="h-full rounded-full bg-accent transition-[width] duration-300"
                            style={{ width: `${doc.readingPercent}%` }}
                          />
                        </div>
                        <div className="mt-1.5 flex items-center justify-between gap-2 text-[10px]">
                          <span className="font-medium text-accent opacity-85 group-hover:opacity-100">
                            Retomar leitura →
                          </span>
                          {doc.currentPage && doc.totalPages && (
                            <span className="shrink-0 tabular-nums text-ink-muted">
                              {doc.format === 'EPUB' ? 'cap.' : 'pág.'} {doc.currentPage}/{doc.totalPages}
                            </span>
                          )}
                        </div>
                      </div>
                    </button>
                    );
                  })}
                </div>
              )}
            </section>
          )}

          <DocumentList
            documents={filteredDocuments}
            selectedId={selectedId}
            onSelect={setSelectedId}
            onOpen={openDocumentInReader}
            onContextMenu={handleDocumentContextMenu}
            viewMode={effectiveViewMode}
            coverSize={settings.coverSize ?? 'normal'}
            resetKey={`${JSON.stringify(activeFilter)}|${formatFilter}|${sortBy}|${deferredSearchQuery}`}
            emptyContext={
              deferredSearchQuery.trim()
                ? {
                    kind: 'search',
                    query: deferredSearchQuery.trim(),
                    onClear: () => setSearchQuery(''),
                  }
                : formatFilter !== 'ALL'
                  ? { kind: 'filter', onClear: () => setFormatFilter('ALL') }
                  : activeFilter.kind === 'favorites'
                    ? { kind: 'favorites' }
                    : activeFilter.kind === 'trash'
                      ? { kind: 'trash' }
                      : { kind: 'default' }
            }
          />
        </div>
        )}

        {/* Barra de navegação inferior no mobile (uso confortável com 1 mão + safe-area Android) */}
        <nav
          aria-label="Navegação rápida mobile"
          className="flex min-h-[3.5rem] shrink-0 items-center justify-around border-t border-surface-border bg-surface-panel/98 px-2 pt-1 md:hidden"
          style={{ paddingBottom: 'max(0.25rem, env(safe-area-inset-bottom))' }}
        >
          <button
            onClick={() => setActiveFilter({ kind: 'all' })}
            className={`flex flex-col items-center gap-0.5 rounded-lg px-3 py-1 text-[10px] font-medium transition ${
              activeFilter.kind === 'all' ? 'text-accent' : 'text-ink-muted'
            }`}
          >
            <BookOpen className="h-4 w-4" />
            Biblioteca
          </button>
          <button
            onClick={() => setActiveFilter({ kind: 'favorites' })}
            className={`flex flex-col items-center gap-0.5 rounded-lg px-3 py-1 text-[10px] font-medium transition ${
              activeFilter.kind === 'favorites' ? 'text-accent' : 'text-ink-muted hover:text-ink-primary'
            }`}
          >
            <Star
              className="h-4 w-4"
              fill={activeFilter.kind === 'favorites' ? 'currentColor' : 'none'}
            />
            Favoritos
          </button>
          <button
            onClick={() => setSanitizeOpen(true)}
            className="flex flex-col items-center gap-0.5 rounded-lg px-3 py-1 text-[10px] font-medium text-ink-muted transition hover:text-ink-primary"
          >
            <Sparkles className="h-4 w-4" />
            Sanitizar
          </button>
          <button
            onClick={() => setSettingsOpen(true)}
            className="flex flex-col items-center gap-0.5 rounded-lg px-3 py-1 text-[10px] font-medium text-ink-muted transition hover:text-ink-primary"
          >
            <Settings className="h-4 w-4" />
            Ajustes
          </button>
        </nav>
      </main>

      {selectedDoc && (
        <DetailPanel
          document={selectedDoc}
          onClose={handleCloseDetailPanel}
          onOpenReader={openDocumentInReader}
          onOpenConflict={handleOpenConflict}
          onToggleFavorite={stableToggleFavorite}
          onUpdateCover={stableUpdateCover}
          onDelete={stableDeleteDocument}
          onRestore={stableRestoreDocument}
        />
      )}

      {readerDoc && (
        <Suspense fallback={null}>
          <ReaderView
          key={readerDoc.id}
          document={readerDoc}
          previewBuffer={previewBuffersRef.current.get(readerDoc.id) ?? null}
          onClose={() => {
            flushPendingProgress();
            setReaderDocId(null);
          }}
          onUpdateProgress={handleUpdateProgress}
          onUpdateContent={handleUpdateContent}
          onLibraryChanged={() => {
            if (!isTauriRuntime()) return;
            void invokeCommand<BackendLibrarySnapshot>('list_library')
              .then((snap) => {
                setFolders((prev) => [
                  ...snap.folders,
                  ...prev.filter((f) => f.zone === 'vault'),
                ]);
                setDocuments((prev) => {
                  const favMap = new Map(prev.map((p) => [p.id, Boolean(p.favorite)]));
                  return [
                    ...snap.documents.map((d) =>
                      mapBackendDoc(d, favMap.get(d.id) ?? false, recentOpenedMap[d.id] ?? 0),
                    ),
                    ...prev.filter((d) => d.zone === 'vault'),
                  ];
                });
              })
              .catch(() => {});
          }}
        />
        </Suspense>
      )}

      {contextMenu && (
        <ContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          document={contextMenu.doc}
          folders={folders}
          onClose={() => setContextMenu(null)}
          onOpen={setSelectedId}
          onOpenReader={openDocumentInReader}
          onToggleFavorite={handleToggleFavorite}
          onRename={handleRenameDocument}
          onMove={handleMoveDocument}
          onDelete={handleDeleteDocument}
          onRestore={handleRestoreDocument}
          onSanitizeBook={(doc) => {
            showToast(`Buscando capa e nome online de "${doc.title}"…`);
            void (async () => {
              try {
                const { cleanBookTitle, formatBookDisplayName } = await import(
                  './lib/filenameSanitizer'
                );
                const meta = await fetchBookMetadataOnline(doc.title, doc.author);
                if (!meta) {
                  showToast('Nenhum metadado online encontrado para este livro.');
                  return;
                }
                const isPt = meta.language === 'Português';
                const safeTitle = meta.title && isPt ? meta.title : cleanBookTitle(doc.title);
                const nextTitle =
                  !isPt && safeTitle.includes(' — ')
                    ? safeTitle
                    : formatBookDisplayName(safeTitle, meta.author ?? doc.author);
                if (nextTitle && nextTitle !== doc.title) {
                  handleRenameDocument(doc.id, nextTitle);
                }
                if (isTauriRuntime()) {
                  void invokeCommand('set_setting', {
                    key: `meta.${doc.id}`,
                    value: JSON.stringify(meta),
                  }).catch(() => {});
                } else {
                  try {
                    localStorage.setItem(`cerne.meta.${doc.id}`, JSON.stringify(meta));
                  } catch {
                    // ignore
                  }
                }
                if (meta.coverUrl) {
                  const dataUrl = await fetchCoverAsDataUrl(meta.coverUrl);
                  if (dataUrl) {
                    handleUpdateCover(doc.id, dataUrl);
                  }
                }
                showToast(`"${nextTitle}" sanitizado com sucesso!`);
              } catch {
                showToast('Falha ao sanitizar livro online.');
              }
            })();
          }}
          onOpenExternal={(doc) => {
            if (!isTauriRuntime() || doc.zone !== 'public') return;
            void invokeCommand<string>('open_in_external_viewer', {
              fileId: doc.id,
              page: doc.currentPage ?? null,
              percent: doc.readingPercent ?? null,
            })
              .then((msg) => showToast(msg))
              .catch((err) =>
                showToast(
                  typeof err === 'string' ? err : 'Falha ao abrir em visualizador externo.',
                ),
              );
          }}
        />
      )}

      <Suspense fallback={null}>
      {conflictDoc && (
        <ConflictModal
          document={conflictDoc}
          onClose={() => setConflictDocId(null)}
          onResolve={handleResolveConflict}
        />
      )}

      {helpOpen && <HelpModal open={helpOpen} onClose={() => setHelpOpen(false)} />}

      {onboardingOpen && (
      <OnboardingModal
        open={onboardingOpen}
        theme={theme}
        uiFontFamily={settings.uiFontFamily ?? 'noto-sans'}
        uiFontSize={settings.uiFontSize ?? 16}
        stacksPreset={settings.stacksPreset ?? 'detailed'}
        syncProvider={settings.syncProvider ?? 'local'}
        onChangeTheme={setTheme}
        onChangeTypography={(fontId, fontSize) =>
          setSettings((prev) => ({
            ...prev,
            uiFontFamily: fontId,
            uiFontSize: Math.min(24, Math.max(12, fontSize)),
          }))
        }
        onChangeStacksPreset={(preset) =>
          setSettings((prev) => ({ ...prev, stacksPreset: preset }))
        }
        onChangeSyncProvider={(provider) =>
          setSettings((prev) => ({ ...prev, syncProvider: provider }))
        }
        onComplete={() => {
          setSettings((prev) => ({ ...prev, onboardingDone: true }));
          setOnboardingOpen(false);
        }}
      />
      )}

      {paletteOpen && (
      <CommandPalette
        open={paletteOpen}
        documents={documents.filter((d) => !d.deletedAt)}
        vaultUnlocked={vaultUnlocked}
        onClose={() => setPaletteOpen(false)}
        onOpenDoc={openDocumentInReader}
        onSelectDoc={(id) => {
          const target = documents.find((d) => d.id === id);
          if (target) {
            setFormatFilter('ALL');
            setSearchQuery('');
            setActiveFilter({ kind: 'folder', folderId: target.folder });
          }
          setSelectedId(id);
        }}
        onNewNote={() => setNewNoteOpen(true)}
        onOpenAutoOrg={() => setAutoOrgOpen(true)}
        onToggleVault={() => {
          if (vaultUnlocked) {
            handleLockVault();
          } else {
            handleOpenVaultAction();
          }
        }}
        onToggleView={() => setViewMode((v) => (v === 'grid' ? 'list' : 'grid'))}
        onOpenSettings={() => setSettingsOpen(true)}
        onChangeTheme={setTheme}
      />
      )}

      {settingsOpen && (
      <SettingsModal
        open={settingsOpen}
        theme={theme}
        settings={settings}
        syncState={syncState}
        syncProgress={syncProgress}
        vaultUnlocked={vaultUnlocked}
        hasVaultHeader={hasVaultHeader}
        onClose={() => setSettingsOpen(false)}
        onChangeTheme={setTheme}
        onUpdateSettings={(next) => {
          if (next.defaultView !== settings.defaultView) {
            setViewMode(next.defaultView);
          }
          setSettings(next);
        }}
        onToggleSync={handleToggleSync}
        onToggleVault={() => {
          if (vaultUnlocked) {
            handleLockVault();
          } else {
            handleOpenVaultAction();
          }
        }}
        onOpenVaultSetup={() => setVaultSetupOpen(true)}
        onOpenOnboarding={() => setOnboardingOpen(true)}
        onLibraryChanged={() => {
          if (!isTauriRuntime()) return;
          scheduleSyncthingProgressPush(false);
          void invokeCommand<BackendLibrarySnapshot>('list_library')
            .then((snap) => {
              setFolders((prev) => [
                ...snap.folders,
                ...prev.filter((f) => f.zone === 'vault'),
              ]);
              setDocuments((prev) => {
                const favMap = new Map(prev.map((p) => [p.id, Boolean(p.favorite)]));
                return [
                  ...snap.documents.map((d) =>
                    mapBackendDoc(d, favMap.get(d.id) ?? false, recentOpenedMap[d.id] ?? 0),
                  ),
                  ...prev.filter((d) => d.zone === 'vault'),
                ];
              });
            })
            .catch(() => {});
        }}
      />
      )}

      {vaultModalOpen && (
      <VaultUnlockModal
        open={vaultModalOpen}
        hasVaultHeader={hasVaultHeader}
        onClose={() => setVaultModalOpen(false)}
        onUnlock={() => {
          setVaultUnlocked(true);
          setVaultModalOpen(false);
          if (isTauriRuntime()) {
            void hydrateVault();
          } else {
            const firstVaultFolder = folders.find((f) => f.zone === 'vault');
            if (firstVaultFolder) {
              setActiveFilter({ kind: 'folder', folderId: firstVaultFolder.id });
            }
          }
          showToast('Cofre E2EE destrancado');
        }}
        onOpenSetup={() => setVaultSetupOpen(true)}
      />
      )}

      {vaultSetupOpen && (
      <VaultSetupModal
        open={vaultSetupOpen}
        onClose={() => setVaultSetupOpen(false)}
        onComplete={() => {
          setHasVaultHeader(true);
          setVaultUnlocked(true);
          setVaultSetupOpen(false);
          if (isTauriRuntime()) {
            void hydrateVault();
          }
          showToast('Cofre E2EE criado e destrancado');
        }}
      />
      )}

      {newNoteOpen && (
      <NewNoteModal
        open={newNoteOpen}
        folders={folders}
        vaultUnlocked={vaultUnlocked}
        defaultFolderId={defaultNoteFolder}
        onClose={() => setNewNoteOpen(false)}
        onCreate={handleCreateNote}
      />
      )}

      {autoOrgOpen && (
      <AutoOrganizeModal
        open={autoOrgOpen}
        documents={documents.filter((d) => !d.deletedAt)}
        folders={folders}
        rules={rules}
        canUndo={undoSnapshot !== null}
        onUpdateRules={setRules}
        onApplyMoves={handleApplyMoves}
        onCreateTermFolder={handleCreateTermFolder}
        onUndo={handleUndoOrganize}
        onClose={() => setAutoOrgOpen(false)}
      />
      )}

      {sanitizeOpen && (
      <SanitizeLibraryModal
        open={sanitizeOpen}
        documents={documents}
        coverProgress={coverProgress}
        onClose={() => setSanitizeOpen(false)}
        onExtractCovers={(opts) => void handleExtractMissingCovers(opts)}
        onStopCovers={() => {
          coverCancelRef.current = true;
        }}
        onRenameDocument={handleRenameDocument}
        showToast={showToast}
        onLibraryChanged={() => {
          if (!isTauriRuntime()) return;
          scheduleSyncthingProgressPush(false);
          void invokeCommand<BackendLibrarySnapshot>('list_library')
            .then((snap) => {
              setFolders((prev) => [
                ...snap.folders,
                ...prev.filter((f) => f.zone === 'vault'),
              ]);
              setDocuments((prev) => {
                const favMap = new Map(prev.map((p) => [p.id, Boolean(p.favorite)]));
                return [
                  ...snap.documents.map((d) =>
                    mapBackendDoc(d, favMap.get(d.id) ?? false, recentOpenedMap[d.id] ?? 0),
                  ),
                  ...prev.filter((d) => d.zone === 'vault'),
                ];
              });
            })
            .catch(() => {});
        }}
      />
      )}
      </Suspense>

      {syncProgress && !settingsOpen && !readerDoc && (
        <div
          className="pointer-events-none fixed bottom-16 right-3 z-30 max-w-[220px] md:bottom-3"
          style={{ marginBottom: 'env(safe-area-inset-bottom)' }}
        >
          <SyncProgressCard progress={syncProgress} compact />
        </div>
      )}

      {coverProgress && (
        <div
          className="fixed bottom-16 left-3 right-3 z-40 flex flex-col gap-1.5 rounded-xl border border-surface-border bg-surface-card p-3 text-xs shadow-xl md:bottom-4 md:left-6 md:right-auto md:w-72"
          style={{ marginBottom: 'env(safe-area-inset-bottom)' }}
        >
          <div className="flex items-center justify-between gap-2">
            <span className="font-medium text-ink-primary">
              Buscando capas em 2º plano…
            </span>
            <button
              onClick={() => {
                coverCancelRef.current = true;
              }}
              className="text-[11px] font-medium text-warn hover:underline"
            >
              Parar
            </button>
          </div>
          <div className="h-1.5 w-full overflow-hidden rounded-full bg-surface-panel">
            <div
              className="h-full rounded-full bg-accent transition-[width] duration-150"
              style={{
                width: `${Math.round((coverProgress.current / Math.max(1, coverProgress.total)) * 100)}%`,
              }}
            />
          </div>
          <div className="text-[10px] tabular-nums text-ink-muted">
            {coverProgress.current} / {coverProgress.total} (
            {Math.round((coverProgress.current / Math.max(1, coverProgress.total)) * 100)}%)
          </div>
        </div>
      )}

      {importProgress && (
        <div
          className="fixed bottom-16 left-3 right-3 z-50 rounded-xl border border-surface-border bg-surface-card p-4 shadow-2xl sm:left-auto sm:right-6 sm:w-80"
          style={{ marginBottom: 'env(safe-area-inset-bottom)' }}
        >
          <div className="mb-1.5 flex items-center justify-between text-xs">
            <span className="truncate font-semibold text-ink-primary">
              Importando &ldquo;{importProgress.folder_name}&rdquo;
            </span>
            <span className="ml-2 shrink-0 tabular-nums text-ink-muted">
              {importProgress.current}/{importProgress.total} (
              {importProgress.total > 0
                ? Math.round((importProgress.current / importProgress.total) * 100)
                : 0}
              %)
            </span>
          </div>
          <div className="h-2 w-full overflow-hidden rounded-full bg-surface-panel">
            <div
              className="h-full rounded-full bg-accent transition-[width] duration-150"
              style={{
                width: `${
                  importProgress.total > 0
                    ? Math.min(100, Math.round((importProgress.current / importProgress.total) * 100))
                    : 0
                }%`,
              }}
            />
          </div>
          <div className="mt-1.5 flex items-center justify-between gap-2 text-[11px] text-ink-muted">
            <span className="truncate">{importProgress.filename || 'Preparando arquivos...'}</span>
            {importProgress.skipped > 0 && (
              <span className="shrink-0 text-warn">{importProgress.skipped} ignorado(s)</span>
            )}
          </div>
        </div>
      )}

      <ToastHost />
      <ConfirmHost />
    </div>
  );
}

export default App;
