import { CloudOff, FilePlus2, LayoutGrid, List, RefreshCw, Search, Sparkles, Upload } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { AutoOrganizeModal } from './components/AutoOrganizeModal';
import { DetailPanel } from './components/DetailPanel';
import { DocumentList } from './components/DocumentList';
import { NewNoteModal } from './components/NewNoteModal';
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

export function App() {
  const [folders, setFolders] = useState<FolderItem[]>(INITIAL_FOLDERS);
  const [documents, setDocuments] = useState<LibraryDocument[]>(INITIAL_DOCUMENTS);
  const [activeFilter, setActiveFilter] = useState<NavFilter>({ kind: 'all' });
  const [formatFilter, setFormatFilter] = useState<DocFormat | 'ALL'>('ALL');
  const [searchQuery, setSearchQuery] = useState('');
  const [viewMode, setViewMode] = useState<'list' | 'grid'>('grid');
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [vaultUnlocked, setVaultUnlocked] = useState(false);
  const [vaultModalOpen, setVaultModalOpen] = useState(false);
  const [newNoteOpen, setNewNoteOpen] = useState(false);
  const [autoOrgOpen, setAutoOrgOpen] = useState(false);
  const [rules, setRules] = useState<AutoRule[]>(DEFAULT_AUTO_RULES);
  const [undoSnapshot, setUndoSnapshot] = useState<{
    folders: FolderItem[];
    documents: LibraryDocument[];
  } | null>(null);
  const [syncState, setSyncState] = useState<SyncState>('offline');
  const [theme, setTheme] = useState<ThemeId>(loadSavedTheme);
  const searchRef = useRef<HTMLInputElement>(null);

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
        searchRef.current?.focus();
      }
      if (e.key === 'Escape') {
        setSelectedId(null);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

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
    let nextFolders = [...folders];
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

  const handleToggleSync = () => {
    setSyncState((prev) => {
      if (prev === 'offline') return 'syncing';
      if (prev === 'syncing') return 'synced';
      return 'offline';
    });
  };

  const defaultNoteFolder = activeFilter.kind === 'folder' ? activeFilter.folderId : 'notas';

  return (
    <div className="flex h-screen w-screen overflow-hidden bg-surface-bg text-ink-primary">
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
        syncState={syncState}
        onToggleSync={handleToggleSync}
        theme={theme}
        onChangeTheme={setTheme}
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
            <kbd className="hidden text-[10px] text-ink-muted sm:inline">⌘K</kbd>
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
            <button
              className="flex items-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 text-xs font-medium text-accent-ink transition hover:opacity-90"
              title="Importar arquivo"
            >
              <Upload className="h-3.5 w-3.5" />
              <span className="hidden sm:inline">Importar</span>
            </button>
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
          <DocumentList
            documents={filteredDocuments}
            selectedId={selectedId}
            onSelect={setSelectedId}
            viewMode={viewMode}
          />
        </div>
      </main>

      {selectedDoc && (
        <DetailPanel
          document={selectedDoc}
          onClose={() => setSelectedId(null)}
          onToggleFavorite={handleToggleFavorite}
          onUpdateCover={handleUpdateCover}
        />
      )}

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
