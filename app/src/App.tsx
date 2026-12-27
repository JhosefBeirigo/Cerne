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
  Trash2,
  Upload,
} from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AutoOrganizeModal } from './components/AutoOrganizeModal';
import { CommandPalette } from './components/CommandPalette';
import { ConflictModal, type ConflictResolution } from './components/ConflictModal';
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
import { Toast, type ToastMessage } from './components/Toast';
import { VaultSetupModal } from './components/VaultSetupModal';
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
import { invokeCommand, isTauriRuntime } from './lib/tauriBridge';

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
    reading_percent: number;
    downloaded: boolean;
    excerpt: string;
  }[];
}

function loadSavedTheme(): ThemeId {
  try {
    const saved = localStorage.getItem('cerne-theme');
    if (
      saved &&
      [
        'cerne-dark',
        'cerne-light',
        'dracula',
        'catppuccin-mocha',
        'catppuccin-latte',
        'nord',
        'gruvbox-dark',
        'solarized-light',
      ].includes(saved)
    ) {
      return saved as ThemeId;
    }
  } catch {
    // ignore
  }
  return 'cerne-dark';
}

function loadSavedSettings(): AppSettings {
  try {
    const raw = localStorage.getItem('cerne-settings');
    if (raw) {
      const parsed = JSON.parse(raw) as Record<string, unknown>;
      if (parsed && typeof parsed === 'object') {
        const indexedFormats = Array.isArray(parsed.indexedFormats)
          ? (parsed.indexedFormats.filter(
              (f): f is DocFormat =>
                typeof f === 'string' && ALL_FORMATS.includes(f as DocFormat),
            ))
          : DEFAULT_SETTINGS.indexedFormats;
        return {
          defaultView: parsed.defaultView === 'list' ? 'list' : 'grid',
          showContinueShelf:
            typeof parsed.showContinueShelf === 'boolean'
              ? parsed.showContinueShelf
              : DEFAULT_SETTINGS.showContinueShelf,
          syncReadingProgress:
            typeof parsed.syncReadingProgress === 'boolean'
              ? parsed.syncReadingProgress
              : DEFAULT_SETTINGS.syncReadingProgress,
          syncIntervalMinutes:
            typeof parsed.syncIntervalMinutes === 'number' &&
            Number.isFinite(parsed.syncIntervalMinutes)
              ? parsed.syncIntervalMinutes
              : DEFAULT_SETTINGS.syncIntervalMinutes,
          maxIndexMb:
            typeof parsed.maxIndexMb === 'number' && Number.isFinite(parsed.maxIndexMb)
              ? parsed.maxIndexMb
              : DEFAULT_SETTINGS.maxIndexMb,
          indexedFormats,
          ocrEnabled:
            typeof parsed.ocrEnabled === 'boolean'
              ? parsed.ocrEnabled
              : DEFAULT_SETTINGS.ocrEnabled,
        };
      }
    }
  } catch {
    // ignore
  }
  return DEFAULT_SETTINGS;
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
  const [folders, setFolders] = useState<FolderItem[]>(INITIAL_FOLDERS);
  const [documents, setDocuments] = useState<LibraryDocument[]>(INITIAL_DOCUMENTS);
  const [activeFilter, setActiveFilter] = useState<NavFilter>({ kind: 'all' });
  const [formatFilter, setFormatFilter] = useState<DocFormat | 'ALL'>('ALL');
  const [sortBy, setSortBy] = useState<SortBy>('recent');
  const [searchQuery, setSearchQuery] = useState('');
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
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [continueOpen, setContinueOpen] = useState(true);
  const [fileDropActive, setFileDropActive] = useState(false);
  const [toast, setToast] = useState<ToastMessage | null>(null);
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

  const showToast = useCallback((text: string, onUndo?: () => void) => {
    const id = Date.now();
    setToast({ id, text, onUndo });
    window.setTimeout(() => {
      setToast((cur) => (cur?.id === id ? null : cur));
    }, 4500);
  }, []);

  // Hidrata dados reais quando rodando dentro do shell Tauri v2.
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let cancelled = false;
    void (async () => {
      try {
        const [snap, vStatus] = await Promise.all([
          invokeCommand<BackendLibrarySnapshot>('list_library'),
          invokeCommand<{ has_header: boolean; unlocked: boolean }>('vault_status'),
        ]);
        if (cancelled) return;
        setFolders(snap.folders);
        setDocuments(
          snap.documents.map((d) => ({
            id: d.id,
            zone: d.zone,
            title: d.title,
            logicalPath: d.logical_path,
            folder: d.folder,
            format: d.format,
            sizeBytes: d.size_bytes,
            updatedAt: 'Local',
            readingPercent: Math.round(d.reading_percent),
            downloaded: d.downloaded,
            excerpt: d.excerpt,
          })),
        );
        setHasVaultHeader(vStatus.has_header);
        setVaultUnlocked(vStatus.unlocked);
      } catch {
        // mantém fallback local se o backend ainda não responder
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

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
        !autoOrgOpen &&
        !newNoteOpen &&
        !vaultModalOpen &&
        !vaultSetupOpen
      ) {
        setSelectedId(null);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    paletteOpen,
    readerDocId,
    conflictDocId,
    settingsOpen,
    autoOrgOpen,
    newNoteOpen,
    vaultModalOpen,
    vaultSetupOpen,
  ]);

  const continueReadingDocs = useMemo(
    () =>
      documents
        .filter(
          (d) =>
            d.zone === 'public' &&
            !d.deletedAt &&
            d.readingPercent > 0 &&
            d.readingPercent < 100,
        )
        .slice(0, 3),
    [documents],
  );

  const filteredDocuments = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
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
      }

      if (!q) return true;
      return (
        doc.title.toLowerCase().includes(q) ||
        (doc.author?.toLowerCase().includes(q) ?? false) ||
        doc.logicalPath.toLowerCase().includes(q) ||
        doc.excerpt.toLowerCase().includes(q)
      );
    });

    if (sortBy === 'title') {
      return [...list].sort((a, b) => a.title.localeCompare(b.title, 'pt-BR'));
    }
    if (sortBy === 'progress') {
      return [...list].sort((a, b) => b.readingPercent - a.readingPercent);
    }
    return list;
  }, [documents, activeFilter, formatFilter, sortBy, searchQuery, vaultUnlocked]);

  const selectedDoc = useMemo(
    () => filteredDocuments.find((d) => d.id === selectedId) ?? null,
    [filteredDocuments, selectedId],
  );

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
      case 'folder':
        return folders.find((f) => f.id === activeFilter.folderId)?.name ?? 'Pasta';
    }
  }, [activeFilter, folders]);

  const handleLockVault = () => {
    if (isTauriRuntime()) {
      void invokeCommand('vault_lock').catch(() => {});
    }
    setVaultUnlocked(false);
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
    if (isTauriRuntime() && folder.zone === 'public') {
      void invokeCommand('rename_folder', { folderId: id, name }).catch(() => {
        showToast('Não foi possível renomear a pasta no banco');
      });
    }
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
    if (isTauriRuntime() && target.zone === 'public') {
      void invokeCommand('move_document', { fileId: docId, targetFolderId: folderId }).catch(
        () => showToast('Não foi possível mover o arquivo no banco'),
      );
    }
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

  const handleRenameDocument = (docId: string) => {
    const doc = documents.find((d) => d.id === docId);
    if (!doc) return;
    const next = window.prompt('Novo título:', doc.title)?.trim();
    if (!next) return;
    setDocuments((prev) => prev.map((d) => (d.id === docId ? { ...d, title: next } : d)));
    showToast(`Renomeado para "${next}"`);
  };

  const handleDeleteDocument = (docId: string) => {
    const doc = documents.find((d) => d.id === docId);
    if (!doc) return;
    if (doc.deletedAt) {
      // Exclusão permanente a partir da Lixeira.
      if (isTauriRuntime() && doc.zone === 'public') {
        void invokeCommand('delete_document', { fileId: docId }).catch(() => {});
      }
      setDocuments((prev) => prev.filter((d) => d.id !== docId));
      if (selectedId === docId) setSelectedId(null);
      showToast(`"${doc.title}" excluído permanentemente`);
      return;
    }
    // Soft delete -> Lixeira (com desfazer).
    setDocuments((prev) =>
      prev.map((d) => (d.id === docId ? { ...d, deletedAt: 'Hoje' } : d)),
    );
    if (selectedId === docId) setSelectedId(null);
    showToast(`"${doc.title}" movido para a Lixeira`, () => {
      setDocuments((prev) =>
        prev.map((d) => (d.id === docId ? { ...d, deletedAt: undefined } : d)),
      );
    });
  };

  const handleRestoreDocument = (docId: string) => {
    const doc = documents.find((d) => d.id === docId);
    setDocuments((prev) =>
      prev.map((d) => (d.id === docId ? { ...d, deletedAt: undefined } : d)),
    );
    if (doc) showToast(`"${doc.title}" restaurado`);
  };

  const handleEmptyTrash = () => {
    const trashedDocs = documents.filter(
      (d) => d.deletedAt && (d.zone === 'public' || vaultUnlocked),
    );
    if (trashedDocs.length === 0) return;
    if (!window.confirm(`Esvaziar ${trashedDocs.length} itens da Lixeira permanentemente?`)) return;
    if (isTauriRuntime()) {
      for (const doc of trashedDocs) {
        if (doc.zone === 'public') {
          void invokeCommand('delete_document', { fileId: doc.id }).catch(() => {});
        }
      }
    }
    const idSet = new Set(trashedDocs.map((d) => d.id));
    setDocuments((prev) => prev.filter((d) => !idSet.has(d.id)));
    setSelectedId(null);
    showToast('Lixeira esvaziada');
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
  };

  const handleImportFiles = (fileList: FileList) => {
    const activeFolder =
      activeFilter.kind === 'folder'
        ? folders.find((f) => f.id === activeFilter.folderId)
        : undefined;
    const targetFolder =
      (activeFolder && (activeFolder.zone === 'public' || vaultUnlocked) ? activeFolder : undefined) ??
      folders.find((f) => f.zone === 'public');
    if (!targetFolder) {
      showToast('Crie uma pasta na Biblioteca antes de importar arquivos');
      return;
    }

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

  const handleCreateNote = (payload: {
    title: string;
    content: string;
    folderId: string;
    zone: Zone;
  }) => {
    if (isTauriRuntime() && payload.zone === 'public') {
      void invokeCommand<BackendLibrarySnapshot['documents'][number]>('create_note', {
        title: payload.title,
        content: payload.content,
        folderId: payload.folderId,
      })
        .then((created) => {
          const newDoc: LibraryDocument = {
            id: created.id,
            zone: created.zone,
            title: created.title,
            logicalPath: created.logical_path,
            folder: created.folder,
            format: created.format,
            sizeBytes: created.size_bytes,
            updatedAt: 'Agora',
            readingPercent: 0,
            downloaded: true,
            excerpt: payload.content || 'Nota vazia pronta para edição.',
          };
          setDocuments((prev) => [newDoc, ...prev]);
          setActiveFilter({ kind: 'folder', folderId: payload.folderId });
          setSelectedId(newDoc.id);
          showToast(`Nota "${newDoc.title}" salva no library.db`);
        })
        .catch(() => showToast('Não foi possível salvar a nota'));
      return;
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
      excerpt: payload.content || 'Nota vazia pronta para edição.',
    };
    setDocuments((prev) => [newDoc, ...prev]);
    setActiveFilter({ kind: 'folder', folderId: payload.folderId });
    setSelectedId(newDoc.id);
    showToast(`Nota "${newDoc.title}" criada`);
  };

  const handleUndoOrganize = useCallback(() => {
    if (!undoSnapshot) return;
    setFolders(undoSnapshot.folders);
    setDocuments(undoSnapshot.documents);
    setUndoSnapshot(null);
  }, [undoSnapshot]);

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
    showToast(`Pasta "${folderName}" criada com ${docIds.length} itens`, () => {
      setFolders(prevSnap.folders);
      setDocuments(prevSnap.documents);
      setUndoSnapshot(null);
    });
  };

  const handleToggleFavorite = (id: string) => {
    setDocuments((prev) => prev.map((d) => (d.id === id ? { ...d, favorite: !d.favorite } : d)));
  };

  const handleUpdateCover = (id: string, coverUrl: string) => {
    setDocuments((prev) => prev.map((d) => (d.id === id ? { ...d, coverUrl } : d)));
    showToast('Capa atualizada');
  };

  const handleUpdateProgress = useCallback(
    (id: string, percent: number, page: number, totalPages: number) => {
      setDocuments((prev) =>
        prev.map((d) =>
          d.id === id ? { ...d, readingPercent: percent, currentPage: page, totalPages } : d,
        ),
      );
    },
    [],
  );

  const handleUpdateContent = useCallback((id: string, content: string) => {
    const sizeBytes = Math.max(64, new Blob([content]).size);
    setDocuments((prev) =>
      prev.map((d) =>
        d.id === id ? { ...d, excerpt: content, sizeBytes, updatedAt: 'Agora' } : d,
      ),
    );
  }, []);

  const readerDoc = useMemo(
    () =>
      documents.find(
        (d) => d.id === readerDocId && (d.zone === 'public' || vaultUnlocked),
      ) ?? null,
    [documents, readerDocId, vaultUnlocked],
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
        onOpenVaultModal={handleOpenVaultAction}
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

        {/* Subheader: título + filtros compactos + ordenação + lista/grade */}
        <div className="flex items-center justify-between gap-3 border-b border-surface-border/70 px-6 py-2.5">
          <div className="flex items-center gap-3">
            <h1 className="text-sm font-semibold text-ink-primary">{heading}</h1>
            {activeFilter.kind !== 'trash' && (
              <>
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
                <select
                  value={sortBy}
                  onChange={(e) => setSortBy(e.target.value as SortBy)}
                  aria-label="Ordenar itens"
                  className="rounded-md bg-transparent px-1.5 py-0.5 text-xs text-ink-muted outline-none transition hover:bg-surface-hover hover:text-ink-primary"
                >
                  <option value="recent">Mais recentes</option>
                  <option value="title">A–Z</option>
                  <option value="progress">Progresso</option>
                </select>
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
                      onClick={() => setReaderDocId(doc.id)}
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
          onOpenConflict={(id) => setConflictDocId(id)}
          onToggleFavorite={handleToggleFavorite}
          onUpdateCover={handleUpdateCover}
          onDelete={handleDeleteDocument}
          onRestore={handleRestoreDocument}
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

      <ConflictModal
        document={conflictDoc}
        onClose={() => setConflictDocId(null)}
        onResolve={handleResolveConflict}
      />

      <CommandPalette
        open={paletteOpen}
        documents={documents.filter((d) => !d.deletedAt)}
        vaultUnlocked={vaultUnlocked}
        onClose={() => setPaletteOpen(false)}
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

      <SettingsModal
        open={settingsOpen}
        theme={theme}
        settings={settings}
        syncState={syncState}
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
      />

      <VaultUnlockModal
        open={vaultModalOpen}
        hasVaultHeader={hasVaultHeader}
        onClose={() => setVaultModalOpen(false)}
        onUnlock={() => {
          setVaultUnlocked(true);
          setVaultModalOpen(false);
          const firstVaultFolder = folders.find((f) => f.zone === 'vault');
          if (firstVaultFolder) {
            setActiveFilter({ kind: 'folder', folderId: firstVaultFolder.id });
          }
          showToast('Cofre E2EE destrancado');
        }}
        onOpenSetup={() => setVaultSetupOpen(true)}
      />

      <VaultSetupModal
        open={vaultSetupOpen}
        onClose={() => setVaultSetupOpen(false)}
        onComplete={() => {
          setHasVaultHeader(true);
          setVaultUnlocked(true);
          setVaultSetupOpen(false);
          showToast('Cofre E2EE criado e destrancado');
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

      <Toast toast={toast} onDismiss={() => setToast(null)} />
    </div>
  );
}

export default App;
