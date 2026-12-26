import { CloudOff, FilePlus2, LayoutGrid, List, RefreshCw, Search, Upload } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { DetailPanel } from './components/DetailPanel';
import { DocumentList } from './components/DocumentList';
import { NewNoteModal } from './components/NewNoteModal';
import { Sidebar, type NavFilter } from './components/Sidebar';
import { VaultUnlockModal } from './components/VaultUnlockModal';
import {
  INITIAL_DOCUMENTS,
  INITIAL_FOLDERS,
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
  const [searchQuery, setSearchQuery] = useState('');
  const [viewMode, setViewMode] = useState<'list' | 'grid'>('grid');
  const [selectedId, setSelectedId] = useState<string | null>(INITIAL_DOCUMENTS[0].id);
  const [vaultUnlocked, setVaultUnlocked] = useState(false);
  const [vaultModalOpen, setVaultModalOpen] = useState(false);
  const [newNoteOpen, setNewNoteOpen] = useState(false);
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
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const filteredDocuments = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return documents.filter((doc) => {
      if (doc.zone === 'vault' && !vaultUnlocked) return false;

      if (activeFilter.kind === 'all' && doc.zone !== 'public') return false;
      if (activeFilter.kind === 'recent' && doc.zone !== 'public') return false;
      if (activeFilter.kind === 'favorites' && !doc.favorite) return false;
      if (activeFilter.kind === 'conflicts' && !doc.conflict) return false;
      if (activeFilter.kind === 'format' && doc.format !== activeFilter.format) return false;
      if (activeFilter.kind === 'folder' && doc.folder !== activeFilter.folderId) return false;

      if (!q) return true;
      return (
        doc.title.toLowerCase().includes(q) ||
        (doc.author?.toLowerCase().includes(q) ?? false) ||
        doc.logicalPath.toLowerCase().includes(q) ||
        doc.excerpt.toLowerCase().includes(q)
      );
    });
  }, [documents, activeFilter, searchQuery, vaultUnlocked]);

  const selectedDoc = useMemo(
    () => filteredDocuments.find((d) => d.id === selectedId) ?? null,
    [filteredDocuments, selectedId],
  );

  const heading = useMemo(() => {
    switch (activeFilter.kind) {
      case 'all':
        return 'Todos os itens';
      case 'recent':
        return 'Recentes';
      case 'favorites':
        return 'Favoritos';
      case 'conflicts':
        return 'Conflitos';
      case 'format':
        return `Tipo: ${activeFilter.format}`;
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

  const defaultNoteFolder =
    activeFilter.kind === 'folder' ? activeFilter.folderId : 'notas';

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
        {/* Top bar */}
        <header className="flex h-14 shrink-0 items-center justify-between gap-3 border-b border-surface-border bg-surface-bg px-5">
          <div className="flex min-w-0 flex-1 items-center gap-2 rounded-lg border border-surface-border bg-surface-card px-3 py-1.5">
            <Search className="h-4 w-4 shrink-0 text-ink-muted" />
            <input
              ref={searchRef}
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder="Buscar títulos, autores, caminhos e conteúdo (FTS5)..."
              className="w-full bg-transparent text-sm text-ink-primary outline-none placeholder:text-ink-muted"
            />
            <kbd className="hidden rounded border border-surface-border px-1.5 py-0.5 text-[10px] font-medium text-ink-muted sm:inline">
              Ctrl K
            </kbd>
          </div>

          <div className="flex items-center gap-2">
            <button
              onClick={handleToggleSync}
              className="hidden items-center gap-1.5 rounded-lg border border-surface-border bg-surface-card px-2.5 py-1.5 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover lg:flex"
              title="Status de sincronização (arquivos + páginas de leitura)"
            >
              {syncState === 'offline' ? (
                <>
                  <CloudOff className="h-3.5 w-3.5 text-ink-muted" />
                  Offline
                </>
              ) : (
                <>
                  <RefreshCw
                    className={`h-3.5 w-3.5 text-accent ${syncState === 'syncing' ? 'animate-spin' : ''}`}
                  />
                  {syncState === 'syncing' ? 'Sincronizando' : 'Sincronizado'}
                </>
              )}
            </button>
            <button
              onClick={() => setNewNoteOpen(true)}
              className="flex items-center gap-1.5 rounded-lg border border-surface-border bg-surface-card px-2.5 py-1.5 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
            >
              <FilePlus2 className="h-3.5 w-3.5" />
              Nova nota
            </button>
            <button className="flex items-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 text-xs font-medium text-accent-ink transition hover:opacity-90">
              <Upload className="h-3.5 w-3.5" />
              Importar
            </button>
          </div>
        </header>

        {/* Subheader */}
        <div className="flex items-center justify-between border-b border-surface-border px-5 py-2.5">
          <div className="flex items-baseline gap-2">
            <h1 className="text-sm font-semibold text-ink-primary">{heading}</h1>
            <span className="text-xs text-ink-muted">
              {filteredDocuments.length}{' '}
              {filteredDocuments.length === 1 ? 'item' : 'itens'}
            </span>
          </div>
          <div className="flex items-center rounded-lg border border-surface-border bg-surface-card p-0.5">
            <button
              onClick={() => setViewMode('list')}
              className={`rounded p-1 transition ${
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
              className={`rounded p-1 transition ${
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
    </div>
  );
}

export default App;
