import {
  ChevronDown,
  ChevronRight,
  CloudOff,
  FilePlus2,
  LayoutGrid,
  List,
  RefreshCw,
  Search,
  Sparkles,
  Upload,
} from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { AutoOrganizeModal } from './components/AutoOrganizeModal';
import { CommandPalette } from './components/CommandPalette';
import { ContextMenu } from './components/ContextMenu';
import { DetailPanel } from './components/DetailPanel';
import { DocumentList } from './components/DocumentList';
import { NewNoteModal } from './components/NewNoteModal';
import { ReaderView } from './components/ReaderView';
import {
  DEFAULT_SETTINGS,
  SettingsModal,
  type AppSettings,
} from './components/SettingsModal';
import { Sidebar, type NavFilter } from './components/Sidebar';
import { VaultUnlockModal } from './components/VaultUnlockModal';
import { DEFAULT_AUTO_RULES, type AutoRule, type MoveSuggestion } from './lib/autoOrganize';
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

function loadSavedTheme(): ThemeId {
  try {
    const saved = localStorage.getItem('cerne-theme') as ThemeId | null;
    if (saved) return saved;
  } catch {
    // ignore
  }
  return 'cerne-dark';
}

function formatFromFilename(name: string): DocFormat {
  const lower = name.toLowerCase();
  if (lower.endsWith('.pdf')) return 'PDF';
  if (lower.endsWith('.epub')) return 'EPUB';
  if (lower.endsWith('.docx')) return 'DOCX';
  if (lower.endsWith('.md')) return 'MD';
  return 'TXT';
}

function loadSavedSettings(): AppSettings {
  try {
    const raw = localStorage.getItem('cerne-settings');
    if (raw) return { ...DEFAULT_SETTINGS, ...(JSON.parse(raw) as Partial<AppSettings>) };
  } catch {
    // ignore
  }
  return DEFAULT_SETTINGS;
}

