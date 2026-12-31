import {
  BookImage,
  Check,
  Copy,
  FileText,
  Globe,
  HardDrive,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import type { LibraryDocument } from '../lib/cerneApi';
import {
  cleanBookTitle,
  extractEpubTitleAuthor,
  formatBookDisplayName,
} from '../lib/filenameSanitizer';
import { fetchBookMetadataOnline } from '../lib/metadataEnricher';
import { invokeCommand, isTauriRuntime } from '../lib/tauriBridge';
import { getBrowserLocalStorageSync, getKvSetting, setKvSetting } from '../lib/kvStore';
import { confirmAction } from './ConfirmDialog';

type SanitizeTab = 'covers' | 'names' | 'duplicates';

export interface SanitizeFormatRule {
  enabled: boolean;
  online: boolean;
}

export interface SanitizeCoverOptions {
  formats: string[];
  onlineFormats: string[];
  skipIds?: string[];
}

const RULES_STORAGE_KEY = 'ui.sanitize.rules.v1';
const SKIP_DONE_KEY = 'ui.sanitize.skipDone.v1';
const DONE_NAMES_KEY = 'ui.sanitize.doneNames.v1';
const DONE_COVERS_KEY = 'ui.sanitize.doneCovers.v1';

function parseIdSet(raw: string | null): Set<string> {
  if (!raw) return new Set();
  try {
    const arr = JSON.parse(raw);
    return Array.isArray(arr)
      ? new Set(arr.filter((v): v is string => typeof v === 'string'))
      : new Set();
  } catch {
    return new Set();
  }
}

function loadIdSet(key: string): Set<string> {
  return parseIdSet(getBrowserLocalStorageSync(key));
}

function saveIdSet(key: string, set: Set<string>) {
  setKvSetting(key, JSON.stringify(Array.from(set)));
}

function loadSkipDone(): boolean {
  const raw = getBrowserLocalStorageSync(SKIP_DONE_KEY);
  return raw === null ? true : raw === 'true';
}

interface DuplicateFileDto {
  id: string;
  filename: string;
  relative_path: string;
  size_bytes: number;
}

interface DuplicateGroupDto {
  sha256: string;
  size_bytes: number;
  keep: DuplicateFileDto;
  duplicates: DuplicateFileDto[];
}

interface RemoveDuplicatesReport {
  removed_count: number;
  freed_bytes: number;
  permanent: boolean;
}

interface SanitizeLibraryModalProps {
  open: boolean;
  documents: LibraryDocument[];
  coverProgress: { current: number; total: number; filename?: string; mode?: string } | null;
  onClose: () => void;
  onExtractCovers: (options: SanitizeCoverOptions) => void;
  onStopCovers: () => void;
  onRenameDocument: (id: string, newTitle: string) => void;
  onLibraryChanged: () => void;
  showToast: (msg: string) => void;
}

function formatBytesMb(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${bytes} B`;
}

function extensionFromFilename(filename: string): string {
  const idx = filename.lastIndexOf('.');
  if (idx === -1 || idx === filename.length - 1) return '';
  return filename.slice(idx + 1).toUpperCase();
}

function defaultRuleForFormat(fmt: string): SanitizeFormatRule {
  if (fmt === 'EPUB') return { enabled: true, online: true };
  if (fmt === 'PDF') return { enabled: true, online: false };
  return { enabled: false, online: false };
}

function parseRules(raw: string | null): Record<string, SanitizeFormatRule> {
  if (!raw) return {};
  try {
    const parsed = JSON.parse(raw) as Record<string, Partial<SanitizeFormatRule>>;
    const out: Record<string, SanitizeFormatRule> = {};
    for (const [k, v] of Object.entries(parsed)) {
      if (typeof v?.enabled === 'boolean' && typeof v?.online === 'boolean') {
        out[k.toUpperCase()] = { enabled: v.enabled, online: v.online };
      }
    }
    return out;
  } catch {
    return {};
  }
}

function loadSavedRules(): Record<string, SanitizeFormatRule> {
  return parseRules(getBrowserLocalStorageSync(RULES_STORAGE_KEY));
}

export function SanitizeLibraryModal({
  open,
  documents,
  coverProgress,
  onClose,
  onExtractCovers,
  onStopCovers,
  onRenameDocument,
  onLibraryChanged,
  showToast,
}: SanitizeLibraryModalProps) {
  const [tab, setTab] = useState<SanitizeTab>('covers');
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const selectionInitRef = useRef(false);
  const [resolvedNames, setResolvedNames] = useState<Map<string, string>>(new Map());
  const [nameBusy, setNameBusy] = useState(false);
  const nameCancelRef = useRef(false);
  const [nameProgress, setNameProgress] = useState<{
    current: number;
    total: number;
    filename: string;
    mode: 'online' | 'offline';
  } | null>(null);
  const [nameStatus, setNameStatus] = useState<string | null>(null);
  const [dupGroups, setDupGroups] = useState<DuplicateGroupDto[] | null>(null);
  const [dupBusy, setDupBusy] = useState(false);
  const [dupMsg, setDupMsg] = useState<string | null>(null);
  const [formatRules, setFormatRules] = useState<Record<string, SanitizeFormatRule>>(() =>
    loadSavedRules(),
  );
  const [skipSanitized, setSkipSanitized] = useState<boolean>(() => loadSkipDone());
  const [doneNameIds, setDoneNameIds] = useState<Set<string>>(() => loadIdSet(DONE_NAMES_KEY));
  const [doneCoverIds, setDoneCoverIds] = useState<Set<string>>(() => loadIdSet(DONE_COVERS_KEY));

  // Hidrata regras e histórico de saneamento do SQLite (`app_settings`) no runtime Tauri.
  useEffect(() => {
    if (!open || !isTauriRuntime()) return;
    let cancelled = false;
    void Promise.all([
      getKvSetting(RULES_STORAGE_KEY),
      getKvSetting(SKIP_DONE_KEY),
      getKvSetting(DONE_NAMES_KEY),
      getKvSetting(DONE_COVERS_KEY),
    ]).then(([rawRules, rawSkip, rawNames, rawCovers]) => {
      if (cancelled) return;
      if (rawRules) setFormatRules(parseRules(rawRules));
      if (rawSkip !== null) setSkipSanitized(rawSkip === 'true');
      if (rawNames) setDoneNameIds(parseIdSet(rawNames));
      if (rawCovers) setDoneCoverIds(parseIdSet(rawCovers));
    });
    return () => {
      cancelled = true;
    };
  }, [open]);

  const toggleSkipSanitized = () => {
    setSkipSanitized((prev) => {
      const next = !prev;
      setKvSetting(SKIP_DONE_KEY, String(next));
      return next;
    });
  };

  const resetSanitizedHistory = () => {
    const empty = new Set<string>();
    setDoneNameIds(empty);
    setDoneCoverIds(empty);
    saveIdSet(DONE_NAMES_KEY, empty);
    saveIdSet(DONE_COVERS_KEY, empty);
    showToast('Histórico de saneamento limpo — todos serão reprocessados.');
  };

  const publicDocs = useMemo(
    () => documents.filter((d) => d.zone === 'public' && !d.deletedAt),
    [documents],
  );

  const formatCounts = useMemo(() => {
    const counts = new Map<string, number>();
    counts.set('EPUB', 0);
    counts.set('PDF', 0);
    for (const d of publicDocs) {
      const fmt = d.format.toUpperCase();
      counts.set(fmt, (counts.get(fmt) ?? 0) + 1);
    }
    return counts;
  }, [publicDocs]);

  const availableFormats = useMemo(() => {
    const order = ['EPUB', 'PDF', 'MD', 'TXT', 'DOCX', 'XLSX', 'CSV'];
    return Array.from(formatCounts.keys()).sort((a, b) => {
      const ia = order.indexOf(a);
      const ib = order.indexOf(b);
      if (ia !== -1 && ib !== -1) return ia - ib;
      if (ia !== -1) return -1;
      if (ib !== -1) return 1;
      return a.localeCompare(b);
    });
  }, [formatCounts]);

  const getRule = (fmt: string): SanitizeFormatRule => {
    const key = fmt.toUpperCase();
    return formatRules[key] ?? defaultRuleForFormat(key);
  };

  const updateRules = (next: Record<string, SanitizeFormatRule>) => {
    setFormatRules(next);
    setKvSetting(RULES_STORAGE_KEY, JSON.stringify(next));
  };

  const toggleFormatEnabled = (fmt: string) => {
    const key = fmt.toUpperCase();
    const cur = getRule(key);
    updateRules({
      ...formatRules,
      [key]: { ...cur, enabled: !cur.enabled },
    });
  };

  const toggleFormatOnline = (fmt: string) => {
    const key = fmt.toUpperCase();
    const cur = getRule(key);
    updateRules({
      ...formatRules,
      [key]: { ...cur, online: !cur.online },
    });
  };

  const applyPreset = (preset: 'epub-online-pdf-offline' | 'only-epub' | 'only-pdf' | 'all') => {
    const next: Record<string, SanitizeFormatRule> = {};
    for (const fmt of availableFormats) {
      if (preset === 'epub-online-pdf-offline') {
        next[fmt] = {
          enabled: fmt === 'EPUB' || fmt === 'PDF',
          online: fmt === 'EPUB',
        };
      } else if (preset === 'only-epub') {
        next[fmt] = { enabled: fmt === 'EPUB', online: getRule('EPUB').online };
      } else if (preset === 'only-pdf') {
        next[fmt] = { enabled: fmt === 'PDF', online: getRule('PDF').online };
      } else {
        next[fmt] = { enabled: true, online: getRule(fmt).online };
      }
    }
    updateRules(next);
  };

  const enabledFormats = useMemo(
    () => availableFormats.filter((fmt) => getRule(fmt).enabled),
    [availableFormats, formatRules],
  );
  const enabledSet = useMemo(() => new Set(enabledFormats), [enabledFormats]);
  const onlineFormats = useMemo(
    () => enabledFormats.filter((fmt) => (fmt === 'EPUB' || fmt === 'PDF') && getRule(fmt).online),
    [enabledFormats, formatRules],
  );

  const filteredPublicDocs = useMemo(
    () => publicDocs.filter((d) => enabledSet.has(d.format.toUpperCase())),
    [publicDocs, enabledSet],
  );

  const missingCovers = useMemo(
    () =>
      filteredPublicDocs.filter(
        (d) =>
          (d.format === 'PDF' || d.format === 'EPUB') &&
          !d.coverUrl &&
          !d.hasCover &&
          (!skipSanitized || !doneCoverIds.has(d.id)),
      ),
    [filteredPublicDocs, skipSanitized, doneCoverIds],
  );

  const ignoredNamesCount = useMemo(
    () =>
      skipSanitized
        ? filteredPublicDocs.filter((d) => doneNameIds.has(d.id)).length
        : 0,
    [filteredPublicDocs, skipSanitized, doneNameIds],
  );

  const ignoredCoversCount = useMemo(
    () =>
      skipSanitized
        ? filteredPublicDocs.filter(
            (d) =>
              (d.format === 'PDF' || d.format === 'EPUB') &&
              !d.coverUrl &&
              !d.hasCover &&
              doneCoverIds.has(d.id),
          ).length
        : 0,
    [filteredPublicDocs, skipSanitized, doneCoverIds],
  );

  const renameSuggestions = useMemo(() => {
    const out: Array<{ id: string; format: string; before: string; after: string }> = [];
    for (const d of filteredPublicDocs) {
      if (skipSanitized && doneNameIds.has(d.id)) continue;
      const fmt = d.format.toUpperCase();
      const useOnline = (formatRules[fmt] ?? defaultRuleForFormat(fmt)).online;
      const resolved = resolvedNames.get(d.id);
      // Para formatos em modo Online, exibe apenas sugestões vindas da consulta online real
      // (não polui a lista com limpezas offline simples).
      const after = useOnline
        ? resolved
        : (resolved ??
          (fmt === 'EPUB' || d.author
            ? formatBookDisplayName(d.title, d.author)
            : cleanBookTitle(d.title)));
      if (after && after !== d.title) {
        out.push({ id: d.id, format: d.format, before: d.title, after });
      }
    }
    return out;
  }, [filteredPublicDocs, resolvedNames, skipSanitized, doneNameIds, formatRules]);

  const visibleDupGroups = useMemo(() => {
    if (!dupGroups) return null;
    if (enabledSet.size === 0) return [];
    return dupGroups.filter((g) => enabledSet.has(extensionFromFilename(g.keep.filename)));
  }, [dupGroups, enabledSet]);

  const hiddenDupGroupsCount = (dupGroups?.length ?? 0) - (visibleDupGroups?.length ?? 0);

  useEffect(() => {
    if (!open) {
      selectionInitRef.current = false;
      return;
    }
    const localCovers = loadIdSet(DONE_COVERS_KEY);
    const localNames = loadIdSet(DONE_NAMES_KEY);
    setDoneCoverIds(localCovers);
    setDoneNameIds(localNames);
    if (isTauriRuntime()) {
      void Promise.all([
        invokeCommand<string | null>('get_setting', { key: DONE_COVERS_KEY }).catch(() => null),
        invokeCommand<string | null>('get_setting', { key: DONE_NAMES_KEY }).catch(() => null),
        invokeCommand<string | null>('get_setting', { key: SKIP_DONE_KEY }).catch(() => null),
      ]).then(([covRaw, nameRaw, skipRaw]) => {
        if (skipRaw === 'true' || skipRaw === 'false') {
          setSkipSanitized(skipRaw === 'true');
        }
        if (covRaw) {
          try {
            const arr = JSON.parse(covRaw) as unknown[];
            const merged = new Set(localCovers);
            for (const v of arr) if (typeof v === 'string') merged.add(v);
            setDoneCoverIds(merged);
          } catch { /* ignore */ }
        }
        if (nameRaw) {
          try {
            const arr = JSON.parse(nameRaw) as unknown[];
            const merged = new Set(localNames);
            for (const v of arr) if (typeof v === 'string') merged.add(v);
            setDoneNameIds(merged);
          } catch { /* ignore */ }
        }
      });
    }
    if (!selectionInitRef.current) {
      selectionInitRef.current = true;
      setSelectedIds(new Set(renameSuggestions.map((s) => s.id)));
    }
  }, [open]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);

  if (!open) return null;

  const canLookupOnline = (fmt: string) => fmt === 'EPUB' || fmt === 'PDF';

  const handleSanitizeNamesByRules = async () => {
    const targets = filteredPublicDocs.filter(
      (d) =>
        canLookupOnline(d.format.toUpperCase()) && (!skipSanitized || !doneNameIds.has(d.id)),
    );
    if (targets.length === 0) {
      setNameStatus(
        skipSanitized
          ? 'Nenhum arquivo novo para analisar (todos já foram sanitizados).'
          : 'Nenhum arquivo selecionado nas extensões suportadas (EPUB / PDF).',
      );
      return;
    }
    setNameBusy(true);
    nameCancelRef.current = false;
    setNameStatus(null);
    let found = 0;
    let saveErrors = 0;
    let offlineCount = 0;
    let onlineCount = 0;
    let doneCount = 0;
    const nextMap = new Map(resolvedNames);
    const succeededIds: string[] = [];

    // Pool paralelo (6 requisições simultâneas) — deixa a sanitização de centenas de livros ~8-10x mais rápida.
    const CONCURRENCY = 6;
    let cursor = 0;
    const worker = async () => {
      while (cursor < targets.length && !nameCancelRef.current) {
        const myIdx = cursor++;
        const doc = targets[myIdx];
        const fmt = doc.format.toUpperCase();
        const useOnline = getRule(fmt).online;

        if (useOnline) {
          onlineCount += 1;
          try {
            const meta = await fetchBookMetadataOnline(doc.title, doc.author);
            let docSaveFailed = false;
              if (meta?.title) {
                // Só substitui o título se o metadado online estiver em português;
                // se vier em outro idioma (ex.: inglês), preserva o título original em português
                // e só adiciona o autor caso o título ainda não contenha um autor ("— ").
                const isPortugueseMeta = meta.language === 'Português';
                const safeTitle = isPortugueseMeta ? meta.title : cleanBookTitle(doc.title);
                const full =
                  !isPortugueseMeta && safeTitle.includes(' — ')
                    ? safeTitle
                    : formatBookDisplayName(safeTitle, meta.author ?? doc.author);
                if (full && full !== doc.title) {
                  nextMap.set(doc.id, full);
                  found += 1;
                }
                const serialized = JSON.stringify(meta);
                if (isTauriRuntime()) {
                  try {
                    await invokeCommand('set_setting', { key: `meta.${doc.id}`, value: serialized });
                  } catch {
                    saveErrors += 1;
                    docSaveFailed = true;
                  }
                } else {
                  try {
                    localStorage.setItem(`cerne.meta.${doc.id}`, serialized);
                  } catch {
                    saveErrors += 1;
                    docSaveFailed = true;
                  }
                }
                if (!docSaveFailed) succeededIds.push(doc.id);
              }
          } catch {
            // ignore individual failure — não marca como concluído
          }
        } else {
          offlineCount += 1;
          if (fmt === 'EPUB' && isTauriRuntime()) {
            try {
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
              const meta = await extractEpubTitleAuthor(buf);
              if (meta?.title || meta?.author) {
                const full = formatBookDisplayName(
                  meta.title ?? doc.title,
                  meta.author ?? doc.author,
                );
                if (full && full !== doc.title) {
                  nextMap.set(doc.id, full);
                  found += 1;
                }
              }
              succeededIds.push(doc.id);
            } catch {
              // ignore individual failure
            }
          } else {
            const cleaned =
              doc.author ? formatBookDisplayName(doc.title, doc.author) : cleanBookTitle(doc.title);
            if (cleaned && cleaned !== doc.title) {
              nextMap.set(doc.id, cleaned);
              found += 1;
            }
            succeededIds.push(doc.id);
          }
        }

        doneCount += 1;
        setNameProgress({
          current: doneCount,
          total: targets.length,
          filename: doc.title,
          mode: useOnline ? 'online' : 'offline',
        });
      }
    };

    const workers = Array.from({ length: Math.min(CONCURRENCY, targets.length) }, () => worker());
    await Promise.all(workers);

    setResolvedNames(nextMap);
    // Seleciona automaticamente as novas sugestões encontradas para revisão imediata.
    setSelectedIds((prev) => {
      const next = new Set(prev);
      for (const [id, suggested] of nextMap.entries()) {
        const orig = targets.find((t) => t.id === id)?.title;
        if (orig && suggested !== orig) next.add(id);
      }
      return next;
    });
    // Não marca como concluído quem acabou de gerar sugestão pendente — senão ela sumiria da lista antes da revisão.
    setDoneNameIds((prev) => {
      const nextDoneNames = new Set(prev);
      for (const id of succeededIds) {
        const suggested = nextMap.get(id);
        const original = targets.find((t) => t.id === id)?.title;
        const hasPendingSuggestion = Boolean(suggested && original && suggested !== original);
        if (!hasPendingSuggestion) {
          nextDoneNames.add(id);
        }
      }
      saveIdSet(DONE_NAMES_KEY, nextDoneNames);
      return nextDoneNames;
    });
    setNameProgress(null);
    const errSuffix = saveErrors > 0 ? ` (${saveErrors} falha(s) ao salvar metadados)` : '';
    const cancelSuffix = nameCancelRef.current ? ' · pausado' : '';
    const detail = `online: ${onlineCount}, offline: ${offlineCount}`;
    setNameStatus(
      found > 0
        ? `${found} sugestão(ões) prontas (${detail}${cancelSuffix})!${errSuffix}`
        : `Nenhum nome adicional encontrado (${detail}${cancelSuffix}).${errSuffix}`,
    );
    setNameBusy(false);
  };

  const toggleSelect = (id: string) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const handleApplyRenames = () => {
    const targets = renameSuggestions.filter((s) => selectedIds.has(s.id));
    if (targets.length === 0) return;
    const nextDoneNames = new Set(doneNameIds);
    for (const item of targets) {
      onRenameDocument(item.id, item.after);
      nextDoneNames.add(item.id);
    }
    setDoneNameIds(nextDoneNames);
    saveIdSet(DONE_NAMES_KEY, nextDoneNames);
    showToast(`${targets.length} nome(s) sanitizado(s)!`);
    setSelectedIds(new Set());
  };

  const handleScanDuplicates = async () => {
    if (!isTauriRuntime()) {
      setDupMsg('Disponível apenas no aplicativo instalado (Linux/Android).');
      return;
    }
    setDupBusy(true);
    setDupMsg(null);
    try {
      const groups = await invokeCommand<DuplicateGroupDto[]>('find_duplicates');
      setDupGroups(groups);
      if (groups.length === 0) {
        setDupMsg('Nenhum arquivo duplicado encontrado! Biblioteca limpa.');
      }
    } catch (err) {
      setDupMsg(typeof err === 'string' ? err : 'Falha ao procurar duplicados.');
    } finally {
      setDupBusy(false);
    }
  };

  const handleRemoveDuplicates = async (permanent: boolean) => {
    const fileIds = visibleDupGroups?.flatMap((g) => g.duplicates.map((d) => d.id)) ?? [];
    if (fileIds.length === 0) {
      setDupMsg('Nenhum duplicado nas extensões selecionadas para remover.');
      return;
    }
    if (permanent) {
      const ok = await confirmAction({
        title: 'Excluir duplicados permanentemente',
        message: `Excluir permanentemente ${fileIds.length} cópia(s) duplicada(s)? A cópia original de cada grupo será mantida.`,
        confirmLabel: 'Excluir',
        destructive: true,
      });
      if (!ok) return;
    }
    setDupBusy(true);
    setDupMsg(null);
    try {
      const report = await invokeCommand<RemoveDuplicatesReport>('remove_duplicates', {
        fileIds,
        permanent,
      });
      const removedSet = new Set(fileIds);
      setDupGroups((prev) =>
        prev
          ? prev
              .map((g) => ({
                ...g,
                duplicates: g.duplicates.filter((d) => !removedSet.has(d.id)),
              }))
              .filter((g) => g.duplicates.length > 0)
          : [],
      );
      setDupMsg(
        report.removed_count > 0
          ? `${report.removed_count} duplicado(s) ${permanent ? 'excluído(s) definitivamente' : 'movido(s) para a lixeira'} (${formatBytesMb(report.freed_bytes)}).`
          : 'Nenhum duplicado para remover.',
      );
      onLibraryChanged();
    } catch (err) {
      setDupMsg(typeof err === 'string' ? err : 'Falha ao remover duplicados.');
    } finally {
      setDupBusy(false);
    }
  };

  const tabs: Array<{ id: SanitizeTab; label: string; icon: typeof Sparkles; badge?: number }> = [
    { id: 'covers', label: 'Capas', icon: BookImage, badge: missingCovers.length },
    { id: 'names', label: 'Nomes', icon: FileText, badge: renameSuggestions.length },
    { id: 'duplicates', label: 'Duplicados', icon: Copy },
  ];

  const totalDupCopies =
    visibleDupGroups?.reduce((sum, g) => sum + g.duplicates.length, 0) ?? 0;
  const totalDupBytes =
    visibleDupGroups?.reduce((sum, g) => sum + g.size_bytes * g.duplicates.length, 0) ?? 0;

  return (
    <div
      role="dialog"
      aria-modal="true"
      className="cerne-fade-in fixed inset-0 z-50 flex items-end justify-center bg-black/55 p-0 sm:items-center sm:p-4"
      onClick={onClose}
    >
      <div
        className="cerne-pop flex h-[90dvh] w-full max-w-2xl flex-col overflow-hidden rounded-t-2xl border border-surface-border bg-surface-card shadow-2xl sm:h-[620px] sm:max-h-[90vh] sm:rounded-2xl"
        style={{ paddingBottom: 'env(safe-area-inset-bottom)' }}
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div className="flex shrink-0 items-center justify-between border-b border-surface-border bg-surface-panel px-4 py-3">
          <div className="flex items-center gap-2">
            <Sparkles className="h-4 w-4 text-accent" />
            <h2 className="text-sm font-semibold text-ink-primary">Sanitizar Biblioteca</h2>
          </div>
          <button
            onClick={onClose}
            className="rounded-md p-1 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
            aria-label="Fechar"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Extension rules bar */}
        <div className="shrink-0 space-y-2 border-b border-surface-border bg-surface-panel/40 px-4 py-2.5 text-[11px]">
          <div className="flex flex-wrap items-center justify-between gap-1.5">
            <span className="font-semibold text-ink-secondary">
              Regras por extensão ({enabledFormats.length} ativa{enabledFormats.length === 1 ? '' : 's'})
            </span>
            <div className="flex flex-wrap gap-1">
              <button
                type="button"
                onClick={() => applyPreset('epub-online-pdf-offline')}
                className="rounded border border-surface-border bg-surface-card px-2 py-0.5 text-[10px] text-ink-secondary hover:bg-surface-hover hover:text-ink-primary"
              >
                EPUB online · PDF offline
              </button>
              <button
                type="button"
                onClick={() => applyPreset('only-epub')}
                className="rounded border border-surface-border bg-surface-card px-2 py-0.5 text-[10px] text-ink-secondary hover:bg-surface-hover hover:text-ink-primary"
              >
                Só EPUB
              </button>
              <button
                type="button"
                onClick={() => applyPreset('only-pdf')}
                className="rounded border border-surface-border bg-surface-card px-2 py-0.5 text-[10px] text-ink-secondary hover:bg-surface-hover hover:text-ink-primary"
              >
                Só PDF
              </button>
              <button
                type="button"
                onClick={() => applyPreset('all')}
                className="rounded border border-surface-border bg-surface-card px-2 py-0.5 text-[10px] text-ink-secondary hover:bg-surface-hover hover:text-ink-primary"
              >
                Todos
              </button>
            </div>
          </div>

          <div className="flex flex-wrap gap-1.5">
            {availableFormats.map((fmt) => {
              const rule = getRule(fmt);
              const count = formatCounts.get(fmt) ?? 0;
              const supportsOnline = canLookupOnline(fmt);
              return (
                <div
                  key={fmt}
                  className={`flex items-center overflow-hidden rounded-lg border transition ${
                    rule.enabled
                      ? 'border-accent/60 bg-accent-soft/40'
                      : 'border-surface-border bg-surface-card opacity-70'
                  }`}
                >
                  <button
                    type="button"
                    onClick={() => toggleFormatEnabled(fmt)}
                    className={`flex items-center gap-1 px-2 py-1 text-[10px] font-semibold ${
                      rule.enabled ? 'text-accent' : 'text-ink-muted'
                    }`}
                    title={rule.enabled ? `Desativar ${fmt}` : `Ativar ${fmt}`}
                  >
                    <span>.{fmt.toLowerCase()}</span>
                    <span className="tabular-nums font-normal opacity-80">({count})</span>
                  </button>
                  {supportsOnline && rule.enabled && (
                    <button
                      type="button"
                      onClick={() => toggleFormatOnline(fmt)}
                      className={`flex items-center gap-1 border-l border-surface-border/70 px-1.5 py-1 text-[10px] font-medium transition ${
                        rule.online
                          ? 'bg-accent/15 text-accent'
                          : 'bg-surface-bg/70 text-ink-secondary'
                      }`}
                      title={`Alternar modo de ${fmt}: ${rule.online ? 'com internet' : 'somente offline'}`}
                    >
                      {rule.online ? (
                        <>
                          <Globe className="h-3 w-3" />
                          <span>Online</span>
                        </>
                      ) : (
                        <>
                          <HardDrive className="h-3 w-3" />
                          <span>Offline</span>
                        </>
                      )}
                    </button>
                  )}
                </div>
              );
            })}
          </div>

          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-surface-border/60 pt-2">
            <label className="flex cursor-pointer items-center gap-2 text-[11px] font-medium text-ink-secondary">
              <input
                type="checkbox"
                checked={skipSanitized}
                onChange={toggleSkipSanitized}
                className="h-3.5 w-3.5 accent-accent"
              />
              <span>Ignorar já sanitizados (fazer só dos novos)</span>
            </label>
            {(doneNameIds.size > 0 || doneCoverIds.size > 0) && (
              <button
                type="button"
                onClick={resetSanitizedHistory}
                className="rounded border border-surface-border bg-surface-card px-2 py-0.5 text-[10px] text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
              >
                Reprocessar todos ({Math.max(doneNameIds.size, doneCoverIds.size)})
              </button>
            )}
          </div>
        </div>

        {/* Tabs */}
        <div className="flex shrink-0 gap-1 border-b border-surface-border bg-surface-panel/60 px-3 py-2">
          {tabs.map((item) => {
            const Icon = item.icon;
            const active = tab === item.id;
            return (
              <button
                key={item.id}
                onClick={() => setTab(item.id)}
                className={`flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition ${
                  active
                    ? 'bg-accent-soft text-accent'
                    : 'text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
                }`}
              >
                <Icon className="h-3.5 w-3.5" />
                {item.label}
                {typeof item.badge === 'number' && item.badge > 0 && (
                  <span className="ml-0.5 rounded-full bg-surface-bg px-1.5 py-0.5 text-[10px] tabular-nums text-ink-muted">
                    {item.badge}
                  </span>
                )}
              </button>
            );
          })}
        </div>

        {/* Body */}
        <div className="flex-1 space-y-4 overflow-y-auto p-4 text-xs">
          {tab === 'covers' && (
            <div className="space-y-4">
              <div className="rounded-xl border border-surface-border bg-surface-bg p-4">
                <div className="text-sm font-semibold text-ink-primary">
                  {enabledFormats.length === 0
                    ? 'Selecione ao menos uma extensão acima.'
                    : missingCovers.length === 0
                      ? 'Todos os arquivos selecionados já possuem capa!'
                      : `${missingCovers.length} arquivo(s) sem capa nas extensões ativas`}
                </div>
                <p className="mt-1 text-[11px] leading-relaxed text-ink-muted">
                  Respeita o modo <strong>Online / Offline</strong> de cada extensão acima:
                  extensões em <strong>Offline</strong> usam apenas extração local
                  (<code>JSZip</code> / <code>pdfjs-dist</code> / <code>mutool</code>);
                  extensões em <strong>Online</strong> também buscam capa na internet caso não
                  exista capa local.
                </p>

                {coverProgress ? (
                  <div className="mt-4 space-y-2">
                    <div className="flex items-center justify-between text-[11px]">
                      <span className="font-medium text-ink-primary">
                        Extraindo capas… {coverProgress.current}/{coverProgress.total}{' '}
                        <span className="text-ink-muted">
                          (faltam {Math.max(0, coverProgress.total - coverProgress.current)})
                        </span>
                      </span>
                      <button
                        onClick={onStopCovers}
                        className="font-medium text-warn hover:underline"
                      >
                        Parar
                      </button>
                    </div>
                    <div className="h-2 w-full overflow-hidden rounded-full bg-surface-panel">
                      <div
                        className="h-full rounded-full bg-accent transition-all duration-150"
                        style={{
                          width: `${Math.round((coverProgress.current / Math.max(1, coverProgress.total)) * 100)}%`,
                        }}
                      />
                    </div>
                    {coverProgress.filename && (
                      <div className="flex items-center gap-1.5 text-[10px] text-ink-muted">
                        {coverProgress.mode && (
                          <span className="rounded bg-surface-panel px-1.5 py-0.5 uppercase">
                            {coverProgress.mode}
                          </span>
                        )}
                        <span className="truncate">{coverProgress.filename}</span>
                      </div>
                    )}
                  </div>
                ) : (
                  <button
                    onClick={() =>
                      onExtractCovers({
                        formats: enabledFormats.filter((f) => f === 'PDF' || f === 'EPUB'),
                        onlineFormats,
                        skipIds: skipSanitized ? Array.from(doneCoverIds) : undefined,
                      })
                    }
                    disabled={missingCovers.length === 0}
                    className="mt-4 flex w-full items-center justify-center gap-2 rounded-lg bg-accent px-3 py-2 font-medium text-accent-ink transition hover:opacity-90 disabled:opacity-40 sm:w-auto"
                  >
                    <BookImage className="h-4 w-4" />
                    Buscar capas ({missingCovers.length})
                  </button>
                )}
                {ignoredCoversCount > 0 && (
                  <p className="mt-2 text-[10px] text-ink-muted">
                    {ignoredCoversCount} arquivo(s) já processado(s) ignorado(s).
                  </p>
                )}
              </div>

              <p className="text-[11px] text-ink-muted">
                Dica: para buscar capa + sinopse + categorias na internet de um livro específico,
                toque no livro e clique em <strong>Buscar online</strong>.
              </p>
            </div>
          )}

          {tab === 'names' && (
            <div className="space-y-3">
              <div className="space-y-2 rounded-xl border border-surface-border bg-surface-bg p-3.5">
                <div className="text-xs font-semibold text-ink-primary">
                  Padronizar livros: <span className="text-accent">Nome da Obra — Escritor</span>
                </div>
                <p className="text-[11px] text-ink-muted">
                  Aplica as regras de extensão acima: por exemplo, <strong>EPUB com internet</strong>{' '}
                  e <strong>PDF offline</strong> em uma única execução. Você revisa antes de renomear.
                </p>
                <div className="flex flex-wrap gap-2 pt-1">
                  <button
                    onClick={() => void handleSanitizeNamesByRules()}
                    disabled={nameBusy || enabledFormats.length === 0}
                    className="flex items-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 text-[11px] font-medium text-accent-ink transition hover:opacity-90 disabled:opacity-50"
                  >
                    <Sparkles className="h-3.5 w-3.5" />
                    {nameBusy ? 'Analisando (6x paralelo)…' : 'Analisar nomes pelas regras acima'}
                  </button>
                  {nameBusy && (
                    <button
                      type="button"
                      onClick={() => {
                        nameCancelRef.current = true;
                      }}
                      className="rounded-lg border border-warn/40 bg-warn-soft px-3 py-1.5 text-[11px] font-medium text-warn transition hover:opacity-90"
                    >
                      Parar
                    </button>
                  )}
                </div>

                {nameProgress && (
                  <div className="space-y-1.5 pt-2">
                    <div className="flex items-center justify-between text-[10px]">
                      <span className="flex items-center gap-1.5 font-medium text-ink-primary">
                        <span className="rounded bg-surface-panel px-1.5 py-0.5 uppercase text-accent">
                          {nameProgress.mode}
                        </span>
                        <span className="truncate">{nameProgress.filename}</span>
                      </span>
                      <span className="shrink-0 tabular-nums text-ink-muted">
                        {nameProgress.current}/{nameProgress.total} (faltam{' '}
                        {Math.max(0, nameProgress.total - nameProgress.current)})
                      </span>
                    </div>
                    <div className="h-1.5 w-full overflow-hidden rounded-full bg-surface-panel">
                      <div
                        className="h-full rounded-full bg-accent transition-all duration-150"
                        style={{
                          width: `${Math.round((nameProgress.current / Math.max(1, nameProgress.total)) * 100)}%`,
                        }}
                      />
                    </div>
                  </div>
                )}

                {nameStatus && !nameProgress && (
                  <div className="pt-1 text-[11px] text-ink-secondary">{nameStatus}</div>
                )}
                {ignoredNamesCount > 0 && (
                  <div className="text-[10px] text-ink-muted">
                    {ignoredNamesCount} arquivo(s) já sanitizado(s) ignorado(s).
                  </div>
                )}
              </div>

              {renameSuggestions.length === 0 ? (
                <div className="rounded-xl border border-surface-border bg-surface-bg p-5 text-center text-ink-muted">
                  <Check className="mx-auto mb-2 h-6 w-6 text-accent" />
                  Nenhum ajuste de nome pendente nas extensões selecionadas.
                </div>
              ) : (
                <>
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="text-[11px] text-ink-muted">
                      {renameSuggestions.length} sugestão(ões) prontas
                    </span>
                    <button
                      onClick={handleApplyRenames}
                      disabled={selectedIds.size === 0}
                      className="rounded-lg bg-accent px-3 py-1.5 text-xs font-medium text-accent-ink transition hover:opacity-90 disabled:opacity-40"
                    >
                      Renomear {selectedIds.size} item(ns)
                    </button>
                  </div>

                  <div className="space-y-2">
                    {renameSuggestions.map((s) => {
                      const checked = selectedIds.has(s.id);
                      return (
                        <label
                          key={s.id}
                          className="flex cursor-pointer items-start gap-2.5 rounded-xl border border-surface-border bg-surface-bg p-3 transition hover:border-accent/40"
                        >
                          <input
                            type="checkbox"
                            checked={checked}
                            onChange={() => toggleSelect(s.id)}
                            className="mt-0.5 h-4 w-4 accent-accent"
                          />
                          <div className="min-w-0 flex-1 space-y-1">
                            <div className="flex items-center gap-1.5">
                              <span className="rounded bg-surface-panel px-1.5 py-0.5 text-[10px] font-semibold text-ink-muted">
                                {s.format}
                              </span>
                            </div>
                            <div className="whitespace-normal break-words text-[11px] leading-snug text-ink-muted line-through">
                              {s.before}
                            </div>
                            <div className="whitespace-normal break-words text-xs font-medium leading-snug text-ink-primary">
                              → {s.after}
                            </div>
                          </div>
                        </label>
                      );
                    })}
                  </div>
                </>
              )}
            </div>
          )}

          {tab === 'duplicates' && (
            <div className="space-y-4">
              <div className="rounded-xl border border-surface-border bg-surface-bg p-4">
                <div className="text-sm font-semibold text-ink-primary">
                  Remoção segura de duplicados (SHA-256)
                </div>
                <p className="mt-1 text-[11px] leading-relaxed text-ink-muted">
                  Compara o conteúdo exato byte a byte de cada arquivo da Zona Pública.
                  Mantém 1 cópia original e exibe/remove apenas as extensões selecionadas acima.
                </p>
                <div className="mt-3 flex flex-wrap gap-2">
                  <button
                    onClick={() => void handleScanDuplicates()}
                    disabled={dupBusy}
                    className="rounded-lg bg-accent px-3 py-1.5 font-medium text-accent-ink transition hover:opacity-90 disabled:opacity-50"
                  >
                    {dupBusy ? 'Verificando…' : 'Procurar duplicados'}
                  </button>
                  {totalDupCopies > 0 && (
                    <>
                      <button
                        onClick={() => void handleRemoveDuplicates(false)}
                        disabled={dupBusy}
                        className="flex items-center gap-1 rounded-lg border border-surface-border bg-surface-card px-3 py-1.5 font-medium text-ink-primary transition hover:bg-surface-hover disabled:opacity-50"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                        Mover {totalDupCopies} p/ lixeira ({formatBytesMb(totalDupBytes)})
                      </button>
                      <button
                        onClick={() => void handleRemoveDuplicates(true)}
                        disabled={dupBusy}
                        className="rounded-lg bg-warn px-3 py-1.5 font-medium text-white transition hover:opacity-90 disabled:opacity-50"
                      >
                        Excluir definitivo
                      </button>
                    </>
                  )}
                </div>
              </div>

              {dupMsg && (
                <div className="rounded-lg border border-surface-border bg-surface-bg px-3 py-2 text-[11px] text-ink-secondary">
                  {dupMsg}
                </div>
              )}

              {hiddenDupGroupsCount > 0 && (
                <div className="rounded-lg border border-surface-border bg-surface-panel/50 px-3 py-2 text-[11px] text-ink-muted">
                  {hiddenDupGroupsCount} grupo(s) de duplicados oculto(s) por causa do filtro de
                  extensões acima.
                </div>
              )}

              {visibleDupGroups && visibleDupGroups.length > 0 && (
                <div className="space-y-2">
                  {visibleDupGroups.map((group) => (
                    <div
                      key={group.sha256}
                      className="rounded-xl border border-surface-border bg-surface-bg p-3"
                    >
                      <div className="mb-1.5 flex items-center justify-between text-[11px] text-ink-muted">
                        <span>{group.duplicates.length + 1} cópias idênticas</span>
                        <span className="font-medium text-ink-primary">
                          {formatBytesMb(group.size_bytes)} cada
                        </span>
                      </div>
                      <ul className="space-y-1 text-[11px]">
                        <li className="flex items-start justify-between gap-2 font-medium text-ink-primary">
                          <span className="whitespace-normal break-words">{group.keep.filename}</span>
                          <span className="shrink-0 text-[10px] text-accent">Manter</span>
                        </li>
                        {group.duplicates.map((f) => (
                          <li
                            key={f.id}
                            className="flex items-start justify-between gap-2 text-ink-muted line-through"
                          >
                            <span className="whitespace-normal break-words">{f.filename}</span>
                            <span className="shrink-0 text-[10px]">Duplicado</span>
                          </li>
                        ))}
                      </ul>
                    </div>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