export function App() {
  const [settings, setSettings] = useState<AppSettings>(loadSavedSettings);
  const [folders, setFolders] = useState<FolderItem[]>(INITIAL_FOLDERS);
  const [documents, setDocuments] = useState<LibraryDocument[]>(INITIAL_DOCUMENTS);
  const [activeFilter, setActiveFilter] = useState<NavFilter>({ kind: 'all' });
  const [formatFilter, setFormatFilter] = useState<DocFormat | 'ALL'>('ALL');
  const [searchQuery, setSearchQuery] = useState('');
  const [viewMode, setViewMode] = useState<'list' | 'grid'>(() => loadSavedSettings().defaultView);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [readerDocId, setReaderDocId] = useState<string | null>(null);
  const [vaultUnlocked, setVaultUnlocked] = useState(false);
  const [vaultModalOpen, setVaultModalOpen] = useState(false);
  const [newNoteOpen, setNewNoteOpen] = useState(false);
  const [autoOrgOpen, setAutoOrgOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [continueOpen, setContinueOpen] = useState(true);
  const [fileDropActive, setFileDropActive] = useState(false);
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
  const searchRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    try {
      localStorage.setItem('cerne-settings', JSON.stringify(settings));
    } catch {
      // ignore
    }
  }, [settings]);

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
    try {
      localStorage.setItem('cerne-theme', theme);
    } catch {
      // ignore
    }
  }, [theme]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setPaletteOpen((open) => !open);
      }
      if (e.key === 'Escape' && !paletteOpen) {
        setSelectedId(null);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [paletteOpen]);

  const continueReadingDocs = useMemo(
    () =>
      documents
        .filter((d) => d.zone === 'public' && d.readingPercent > 0 && d.readingPercent < 100)
        .slice(0, 3),
    [documents],
  );

  const filteredDocuments = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return documents.filter((doc) => {
      if (doc.zone === 'vault' && !vaultUnlocked) return false;
      if (formatFilter !== 'ALL' && doc.format !== formatFilter) return false;

      if (activeFilter.kind === 'all' && doc.zone !== 'public') return false;
      if (activeFilter.kind === 'recent' && doc.zone !== 'public') return false;
      if (activeFilter.kind === 'favorites' && !doc.favorite) return false;
      if (activeFilter.kind === 'conflicts' && !doc.conflict) return false;
      if (activeFilter.kind === 'folder' && doc.folder !== activeFilter.folderId) return false;

      if (!q) return true;
      return (
        doc.title.toLowerCase().includes(q) ||
        (doc.author?.toLowerCase().includes(q) ?? false) ||
        doc.logicalPath.toLowerCase().includes(q) ||
        doc.excerpt.toLowerCase().includes(q)
      );
    });
  }, [documents, activeFilter, formatFilter, searchQuery, vaultUnlocked]);

  const selectedDoc = useMemo(
    () => filteredDocuments.find((d) => d.id === selectedId) ?? null,
    [filteredDocuments, selectedId],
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
      case 'format':
        return activeFilter.format;
      case 'folder':
        return folders.find((f) => f.id === activeFilter.folderId)?.name ?? 'Pasta';
    }
  }, [activeFilter, folders]);

  const handleLockVault = () => {
    setVaultUnlocked(false);
    if (
      activeFilter.kind === 'folder' &&
      folders.find((f) => f.id === activeFilter.folderId)?.zone === 'vault'
    ) {
      setActiveFilter({ kind: 'all' });
    }
  };

  const handleCreateFolder = (zone: Zone) => {
    const name = window.prompt(
      zone === 'vault' ? 'Nome da nova pasta no Cofre:' : 'Nome da nova pasta:',
    );
    const trimmed = name?.trim();
    if (!trimmed) return;
    const id = `${zone}-${Date.now()}`;
    setFolders((prev) => [...prev, { id, name: trimmed, zone }]);
    setActiveFilter({ kind: 'folder', folderId: id });
  };

  const handleRenameFolder = (id: string, name: string) => {
    setFolders((prev) => prev.map((f) => (f.id === id ? { ...f, name } : f)));
    setDocuments((prev) =>
      prev.map((d) => {
        if (d.folder !== id) return d;
        const filename = d.logicalPath.split('/').pop() ?? d.logicalPath;
        return { ...d, logicalPath: `${name}/${filename}` };
      }),
    );
  };

  const handleDeleteFolder = (id: string) => {
    const target = folders.find((f) => f.id === id);
    if (!target) return;
    const fallback = folders.find((f) => f.zone === target.zone && f.id !== id);
    setFolders((prev) => prev.filter((f) => f.id !== id));
    if (fallback) {
      setDocuments((prev) =>
        prev.map((d) => {
          if (d.folder !== id) return d;
          const filename = d.logicalPath.split('/').pop() ?? d.logicalPath;
          return { ...d, folder: fallback.id, logicalPath: `${fallback.name}/${filename}` };
        }),
      );
    } else {
      setDocuments((prev) => prev.filter((d) => d.folder !== id));
    }
    if (activeFilter.kind === 'folder' && activeFilter.folderId === id) {
      setActiveFilter({ kind: 'all' });
    }
  };

  const handleMoveDocument = (docId: string, folderId: string) => {
    const target = folders.find((f) => f.id === folderId);
    if (!target) return;
    setDocuments((prev) =>
      prev.map((d) => {
        if (d.id !== docId) return d;
        const filename = d.logicalPath.split('/').pop() ?? d.logicalPath;
        return {
          ...d,
          zone: target.zone,
          folder: folderId,
          logicalPath: `${target.name}/${filename}`,
        };
      }),
    );
  };

  const handleRenameDocument = (docId: string) => {
    const doc = documents.find((d) => d.id === docId);
    if (!doc) return;
    const next = window.prompt('Novo título:', doc.title)?.trim();
    if (!next) return;
    setDocuments((prev) =>
      prev.map((d) => (d.id === docId ? { ...d, title: next } : d)),
    );
  };

  const handleDeleteDocument = (docId: string) => {
    setDocuments((prev) => prev.filter((d) => d.id !== docId));
    if (selectedId === docId) setSelectedId(null);
  };

  const handleImportFiles = (fileList: FileList) => {
    const targetFolder =
      activeFilter.kind === 'folder'
        ? folders.find((f) => f.id === activeFilter.folderId)
        : folders.find((f) => f.id === 'livros') ?? folders[0];
    if (!targetFolder) return;

    const imported: LibraryDocument[] = Array.from(fileList).map((file, idx) => {
      const format = formatFromFilename(file.name);
      const title = file.name.replace(/\.[^.]+$/, '');
      return {
        id: `imp-${Date.now()}-${idx}`,
        zone: targetFolder.zone,
        title,
        logicalPath: `${targetFolder.name}/${file.name}`,
        folder: targetFolder.id,
        format,
        sizeBytes: file.size,
        updatedAt: 'Agora',
        readingPercent: 0,
        downloaded: true,
        excerpt: `Arquivo importado localmente (${file.name}). Pronto para indexação FTS5 quando conectado ao Tauri.`,
      };
    });
    setDocuments((prev) => [...imported, ...prev]);
    if (imported[0]) setSelectedId(imported[0].id);
  };

  const handleCreateNote = (payload: {
    title: string;
    content: string;
    folderId: string;
    zone: Zone;
  }) => {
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
      excerpt: payload.content || 'Nota vazia pronta para edição.',
    };
    setDocuments((prev) => [newDoc, ...prev]);
    setActiveFilter({ kind: 'folder', folderId: payload.folderId });
    setSelectedId(newDoc.id);
  };

  const handleApplyMoves = (moves: MoveSuggestion[]) => {
    setUndoSnapshot({ folders, documents });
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
  };

  const handleCreateTermFolder = (term: string, docIds: string[]) => {
    setUndoSnapshot({ folders, documents });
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
  };

  const handleUndoOrganize = () => {
    if (!undoSnapshot) return;
    setFolders(undoSnapshot.folders);
    setDocuments(undoSnapshot.documents);
    setUndoSnapshot(null);
  };

  const handleToggleFavorite = (id: string) => {
    setDocuments((prev) => prev.map((d) => (d.id === id ? { ...d, favorite: !d.favorite } : d)));
  };

  const handleUpdateCover = (id: string, coverUrl: string) => {
    setDocuments((prev) => prev.map((d) => (d.id === id ? { ...d, coverUrl } : d)));
  };

  const handleUpdateProgress = (
    id: string,
    percent: number,
    page: number,
    totalPages: number,
  ) => {
    setDocuments((prev) =>
      prev.map((d) =>
        d.id === id ? { ...d, readingPercent: percent, currentPage: page, totalPages } : d,
      ),
    );
  };

  const handleUpdateContent = (id: string, content: string) => {
    const sizeBytes = Math.max(64, new Blob([content]).size);
    setDocuments((prev) =>
      prev.map((d) =>
        d.id === id ? { ...d, excerpt: content, sizeBytes, updatedAt: 'Agora' } : d,
      ),
    );
  };

  const readerDoc = useMemo(
    () => documents.find((d) => d.id === readerDocId) ?? null,
    [documents, readerDocId],
  );

  const handleToggleSync = () => {
    setSyncState((prev) => {
      if (prev === 'offline') return 'syncing';
      if (prev === 'syncing') return 'synced';
      return 'offline';
    });
  };

  const defaultNoteFolder = activeFilter.kind === 'folder' ? activeFilter.folderId : 'notas';
  const showContinueShelf =
    settings.showContinueShelf &&
    activeFilter.kind === 'all' &&
    !searchQuery.trim() &&
    continueReadingDocs.length > 0;

  return (
    <div
      className="relative flex h-screen w-screen overflow-hidden bg-surface-bg text-ink-primary"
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
        <div className="pointer-events-none fixed inset-0 z-50 flex items-center justify-center bg-black/45 backdrop-blur-sm">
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
        onSelectFilter={setActiveFilter}
        vaultUnlocked={vaultUnlocked}
        onOpenVaultModal={() => setVaultModalOpen(true)}
        onLockVault={handleLockVault}
        onCreateFolder={handleCreateFolder}
        onRenameFolder={handleRenameFolder}
        onDeleteFolder={handleDeleteFolder}
        onDropDocumentOnFolder={handleMoveDocument}
        syncState={syncState}
        onToggleSync={handleToggleSync}
        theme={theme}
        onChangeTheme={setTheme}
        onOpenSettings={() => setSettingsOpen(true)}
      />

      <main className="flex min-w-0 flex-1 flex-col">
        {/* Top bar minimalista */}
        <header className="flex h-14 shrink-0 items-center justify-between gap-3 px-6 pt-1">
          <div className="flex min-w-0 flex-1 items-center gap-2 rounded-lg bg-surface-panel/70 px-3 py-1.5 transition focus-within:ring-1 focus-within:ring-accent/50">
            <Search className="h-4 w-4 shrink-0 text-ink-muted" />
            <input
              ref={searchRef}
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder="Buscar..."
              className="w-full bg-transparent text-sm text-ink-primary outline-none placeholder:text-ink-muted"
            />
            <button
              onClick={() => setPaletteOpen(true)}
              className="hidden rounded px-1.5 py-0.5 text-[10px] text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary sm:inline"
              title="Abrir paleta de comandos"
            >
              ⌘K
            </button>
          </div>

          <div className="flex items-center gap-1.5">
            <button
              onClick={() => setNewNoteOpen(true)}
              className="flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
              title="Nova nota"
            >
              <FilePlus2 className="h-3.5 w-3.5" />
              <span className="hidden sm:inline">Nota</span>
            </button>
            <button
              onClick={() => setAutoOrgOpen(true)}
              className="flex items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
              title="Auto-organizar"
            >
              <Sparkles className="h-3.5 w-3.5" />
              <span className="hidden sm:inline">Organizar</span>
            </button>
            <label
              className="flex cursor-pointer items-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 text-xs font-medium text-accent-ink transition hover:opacity-90"
              title="Importar arquivo"
            >
              <Upload className="h-3.5 w-3.5" />
              <span className="hidden sm:inline">Importar</span>
              <input
                type="file"
                multiple
                accept=".pdf,.epub,.docx,.md,.txt"
                className="hidden"
                onChange={(e) => {
                  if (e.target.files?.length) handleImportFiles(e.target.files);
                  e.target.value = '';
                }}
              />
            </label>
          </div>
        </header>

        {/* Subheader: título + filtro compacto de tipos + lista/grade */}
        <div className="flex items-center justify-between gap-3 border-b border-surface-border/70 px-6 py-2.5">
          <div className="flex items-center gap-3">
            <h1 className="text-sm font-semibold text-ink-primary">{heading}</h1>
            <select
              value={formatFilter}
              onChange={(e) => setFormatFilter(e.target.value as DocFormat | 'ALL')}
              aria-label="Filtrar por tipo de arquivo"
              className="rounded-md bg-transparent px-1.5 py-0.5 text-xs text-ink-muted outline-none transition hover:bg-surface-hover hover:text-ink-primary"
            >
              <option value="ALL">Todos os tipos</option>
              {ALL_FORMATS.map((fmt) => (
                <option key={fmt} value={fmt}>
                  {fmt}
                </option>
              ))}
            </select>
          </div>

          <div className="flex items-center gap-1">
            <button
              onClick={handleToggleSync}
              className="mr-1 hidden items-center gap-1 rounded-md px-1.5 py-1 text-[11px] text-ink-muted transition hover:bg-surface-hover lg:flex"
              title="Sincronização de arquivos e páginas"
            >
              {syncState === 'offline' ? (
                <CloudOff className="h-3.5 w-3.5" />
              ) : (
                <RefreshCw
                  className={`h-3.5 w-3.5 text-accent ${syncState === 'syncing' ? 'animate-spin' : ''}`}
                />
              )}
            </button>
            <button
              onClick={() => setViewMode('list')}
              className={`rounded-md p-1.5 transition ${
                viewMode === 'list'
                  ? 'bg-surface-hover text-ink-primary'
                  : 'text-ink-muted hover:text-ink-primary'
              }`}
              aria-label="Visualização em lista"
            >
              <List className="h-3.5 w-3.5" />
            </button>
            <button
              onClick={() => setViewMode('grid')}
              className={`rounded-md p-1.5 transition ${
                viewMode === 'grid'
                  ? 'bg-surface-hover text-ink-primary'
                  : 'text-ink-muted hover:text-ink-primary'
              }`}
              aria-label="Visualização em grade com capas"
            >
              <LayoutGrid className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>

        {/* Content */}
        <div className="flex-1 overflow-y-auto">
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
                <div className="mt-3 grid grid-cols-1 gap-3 sm:grid-cols-3">
                  {continueReadingDocs.map((doc) => (
                    <button
                      key={doc.id}
                      onClick={() => setSelectedId(doc.id)}
                      className="flex flex-col justify-between rounded-xl border border-surface-border/80 bg-surface-card p-3 text-left transition hover:border-accent/50 hover:bg-surface-hover/50"
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-[10px] font-semibold tracking-wider text-ink-muted">
                          {doc.format}
                        </span>
                        <span className="text-[10px] text-accent">{doc.readingPercent}%</span>
                      </div>
                      <p className="mt-1.5 truncate text-xs font-medium text-ink-primary">
                        {doc.title}
                      </p>
                      <div className="mt-2 h-0.5 w-full overflow-hidden rounded-full bg-surface-border">
                        <div
                          className="h-full rounded-full bg-accent"
                          style={{ width: `${doc.readingPercent}%` }}
                        />
                      </div>
                    </button>
                  ))}
                </div>
              )}
            </section>
          )}

          <DocumentList
            documents={filteredDocuments}
            selectedId={selectedId}
            onSelect={setSelectedId}
            onContextMenu={(e, doc) => setContextMenu({ x: e.clientX, y: e.clientY, doc })}
            viewMode={viewMode}
          />
        </div>
      </main>

      {selectedDoc && (
        <DetailPanel
          document={selectedDoc}
          onClose={() => setSelectedId(null)}
          onOpenReader={(id) => setReaderDocId(id)}
          onToggleFavorite={handleToggleFavorite}
          onUpdateCover={handleUpdateCover}
        />
      )}

      {readerDoc && (
        <ReaderView
          document={readerDoc}
          onClose={() => setReaderDocId(null)}
          onUpdateProgress={handleUpdateProgress}
          onUpdateContent={handleUpdateContent}
        />
      )}

      {contextMenu && (
        <ContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          document={contextMenu.doc}
          folders={folders}
          onClose={() => setContextMenu(null)}
          onOpen={setSelectedId}
          onToggleFavorite={handleToggleFavorite}
          onRename={handleRenameDocument}
          onMove={handleMoveDocument}
          onDelete={handleDeleteDocument}
        />
      )}

      <CommandPalette
        open={paletteOpen}
        documents={documents}
        vaultUnlocked={vaultUnlocked}
        onClose={() => setPaletteOpen(false)}
        onSelectDoc={setSelectedId}
        onNewNote={() => setNewNoteOpen(true)}
        onOpenAutoOrg={() => setAutoOrgOpen(true)}
        onToggleVault={() => {
          if (vaultUnlocked) {
            handleLockVault();
          } else {
            setVaultModalOpen(true);
          }
        }}
        onToggleView={() => setViewMode((v) => (v === 'grid' ? 'list' : 'grid'))}
        onOpenSettings={() => setSettingsOpen(true)}
        onChangeTheme={setTheme}
      />

      <SettingsModal
        open={settingsOpen}
        theme={theme}
        settings={settings}
        syncState={syncState}
        vaultUnlocked={vaultUnlocked}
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
            setVaultModalOpen(true);
          }
        }}
      />

      <VaultUnlockModal
        open={vaultModalOpen}
        onClose={() => setVaultModalOpen(false)}
        onUnlock={() => {
          setVaultUnlocked(true);
          setVaultModalOpen(false);
          setActiveFilter({ kind: 'folder', folderId: 'vault-pessoal' });
        }}
      />

      <NewNoteModal
        open={newNoteOpen}
        folders={folders}
        vaultUnlocked={vaultUnlocked}
        defaultFolderId={defaultNoteFolder}
        onClose={() => setNewNoteOpen(false)}
        onCreate={handleCreateNote}
      />

      <AutoOrganizeModal
        open={autoOrgOpen}
        documents={documents}
        folders={folders}
        rules={rules}
        canUndo={undoSnapshot !== null}
        onUpdateRules={setRules}
        onApplyMoves={handleApplyMoves}
        onCreateTermFolder={handleCreateTermFolder}
        onUndo={handleUndoOrganize}
        onClose={() => setAutoOrgOpen(false)}
      />
    </div>
  );
}

export default App;
