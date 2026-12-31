import {
  Check,
  Cloud,
  Database,
  Info,
  LayoutGrid,
  List,
  Lock,
  Palette,
  RefreshCw,
  ShieldCheck,
  Trash2,
  X,
} from 'lucide-react';
import { useEffect, useState } from 'react';
import cerneIcon from '../assets/cerne-icon.png';
import pkg from '../../package.json';
const APP_VERSION = `v${pkg.version}`;
import {
  ALL_FORMATS,
  THEMES,
  type DocFormat,
  type SyncState,
  type ThemeId,
} from '../lib/cerneApi';
import { invokeCommand, isTauriRuntime } from '../lib/tauriBridge';
import { READER_FONTS, getReaderFontCss, normalizeReaderFontId } from '../lib/readerFonts';
import { STACK_PRESET_OPTIONS } from '../lib/sidebarStacks';
import {
  DEFAULT_SETTINGS,
  type AppSettings,
  type CoverSize,
  type SyncProviderId,
} from '../lib/appSettings';
export { DEFAULT_SETTINGS, type AppSettings, type CoverSize, type SyncProviderId };
import { SyncProgressCard, type SyncProgressEvent } from './SyncProgressCard';
import { confirmAction } from './ConfirmDialog';

interface ProviderStatusDto {
  connected: boolean;
  endpoint: string;
  account: string;
  region?: string | null;
  keyring_available: boolean;
  keyring_backend: string;
}

interface CloudSyncReportDto {
  uploaded: number;
  skipped: number;
  failed: number;
  progress_updated?: number;
  last_error?: string | null;
  provider: string;
}

interface SyncthingBundleInfoDto {
  saved_dir: string | null;
  display_dir?: string | null;
  detected_dir: string | null;
  has_manifest: boolean;
  book_count: number;
  cover_count: number;
  exported_at_ms: number | null;
  candidate_dirs: string[];
}

interface SyncthingBundleReportDto {
  bundle_dir: string;
  total: number;
  processed: number;
  skipped: number;
  failed: number;
  covers: number;
  metadata: number;
  progress_updated?: number;
}

interface GDriveStatusDto {
  connected: boolean;
  keyring_available: boolean;
  keyring_backend: string;
  client_id: string;
  root_folder_id: string | null;
  builtin_oauth_configured?: boolean;
}

type SettingsTab = 'appearance' | 'sync' | 'indexing' | 'vault' | 'about';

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

function formatBytesMb(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${bytes} B`;
}

interface SettingsModalProps {
  open: boolean;
  theme: ThemeId;
  settings: AppSettings;
  syncState: SyncState;
  syncProgress?: SyncProgressEvent | null;
  vaultUnlocked: boolean;
  hasVaultHeader: boolean;
  onClose: () => void;
  onChangeTheme: (theme: ThemeId) => void;
  onUpdateSettings: (next: AppSettings) => void;
  onToggleSync: () => void;
  onToggleVault: () => void;
  onOpenVaultSetup: () => void;
  onLibraryChanged?: () => void;
  onOpenOnboarding?: () => void;
}

export function SettingsModal({
  open,
  theme,
  settings,
  syncState,
  syncProgress,
  vaultUnlocked,
  hasVaultHeader,
  onClose,
  onChangeTheme,
  onUpdateSettings,
  onToggleSync,
  onToggleVault,
  onOpenVaultSetup,
  onLibraryChanged,
  onOpenOnboarding,
}: SettingsModalProps) {
  const [tab, setTab] = useState<SettingsTab>('appearance');
  const [driveStatus, setDriveStatus] = useState<GDriveStatusDto | null>(null);
  const [clientIdInput, setClientIdInput] = useState('');
  const [clientSecretInput, setClientSecretInput] = useState('');
  const [driveBusy, setDriveBusy] = useState(false);
  const [driveMsg, setDriveMsg] = useState<string | null>(null);
  const [showCustomOAuth, setShowCustomOAuth] = useState(false);
  const [webdavStatus, setWebdavStatus] = useState<ProviderStatusDto | null>(null);
  const [webdavUrl, setWebdavUrl] = useState('');
  const [webdavUser, setWebdavUser] = useState('');
  const [webdavPass, setWebdavPass] = useState('');
  const [webdavBusy, setWebdavBusy] = useState(false);
  const [webdavMsg, setWebdavMsg] = useState<{ text: string; isError: boolean } | null>(null);
  const [s3Status, setS3Status] = useState<ProviderStatusDto | null>(null);
  const [s3Endpoint, setS3Endpoint] = useState('');
  const [s3Bucket, setS3Bucket] = useState('');
  const [s3Region, setS3Region] = useState('auto');
  const [s3AccessKey, setS3AccessKey] = useState('');
  const [s3SecretKey, setS3SecretKey] = useState('');
  const [s3Busy, setS3Busy] = useState(false);
  const [s3Msg, setS3Msg] = useState<{ text: string; isError: boolean } | null>(null);
  const [stInfo, setStInfo] = useState<SyncthingBundleInfoDto | null>(null);
  const [stDirInput, setStDirInput] = useState('');
  const [stBusy, setStBusy] = useState(false);
  const [stMsg, setStMsg] = useState<{ text: string; isError: boolean } | null>(null);
  const [dupGroups, setDupGroups] = useState<DuplicateGroupDto[] | null>(null);
  const [dupBusy, setDupBusy] = useState(false);
  const [dupMsg, setDupMsg] = useState<string | null>(null);
  const [updateBusy, setUpdateBusy] = useState(false);
  const [updateInfo, setUpdateInfo] = useState<{
    status: 'up-to-date' | 'available' | 'error';
    message: string;
    url?: string;
  } | null>(null);
  const currentUiFontId = normalizeReaderFontId(settings.uiFontFamily ?? 'noto-sans');
  const currentUiFontSize = Math.min(
    24,
    Math.max(12, Number.isFinite(settings.uiFontSize) ? settings.uiFontSize : 16),
  );

  const updateUiTypography = (nextFontId: string, nextFontSize: number) => {
    const clamped = Math.min(24, Math.max(12, nextFontSize));
    onUpdateSettings({
      ...settings,
      uiFontFamily: nextFontId,
      uiFontSize: clamped,
    });
  };

  const selectedProvider = settings.syncProvider ?? 'local';

  useEffect(() => {
    setClientSecretInput('');
    setDriveMsg(null);
    setWebdavPass('');
    setWebdavMsg(null);
    setS3AccessKey('');
    setS3SecretKey('');
    setS3Msg(null);
    if (!open || tab !== 'sync' || !isTauriRuntime()) return;
    let cancelled = false;
    if (selectedProvider === 'gdrive') {
      void invokeCommand<GDriveStatusDto>('gdrive_status')
        .then((status) => {
          if (cancelled) return;
          setDriveStatus(status);
          if (status.client_id) setClientIdInput(status.client_id);
        })
        .catch(() => {
          if (!cancelled) {
            setDriveStatus({
              connected: false,
              keyring_available: false,
              keyring_backend: 'Indisponível',
              client_id: '',
              root_folder_id: null,
            });
            setDriveMsg('Falha ao consultar status do keyring local.');
          }
        });
    } else if (selectedProvider === 'webdav') {
      void invokeCommand<ProviderStatusDto>('webdav_status')
        .then((st) => {
          if (cancelled) return;
          setWebdavStatus(st);
          if (st.endpoint) setWebdavUrl(st.endpoint);
          if (st.account) setWebdavUser(st.account);
        })
        .catch(() => {
          if (!cancelled) {
            setWebdavStatus({
              connected: false,
              endpoint: '',
              account: '',
              keyring_available: false,
              keyring_backend: 'Indisponível',
            });
            setWebdavMsg({ text: 'Falha ao consultar status do WebDAV/keyring.', isError: true });
          }
        });
    } else if (selectedProvider === 'syncthing') {
      void invokeCommand<SyncthingBundleInfoDto>('syncthing_get_bundle_info')
        .then((info) => {
          if (cancelled) return;
          setStInfo(info);
          setStDirInput((prev) => prev || info.display_dir || info.detected_dir || info.saved_dir || '');
        })
        .catch(() => {});
    } else if (selectedProvider === 's3') {
      void invokeCommand<ProviderStatusDto>('s3_status')
        .then((st) => {
          if (cancelled) return;
          setS3Status(st);
          if (st.endpoint) setS3Endpoint(st.endpoint);
          if (st.account) setS3Bucket(st.account);
          if (st.region) setS3Region(st.region);
        })
        .catch(() => {
          if (!cancelled) {
            setS3Status({
              connected: false,
              endpoint: '',
              account: '',
              region: 'auto',
              keyring_available: false,
              keyring_backend: 'Indisponível',
            });
            setS3Msg({ text: 'Falha ao consultar status do S3/keyring.', isError: true });
          }
        });
    }
    return () => {
      cancelled = true;
    };
  }, [open, tab, selectedProvider]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);

  if (!open) return null;

  const handleWebdavConnect = async () => {
    setWebdavBusy(true);
    setWebdavMsg(null);
    try {
      const next = await invokeCommand<ProviderStatusDto>('webdav_connect', {
        url: webdavUrl,
        username: webdavUser,
        password: webdavPass,
      });
      setWebdavStatus(next);
      setWebdavPass('');
      setWebdavMsg({ text: `WebDAV conectado (${next.keyring_backend}).`, isError: false });
    } catch (err) {
      setWebdavMsg({
        text: typeof err === 'string' ? err : 'Falha ao conectar WebDAV.',
        isError: true,
      });
    } finally {
      setWebdavBusy(false);
    }
  };

  const handleWebdavDisconnect = async () => {
    setWebdavBusy(true);
    setWebdavMsg(null);
    try {
      await invokeCommand('webdav_disconnect');
      setWebdavStatus((prev) => (prev ? { ...prev, connected: false } : null));
      setWebdavUrl('');
      setWebdavUser('');
      setWebdavPass('');
      setWebdavMsg({ text: 'Credenciais WebDAV removidas do keyring.', isError: false });
    } catch (err) {
      setWebdavMsg({
        text: typeof err === 'string' ? err : 'Falha ao desconectar WebDAV.',
        isError: true,
      });
    } finally {
      setWebdavBusy(false);
    }
  };

  const handleWebdavSync = async () => {
    setWebdavBusy(true);
    setWebdavMsg(null);
    try {
      const r = await invokeCommand<CloudSyncReportDto>('webdav_sync_now');
      const errInfo = r.last_error ? ` · ${r.last_error}` : '';
      const progInfo = r.progress_updated ? ` · ${r.progress_updated} progresso(s) atualizado(s)` : '';
      setWebdavMsg({
        text: `Enviado(s): ${r.uploaded} · Ignorado(s): ${r.skipped} · Falha(s): ${r.failed}${progInfo}${errInfo}`,
        isError: r.failed > 0 || r.skipped > 0,
      });
      if (r.progress_updated && r.progress_updated > 0) {
        onLibraryChanged?.();
      }
    } catch (err) {
      setWebdavMsg({
        text: typeof err === 'string' ? err : 'Falha ao sincronizar via WebDAV.',
        isError: true,
      });
    } finally {
      setWebdavBusy(false);
    }
  };

  const handleS3Connect = async () => {
    setS3Busy(true);
    setS3Msg(null);
    try {
      const next = await invokeCommand<ProviderStatusDto>('s3_connect', {
        endpoint: s3Endpoint,
        bucket: s3Bucket,
        region: s3Region || 'auto',
        accessKey: s3AccessKey,
        secretKey: s3SecretKey,
      });
      setS3Status(next);
      setS3AccessKey('');
      setS3SecretKey('');
      setS3Msg({ text: `Bucket S3 conectado (${next.keyring_backend}).`, isError: false });
    } catch (err) {
      setS3Msg({
        text: typeof err === 'string' ? err : 'Falha ao conectar ao bucket S3.',
        isError: true,
      });
    } finally {
      setS3Busy(false);
    }
  };

  const handleSyncthingPickDir = async () => {
    setStMsg(null);
    try {
      const picked = await invokeCommand<string | null>('syncthing_pick_bundle_dir');
      if (picked) {
        setStDirInput(picked);
        const info = await invokeCommand<SyncthingBundleInfoDto>('syncthing_get_bundle_info').catch(
          () => null,
        );
        if (info) setStInfo(info);
      }
    } catch (err) {
      setStMsg({
        text: typeof err === 'string' ? err : 'Digite o caminho da pasta manualmente.',
        isError: true,
      });
    }
  };

  const handleSyncthingExport = async () => {
    setStBusy(true);
    setStMsg(null);
    try {
      const report = await invokeCommand<SyncthingBundleReportDto | null>(
        'syncthing_export_bundle',
        { targetDir: stDirInput.trim() || null },
      );
      if (!report) return;
      setStDirInput(report.bundle_dir);
      const progInfo = report.progress_updated
        ? `, ${report.progress_updated} progresso(s) recebido(s)`
        : '';
      setStMsg({
        text: `Exportado para ${report.bundle_dir} · ${report.processed} novo(s), ${report.skipped} já atualizado(s), ${report.covers} capa(s), ${report.metadata} metadado(s)${progInfo}.`,
        isError: report.failed > 0,
      });
      const info = await invokeCommand<SyncthingBundleInfoDto>('syncthing_get_bundle_info').catch(
        () => null,
      );
      if (info) setStInfo(info);
      if (report.progress_updated && report.progress_updated > 0) {
        onLibraryChanged?.();
      }
    } catch (err) {
      setStMsg({
        text: typeof err === 'string' ? err : 'Falha ao exportar pacote Syncthing.',
        isError: true,
      });
    } finally {
      setStBusy(false);
    }
  };

  const handleSyncthingImport = async () => {
    setStBusy(true);
    setStMsg(null);
    try {
      const report = await invokeCommand<SyncthingBundleReportDto | null>(
        'syncthing_import_bundle',
        { sourceDir: stDirInput.trim() || null },
      );
      if (!report) return;
      setStDirInput(report.bundle_dir);
      const progInfo = report.progress_updated
        ? `, ${report.progress_updated} progresso(s) atualizado(s)`
        : '';
      setStMsg({
        text: `Importado de ${report.bundle_dir} · ${report.processed} novo(s), ${report.skipped} já presente(s), ${report.covers} capa(s), ${report.metadata} metadado(s)${progInfo}.`,
        isError: report.failed > 0,
      });
      const info = await invokeCommand<SyncthingBundleInfoDto>('syncthing_get_bundle_info').catch(
        () => null,
      );
      if (info) setStInfo(info);
      onLibraryChanged?.();
    } catch (err) {
      setStMsg({
        text: typeof err === 'string' ? err : 'Falha ao importar pacote Syncthing.',
        isError: true,
      });
    } finally {
      setStBusy(false);
    }
  };

  const handleS3Disconnect = async () => {
    setS3Busy(true);
    setS3Msg(null);
    try {
      await invokeCommand('s3_disconnect');
      setS3Status((prev) => (prev ? { ...prev, connected: false } : null));
      setS3Endpoint('');
      setS3Bucket('');
      setS3Region('auto');
      setS3AccessKey('');
      setS3SecretKey('');
      setS3Msg({ text: 'Credenciais S3 removidas do keyring.', isError: false });
    } catch (err) {
      setS3Msg({
        text: typeof err === 'string' ? err : 'Falha ao desconectar S3.',
        isError: true,
      });
    } finally {
      setS3Busy(false);
    }
  };

  const handleS3Sync = async () => {
    setS3Busy(true);
    setS3Msg(null);
    try {
      const r = await invokeCommand<CloudSyncReportDto>('s3_sync_now');
      const errInfo = r.last_error ? ` · ${r.last_error}` : '';
      const progInfo = r.progress_updated ? ` · ${r.progress_updated} progresso(s) atualizado(s)` : '';
      setS3Msg({
        text: `Enviado(s): ${r.uploaded} · Ignorado(s): ${r.skipped} · Falha(s): ${r.failed}${progInfo}${errInfo}`,
        isError: r.failed > 0 || r.skipped > 0,
      });
      if (r.progress_updated && r.progress_updated > 0) {
        onLibraryChanged?.();
      }
    } catch (err) {
      setS3Msg({
        text: typeof err === 'string' ? err : 'Falha ao sincronizar via S3.',
        isError: true,
      });
    } finally {
      setS3Busy(false);
    }
  };

  const handleDriveConnect = async () => {
    setDriveBusy(true);
    setDriveMsg(null);
    try {
      const next = await invokeCommand<GDriveStatusDto>('gdrive_connect', {
        clientId: clientIdInput,
        clientSecret: clientSecretInput || null,
      });
      setDriveStatus(next);
      setClientSecretInput('');
      setDriveMsg('Google Drive conectado e token salvo no keyring.');
    } catch (err) {
      setDriveMsg(typeof err === 'string' ? err : 'Falha ao conectar Google Drive.');
    } finally {
      setDriveBusy(false);
    }
  };

  const handleDriveDisconnect = async () => {
    setDriveBusy(true);
    setDriveMsg(null);
    try {
      await invokeCommand('gdrive_disconnect');
      setDriveStatus((prev) => (prev ? { ...prev, connected: false, root_folder_id: null } : null));
      setDriveMsg('Conta desconectada e token removido do keyring.');
    } catch (err) {
      setDriveMsg(typeof err === 'string' ? err : 'Falha ao desconectar conta.');
    } finally {
      setDriveBusy(false);
    }
  };

  const handleSyncNow = async () => {
    setDriveBusy(true);
    setDriveMsg(null);
    try {
      const report = await invokeCommand<{
        pulled_changes: number;
        progress_updated?: number;
        cursor_reset: boolean;
        root_folder_id: string;
      }>('gdrive_sync_now');
      setDriveStatus((prev) =>
        prev ? { ...prev, root_folder_id: report.root_folder_id } : null,
      );
      const progInfo = report.progress_updated
        ? ` · ${report.progress_updated} progresso(s) atualizado(s)`
        : '';
      setDriveMsg(
        report.cursor_reset
          ? 'Cursor expirado reiniciado no Google Drive.'
          : `Sincronizado (${report.pulled_changes} alteração(ões) detectada(s)${progInfo}).`,
      );
      if (report.progress_updated && report.progress_updated > 0) {
        onLibraryChanged?.();
      }
    } catch (err) {
      setDriveMsg(typeof err === 'string' ? err : 'Falha ao sincronizar com o Drive.');
    } finally {
      setDriveBusy(false);
    }
  };

  const handleImportOAuthJson = async (file: File | undefined) => {
    if (!file) return;
    if (file.size > 64 * 1024) {
      setDriveMsg('Arquivo muito grande para credenciais OAuth (máx. 64 KB).');
      return;
    }
    try {
      const text = await file.text();
      const parsed = JSON.parse(text) as {
        installed?: { client_id?: unknown; client_secret?: unknown };
        web?: { client_id?: unknown; client_secret?: unknown };
        client_id?: unknown;
        client_secret?: unknown;
      };
      const source = parsed.installed ?? parsed.web ?? parsed;
      const cid = typeof source?.client_id === 'string' ? source.client_id.trim() : '';
      const csec = typeof source?.client_secret === 'string' ? source.client_secret.trim() : '';
      if (!cid || !cid.endsWith('.apps.googleusercontent.com')) {
        setDriveMsg(
          'JSON inválido: não encontrei um client_id do Google Cloud (.apps.googleusercontent.com).',
        );
        return;
      }
      setClientIdInput(cid);
      if (csec) setClientSecretInput(csec);
      setDriveMsg(
        `Credenciais carregadas de "${file.name}". Clique em "Conectar Google Drive".`,
      );
    } catch {
      setDriveMsg('Não foi possível ler este arquivo .json.');
    }
  };

  const handleEnsureLayout = async () => {
    setDriveBusy(true);
    setDriveMsg(null);
    try {
      const rootId = await invokeCommand<string>('gdrive_ensure_layout');
      setDriveStatus((prev) => (prev ? { ...prev, root_folder_id: rootId } : null));
      setDriveMsg('Árvore Cerne (public, .meta, vault) verificada no Google Drive.');
    } catch (err) {
      setDriveMsg(typeof err === 'string' ? err : 'Falha ao preparar pastas no Drive.');
    } finally {
      setDriveBusy(false);
    }
  };

  const toggleFormat = (fmt: DocFormat) => {
    const exists = settings.indexedFormats.includes(fmt);
    const next = exists
      ? settings.indexedFormats.filter((f) => f !== fmt)
      : [...settings.indexedFormats, fmt];
    onUpdateSettings({ ...settings, indexedFormats: next });
  };

  const handleCheckUpdates = async () => {
    const CURRENT_VERSION = APP_VERSION;
    setUpdateBusy(true);
    setUpdateInfo(null);
    try {
      const resp = await fetch(
        'https://api.github.com/repos/JhosefBeirigo/Cerne/releases/latest',
        { headers: { Accept: 'application/vnd.github+json' } },
      );
      if (resp.status === 404) {
        setUpdateInfo({
          status: 'up-to-date',
          message: `Você está na versão ${CURRENT_VERSION}. Nenhuma release publicada ainda.`,
        });
        return;
      }
      if (!resp.ok) {
        throw new Error(`HTTP ${resp.status}`);
      }
      const data = (await resp.json()) as { tag_name?: string; html_url?: string };
      const latest = (data.tag_name ?? '').trim();
      const url =
        typeof data.html_url === 'string' && data.html_url.startsWith('https://github.com/')
          ? data.html_url
          : 'https://github.com/JhosefBeirigo/Cerne/releases';
      if (latest && latest !== CURRENT_VERSION) {
        setUpdateInfo({
          status: 'available',
          message: `Nova versão disponível: ${latest} (atual: ${CURRENT_VERSION}).`,
          url,
        });
      } else {
        setUpdateInfo({
          status: 'up-to-date',
          message: `Você já está na versão mais recente (${CURRENT_VERSION}).`,
        });
      }
    } catch {
      setUpdateInfo({
        status: 'error',
        message: 'Não foi possível verificar atualizações agora (verifique sua conexão).',
      });
    } finally {
      setUpdateBusy(false);
    }
  };

  const handleScanDuplicates = async () => {
    if (!isTauriRuntime()) {
      setDupMsg('Disponível no aplicativo desktop (SQLite local).');
      return;
    }
    setDupBusy(true);
    setDupMsg(null);
    try {
      const groups = await invokeCommand<DuplicateGroupDto[]>('find_duplicates');
      setDupGroups(groups);
      if (groups.length === 0) {
        setDupMsg('Nenhum arquivo duplicado encontrado!');
      }
    } catch (err) {
      setDupMsg(typeof err === 'string' ? err : 'Falha ao buscar arquivos duplicados.');
    } finally {
      setDupBusy(false);
    }
  };

  const handleRemoveDuplicates = async (permanent: boolean) => {
    if (!dupGroups || dupGroups.length === 0) return;
    const ids = dupGroups.flatMap((g) => g.duplicates.map((d) => d.id));
    if (ids.length === 0) return;
    if (permanent) {
      const ok = await confirmAction({
        title: 'Excluir duplicados permanentemente',
        message: `Excluir permanentemente ${ids.length} cópia(s) duplicada(s)? A cópia original de cada grupo será mantida.`,
        confirmLabel: 'Excluir',
        destructive: true,
      });
      if (!ok) return;
    }
    setDupBusy(true);
    setDupMsg(null);
    try {
      const report = await invokeCommand<RemoveDuplicatesReport>('remove_duplicates', {
        fileIds: ids,
        permanent,
      });
      setDupGroups([]);
      setDupMsg(
        report.permanent
          ? `${report.removed_count} cópia(s) excluída(s) · ${formatBytesMb(report.freed_bytes)} liberados.`
          : `${report.removed_count} cópia(s) movida(s) para a Lixeira · ${formatBytesMb(report.freed_bytes)} recuperáveis.`,
      );
      onLibraryChanged?.();
    } catch (err) {
      setDupMsg(typeof err === 'string' ? err : 'Falha ao remover duplicados.');
    } finally {
      setDupBusy(false);
    }
  };

  const dupExtraCount = dupGroups?.reduce((acc, g) => acc + g.duplicates.length, 0) ?? 0;
  const dupFreedBytes =
    dupGroups?.reduce((acc, g) => acc + g.size_bytes * g.duplicates.length, 0) ?? 0;

  const tabs: { id: SettingsTab; label: string; icon: typeof Palette }[] = [
    { id: 'appearance', label: 'Aparência', icon: Palette },
    { id: 'sync', label: 'Sincronização', icon: Cloud },
    { id: 'indexing', label: 'Dados & Índice', icon: Database },
    { id: 'vault', label: 'Cofre E2EE', icon: ShieldCheck },
    { id: 'about', label: 'Sobre', icon: Info },
  ];

  return (
    <div
      role="dialog"
      aria-modal="true"
      className="cerne-fade-in fixed inset-0 z-50 flex items-end justify-center bg-black/55 p-0 sm:items-center sm:p-4"
      onClick={onClose}
    >
      <div
        className="cerne-pop flex h-[90dvh] w-full max-w-2xl flex-col overflow-hidden rounded-t-2xl border border-surface-border bg-surface-card shadow-2xl sm:h-[540px] sm:max-h-[88vh] sm:flex-row sm:rounded-2xl"
        style={{ paddingBottom: 'env(safe-area-inset-bottom)' }}
        onClick={(e) => e.stopPropagation()}
      >
        {/* Cabeçalho mobile + abas horizontais roláveis; sidebar vertical no desktop */}
        <nav className="flex shrink-0 flex-col border-b border-surface-border bg-surface-panel sm:w-44 sm:border-b-0 sm:border-r sm:p-3">
          <div className="flex items-center justify-between px-4 pb-2 pt-3 sm:px-2 sm:pb-3 sm:pt-0">
            <div className="text-xs font-semibold text-ink-primary">Configurações</div>
            <button
              onClick={onClose}
              className="rounded-md p-1 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary sm:hidden"
              aria-label="Fechar configurações"
            >
              <X className="h-4 w-4" />
            </button>
          </div>
          <div className="flex gap-1 overflow-x-auto px-3 pb-2.5 sm:flex-col sm:gap-0.5 sm:overflow-visible sm:px-0 sm:pb-0">
            {tabs.map((item) => {
              const Icon = item.icon;
              const active = tab === item.id;
              return (
                <button
                  key={item.id}
                  onClick={() => setTab(item.id)}
                  className={`flex shrink-0 items-center gap-1.5 whitespace-nowrap rounded-lg px-2.5 py-1.5 text-left text-xs transition sm:w-full sm:gap-2 ${
                    active
                      ? 'bg-accent-soft font-medium text-accent'
                      : 'text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
                  }`}
                >
                  <Icon className="h-3.5 w-3.5 shrink-0" />
                  {item.label}
                </button>
              );
            })}
          </div>
        </nav>

        {/* Conteúdo */}
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          <div className="hidden items-center justify-between border-b border-surface-border px-5 py-3.5 sm:flex">
            <h2 className="text-sm font-semibold text-ink-primary">
              {tabs.find((t) => t.id === tab)?.label}
            </h2>
            <button
              onClick={onClose}
              className="rounded-md p-1 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
              aria-label="Fechar configurações"
            >
              <X className="h-4 w-4" />
            </button>
          </div>

          <div className="flex-1 space-y-4 overflow-y-auto p-4 text-xs sm:space-y-5 sm:p-5">
            {tab === 'appearance' && (
              <>
                <div>
                  <div className="mb-2 text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
                    Tema do aplicativo
                  </div>
                  <div className="grid grid-cols-2 gap-2">
                    {THEMES.map((t) => {
                      const active = theme === t.id;
                      return (
                        <button
                          key={t.id}
                          onClick={() => onChangeTheme(t.id)}
                          className={`flex items-center justify-between rounded-lg border px-3 py-2 text-left transition ${
                            active
                              ? 'border-accent bg-accent-soft/50 font-medium text-accent'
                              : 'border-surface-border bg-surface-bg text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
                          }`}
                        >
                          <span className="flex items-center gap-2">
                            <span
                              className="h-3 w-3 rounded-full border border-black/15"
                              style={{ backgroundColor: t.swatch }}
                            />
                            {t.label}
                          </span>
                          {active && <Check className="h-3.5 w-3.5" />}
                        </button>
                      );
                    })}
                  </div>
                </div>

                <div className="flex items-center justify-between border-t border-surface-border pt-4">
                  <div>
                    <div className="font-medium text-ink-primary">Visualização padrão</div>
                    <div className="text-[11px] text-ink-muted">
                      Grade com capas ou lista compacta
                    </div>
                  </div>
                  <div className="flex rounded-lg border border-surface-border bg-surface-bg p-0.5">
                    <button
                      onClick={() => onUpdateSettings({ ...settings, defaultView: 'grid' })}
                      className={`flex items-center gap-1 rounded px-2.5 py-1 ${
                        settings.defaultView === 'grid'
                          ? 'bg-surface-card text-ink-primary shadow-sm'
                          : 'text-ink-muted'
                      }`}
                    >
                      <LayoutGrid className="h-3.5 w-3.5" /> Grade
                    </button>
                    <button
                      onClick={() => onUpdateSettings({ ...settings, defaultView: 'list' })}
                      className={`flex items-center gap-1 rounded px-2.5 py-1 ${
                        settings.defaultView === 'list'
                          ? 'bg-surface-card text-ink-primary shadow-sm'
                          : 'text-ink-muted'
                      }`}
                    >
                      <List className="h-3.5 w-3.5" /> Lista
                    </button>
                  </div>
                </div>

                <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-surface-border bg-surface-card px-3 py-2.5">
                  <div>
                    <div className="font-medium text-ink-primary">Tamanho das capas</div>
                    <div className="text-[11px] text-ink-muted">
                      Use Compacto para caber mais livros por linha na grade.
                    </div>
                  </div>
                  <div className="flex rounded-lg border border-surface-border bg-surface-bg p-0.5 text-[11px]">
                    {(
                      [
                        { id: 'compact', label: 'Compacto' },
                        { id: 'normal', label: 'Médio' },
                        { id: 'large', label: 'Grande' },
                      ] as const
                    ).map((opt) => (
                      <button
                        key={opt.id}
                        type="button"
                        onClick={() => onUpdateSettings({ ...settings, coverSize: opt.id })}
                        className={`rounded px-2.5 py-1 transition ${
                          (settings.coverSize ?? 'normal') === opt.id
                            ? 'bg-surface-card font-medium text-ink-primary shadow-sm'
                            : 'text-ink-muted hover:text-ink-primary'
                        }`}
                      >
                        {opt.label}
                      </button>
                    ))}
                  </div>
                </div>

                <ToggleRow
                  title='Estante "Continuar lendo"'
                  description="Mostrar atalhos dos livros em andamento no topo da Biblioteca."
                  checked={settings.showContinueShelf}
                  onChange={(v) => onUpdateSettings({ ...settings, showContinueShelf: v })}
                />

                <div className="space-y-3 border-t border-surface-border pt-4">
                  <div className="flex items-center justify-between">
                    <div>
                      <div className="text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
                        Fonte e tamanho da interface
                      </div>
                      <div className="text-[11px] text-ink-muted">
                        Altera o texto de todo o aplicativo ao vivo
                      </div>
                    </div>
                    <div className="flex items-center overflow-hidden rounded-lg border border-surface-border bg-surface-bg">
                      <button
                        onClick={() => updateUiTypography(currentUiFontId, currentUiFontSize - 1)}
                        className="px-2.5 py-1 text-xs font-medium text-ink-primary transition hover:bg-surface-hover"
                        aria-label="Diminuir fonte da interface"
                      >
                        A-
                      </button>
                      <span className="border-x border-surface-border px-2 py-1 text-[11px] tabular-nums text-ink-secondary">
                        {currentUiFontSize}px
                      </span>
                      <button
                        onClick={() => updateUiTypography(currentUiFontId, currentUiFontSize + 1)}
                        className="px-2.5 py-1 text-xs font-semibold text-ink-primary transition hover:bg-surface-hover"
                        aria-label="Aumentar fonte da interface"
                      >
                        A+
                      </button>
                    </div>
                  </div>

                  <input
                    type="range"
                    min={12}
                    max={24}
                    step={1}
                    value={currentUiFontSize}
                    onChange={(e) => updateUiTypography(currentUiFontId, Number(e.target.value))}
                    className="w-full accent-accent"
                  />

                  <div
                    className="rounded-lg border border-surface-border bg-surface-bg px-3 py-2 text-ink-primary"
                    style={{
                      fontFamily: getReaderFontCss(currentUiFontId),
                      lineHeight: 1.45,
                    }}
                  >
                    Prévia da interface — Cerne Biblioteca Offline
                  </div>

                  <div className="space-y-2.5">
                    {(
                      [
                        ['serif', 'Serifadas (8)'],
                        ['sans', 'Sem serifa (2)'],
                        ['mono', 'Monoespaçadas (2)'],
                      ] as const
                    ).map(([cat, title]) => (
                      <div key={cat}>
                        <div className="mb-1 text-[10px] font-medium uppercase tracking-wider text-ink-muted">
                          {title}
                        </div>
                        <div className="grid grid-cols-2 gap-1.5">
                          {READER_FONTS.filter((f) => f.category === cat).map((font) => {
                            const active = currentUiFontId === font.id;
                            return (
                              <button
                                key={font.id}
                                onClick={() => updateUiTypography(font.id, currentUiFontSize)}
                                className={`flex items-center justify-between truncate rounded-lg border px-2.5 py-1.5 text-left text-xs transition ${
                                  active
                                    ? 'border-accent bg-accent-soft/50 font-semibold text-accent'
                                    : 'border-surface-border bg-surface-bg text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
                                }`}
                                style={{ fontFamily: font.css }}
                              >
                                <span className="truncate">{font.label}</span>
                                {active && <Check className="ml-1 h-3 w-3 shrink-0" />}
                              </button>
                            );
                          })}
                        </div>
                      </div>
                    ))}
                  </div>
                </div>

                <div className="space-y-2 border-t border-surface-border pt-4">
                  <div className="flex items-center justify-between gap-2">
                    <div className="text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
                      Estrutura das Pilhas (barra lateral)
                    </div>
                    {onOpenOnboarding && (
                      <button
                        onClick={() => {
                          onClose();
                          onOpenOnboarding();
                        }}
                        className="text-[11px] font-medium text-accent hover:underline"
                      >
                        Refazer assistente inicial
                      </button>
                    )}
                  </div>
                  <div className="grid grid-cols-1 gap-1.5 sm:grid-cols-3">
                    {STACK_PRESET_OPTIONS.map((opt) => {
                      const active = (settings.stacksPreset ?? 'detailed') === opt.id;
                      return (
                        <button
                          key={opt.id}
                          onClick={() =>
                            onUpdateSettings({ ...settings, stacksPreset: opt.id })
                          }
                          className={`rounded-lg border px-2.5 py-2 text-left transition ${
                            active
                              ? 'border-accent bg-accent-soft/60 text-accent'
                              : 'border-surface-border bg-surface-bg text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
                          }`}
                        >
                          <div className="text-[11px] font-semibold">{opt.label}</div>
                          <div className="mt-0.5 line-clamp-2 text-[10px] opacity-80">
                            {opt.description}
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </div>
              </>
            )}

            {tab === 'sync' && (
              <>
                <div className="space-y-2 rounded-xl border border-surface-border bg-surface-bg p-3.5">
                  <div className="text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
                    Provedor preferido de sincronização
                  </div>
                  <div className="grid grid-cols-2 gap-1.5 sm:grid-cols-3">
                    {(
                      [
                        ['webdav', 'WebDAV', 'Koofr / Nextcloud'],
                        ['syncthing', 'Syncthing', 'P2P sem nuvem'],
                        ['s3', 'S3-compatível', 'R2 / Backblaze B2'],
                        ['gdrive', 'Google Drive', 'BYOC (OAuth)'],
                        ['local', 'Só local', 'Sem nuvem'],
                      ] as const
                    ).map(([id, label, hint]) => {
                      const active = (settings.syncProvider ?? 'local') === id;
                      return (
                        <button
                          key={id}
                          type="button"
                          onClick={() => onUpdateSettings({ ...settings, syncProvider: id })}
                          className={`rounded-lg border px-2.5 py-2 text-left transition ${
                            active
                              ? 'border-accent bg-accent-soft/60 text-accent'
                              : 'border-surface-border bg-surface-card text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
                          }`}
                        >
                          <div className="text-[11px] font-semibold">{label}</div>
                          <div className="text-[10px] opacity-80">{hint}</div>
                        </button>
                      );
                    })}
                  </div>
                  {settings.syncProvider === 'webdav' && (
                    <div className="space-y-2 rounded-lg border border-surface-border bg-surface-card p-3 text-[11px]">
                      <div className="flex items-center justify-between">
                        <span className="font-semibold text-ink-primary">WebDAV (Koofr / InfiniCLOUD / Nextcloud)</span>
                        <span className={`font-medium ${webdavStatus?.connected ? 'text-accent' : 'text-ink-muted'}`}>
                          {webdavStatus?.connected ? 'Conectado' : 'Desconectado'}
                        </span>
                      </div>
                      {!isTauriRuntime() ? (
                        <div className="text-[10px] text-ink-muted">
                          Disponível no aplicativo instalado (Linux).
                        </div>
                      ) : (
                        <>
                          <div className="flex items-center justify-between text-[10px] text-ink-muted">
                            <span>Keyring</span>
                            <span className="font-medium text-ink-secondary">
                              {webdavStatus?.keyring_backend ?? 'Detectando...'}
                            </span>
                          </div>
                          {webdavStatus?.keyring_available === false ? (
                            <div className="rounded-lg bg-surface-panel px-2.5 py-2 text-[10px] leading-relaxed text-ink-muted">
                              {webdavStatus.keyring_backend}. Use <strong>Syncthing</strong> para
                              sincronizar entre Linux e Android.
                            </div>
                          ) : !webdavStatus?.connected ? (
                            <div className="space-y-1.5">
                              <input
                                type="url"
                                autoComplete="off"
                                spellCheck={false}
                                value={webdavUrl}
                                onChange={(e) => setWebdavUrl(e.target.value)}
                                placeholder="https://app.koofr.net/dav/Koofr"
                                className="w-full rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 text-ink-primary outline-none focus:border-accent"
                              />
                              <input
                                type="text"
                                autoComplete="off"
                                spellCheck={false}
                                value={webdavUser}
                                onChange={(e) => setWebdavUser(e.target.value)}
                                placeholder="Usuário / e-mail"
                                className="w-full rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 text-ink-primary outline-none focus:border-accent"
                              />
                              <input
                                type="password"
                                autoComplete="off"
                                spellCheck={false}
                                value={webdavPass}
                                onChange={(e) => setWebdavPass(e.target.value)}
                                placeholder="Senha de app"
                                className="w-full rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 text-ink-primary outline-none focus:border-accent"
                              />
                              <button
                                type="button"
                                disabled={
                                  webdavBusy ||
                                  webdavStatus?.keyring_available !== true ||
                                  !webdavUrl.trim() ||
                                  !webdavUser.trim() ||
                                  !webdavPass
                                }
                                onClick={() => void handleWebdavConnect()}
                                className="w-full rounded-lg bg-accent px-3 py-1.5 font-medium text-accent-ink hover:opacity-90 disabled:opacity-50"
                              >
                                {webdavBusy ? 'Conectando...' : 'Conectar WebDAV'}
                              </button>
                            </div>
                          ) : (
                            <div className="flex flex-wrap gap-2">
                              <button
                                type="button"
                                disabled={webdavBusy}
                                onClick={() => void handleWebdavSync()}
                                className="flex-1 rounded-lg bg-accent px-2.5 py-1.5 font-medium text-accent-ink hover:opacity-90 disabled:opacity-50"
                              >
                                {webdavBusy ? 'Enviando...' : 'Enviar backup agora'}
                              </button>
                              <button
                                type="button"
                                disabled={webdavBusy}
                                onClick={() => void handleWebdavDisconnect()}
                                className="rounded-lg border border-warn/30 bg-warn-soft px-2.5 py-1.5 font-medium text-warn hover:opacity-90 disabled:opacity-50"
                              >
                                Desconectar
                              </button>
                            </div>
                          )}
                          {syncProgress?.provider === 'WebDAV' && (
                            <SyncProgressCard progress={syncProgress} />
                          )}
                          {webdavMsg && (
                            <div
                              className={`rounded px-2 py-1 text-[10px] ${
                                webdavMsg.isError
                                  ? 'bg-warn-soft text-warn'
                                  : 'bg-accent-soft text-accent'
                              }`}
                            >
                              {webdavMsg.text}
                            </div>
                          )}
                          <div className="text-[10px] text-ink-muted">
                            Faz envio manual unidirecional dos arquivos públicos para{' '}
                            <code>/Cerne/public/</code>.
                          </div>
                        </>
                      )}
                    </div>
                  )}
                  {settings.syncProvider === 'syncthing' && (
                    <div className="space-y-2.5 rounded-lg border border-surface-border bg-surface-card p-3 text-[11px]">
                      <div className="flex items-center justify-between gap-2">
                        <span className="font-semibold text-ink-primary">
                          Syncthing (Pasta completa P2P)
                        </span>
                        {stInfo?.has_manifest && (
                          <span className="shrink-0 rounded-full bg-accent-soft px-2 py-0.5 text-[10px] font-medium text-accent">
                            {stInfo.book_count} livro(s) · {stInfo.cover_count} capa(s)
                          </span>
                        )}
                      </div>
                      <p className="text-[10px] leading-relaxed text-ink-muted">
                        Transfere em um só pacote os <strong>livros</strong>,{' '}
                        <strong>capas já buscadas</strong>, <strong>nomes sanitizados</strong>,{' '}
                        <strong>pastas</strong>, <strong>favoritos</strong>,{' '}
                        <strong>progresso de leitura</strong> e{' '}
                        <strong>sinopses/metadados</strong> via <code>cerne-sync.json</code>.
                      </p>

                      {isTauriRuntime() ? (
                        <>
                          <div className="space-y-1.5">
                            <div className="flex gap-1.5">
                              <input
                                type="text"
                                autoComplete="off"
                                spellCheck={false}
                                value={stDirInput}
                                onChange={(e) => setStDirInput(e.target.value)}
                                placeholder={
                                  stInfo?.candidate_dirs?.[0] ??
                                  '/caminho/para/pasta/Cerne-Sync'
                                }
                                className="min-w-0 flex-1 rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 text-[11px] text-ink-primary outline-none focus:border-accent"
                              />
                              <button
                                type="button"
                                disabled={stBusy}
                                onClick={() => void handleSyncthingPickDir()}
                                className="shrink-0 rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 text-[10px] font-medium text-ink-secondary hover:bg-surface-hover hover:text-ink-primary disabled:opacity-50"
                              >
                                Pasta
                              </button>
                            </div>

                            {stInfo && stInfo.candidate_dirs.length > 0 && (
                              <div className="flex flex-wrap gap-1">
                                {stInfo.candidate_dirs.map((cand) => (
                                  <button
                                    key={cand}
                                    type="button"
                                    onClick={() => setStDirInput(cand)}
                                    className="rounded border border-surface-border bg-surface-bg px-1.5 py-0.5 text-[10px] text-ink-muted hover:bg-surface-hover hover:text-ink-primary"
                                  >
                                    {cand.replace('/storage/emulated/0/', '')}
                                  </button>
                                ))}
                              </div>
                            )}
                          </div>

                          <div className="flex flex-wrap gap-2">
                            <button
                              type="button"
                              disabled={stBusy}
                              onClick={() => void handleSyncthingImport()}
                              className="flex-1 rounded-lg bg-accent px-2.5 py-1.5 font-medium text-accent-ink hover:opacity-90 disabled:opacity-50"
                            >
                              {stBusy ? 'Processando…' : 'Importar do Syncthing'}
                            </button>
                            <button
                              type="button"
                              disabled={stBusy}
                              onClick={() => void handleSyncthingExport()}
                              className="flex-1 rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 font-medium text-ink-primary hover:bg-surface-hover disabled:opacity-50"
                            >
                              Exportar p/ Syncthing
                            </button>
                          </div>

                          {syncProgress?.provider === 'Syncthing' && (
                            <SyncProgressCard progress={syncProgress} />
                          )}

                          <div className="space-y-2 rounded-lg bg-surface-bg/70 px-2.5 py-2 text-[10px] text-ink-secondary">
                            <label className="flex cursor-pointer items-center justify-between gap-2">
                              <span>Sincronizar automaticamente (ao abrir e em uso)</span>
                              <input
                                type="checkbox"
                                checked={settings.autoSyncOnOpen ?? true}
                                onChange={(e) =>
                                  onUpdateSettings({
                                    ...settings,
                                    autoSyncOnOpen: e.target.checked,
                                  })
                                }
                                className="h-3.5 w-3.5 accent-accent"
                              />
                            </label>
                            {(settings.autoSyncOnOpen ?? true) && (
                              <div className="flex items-center justify-between gap-2 border-t border-surface-border/60 pt-1.5">
                                <span className="text-ink-muted">Intervalo durante o uso</span>
                                <select
                                  value={settings.syncIntervalMinutes || 15}
                                  onChange={(e) =>
                                    onUpdateSettings({
                                      ...settings,
                                      syncIntervalMinutes: Number(e.target.value),
                                    })
                                  }
                                  className="rounded border border-surface-border bg-surface-card px-2 py-0.5 text-[10px] text-ink-primary outline-none focus:border-accent"
                                >
                                  <option value={5}>5 min</option>
                                  <option value={15}>15 min</option>
                                  <option value={30}>30 min</option>
                                  <option value={60}>60 min</option>
                                </select>
                              </div>
                            )}
                          </div>

                          {stMsg && (
                            <div
                              className={`rounded px-2 py-1.5 text-[10px] leading-relaxed ${
                                stMsg.isError
                                  ? 'bg-warn-soft text-warn'
                                  : 'bg-accent-soft text-accent'
                              }`}
                            >
                              {stMsg.text}
                            </div>
                          )}
                        </>
                      ) : (
                        <div className="text-[10px] text-ink-muted">
                          Disponível no aplicativo instalado (Linux e Android).
                        </div>
                      )}
                    </div>
                  )}
                  {settings.syncProvider === 's3' && (
                    <div className="space-y-2 rounded-lg border border-surface-border bg-surface-card p-3 text-[11px]">
                      <div className="flex items-center justify-between">
                        <span className="font-semibold text-ink-primary">S3-compatível (R2 / Backblaze B2)</span>
                        <span className={`font-medium ${s3Status?.connected ? 'text-accent' : 'text-ink-muted'}`}>
                          {s3Status?.connected ? 'Conectado' : 'Desconectado'}
                        </span>
                      </div>
                      {!isTauriRuntime() ? (
                        <div className="text-[10px] text-ink-muted">
                          Disponível no aplicativo instalado (Linux).
                        </div>
                      ) : (
                        <>
                          <div className="flex items-center justify-between text-[10px] text-ink-muted">
                            <span>Keyring</span>
                            <span className="font-medium text-ink-secondary">
                              {s3Status?.keyring_backend ?? 'Detectando...'}
                            </span>
                          </div>
                          {s3Status?.keyring_available === false ? (
                            <div className="rounded-lg bg-surface-panel px-2.5 py-2 text-[10px] leading-relaxed text-ink-muted">
                              {s3Status.keyring_backend}. Use <strong>Syncthing</strong> para
                              sincronizar entre Linux e Android.
                            </div>
                          ) : !s3Status?.connected ? (
                            <div className="space-y-1.5">
                              <input
                                type="url"
                                autoComplete="off"
                                spellCheck={false}
                                value={s3Endpoint}
                                onChange={(e) => setS3Endpoint(e.target.value)}
                                placeholder="https://<account>.r2.cloudflarestorage.com"
                                className="w-full rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 text-ink-primary outline-none focus:border-accent"
                              />
                              <div className="grid grid-cols-2 gap-1.5">
                                <input
                                  type="text"
                                  autoComplete="off"
                                  spellCheck={false}
                                  value={s3Bucket}
                                  onChange={(e) => setS3Bucket(e.target.value)}
                                  placeholder="Bucket"
                                  className="w-full rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 text-ink-primary outline-none focus:border-accent"
                                />
                                <input
                                  type="text"
                                  autoComplete="off"
                                  spellCheck={false}
                                  value={s3Region}
                                  onChange={(e) => setS3Region(e.target.value)}
                                  placeholder="Região (auto)"
                                  className="w-full rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 text-ink-primary outline-none focus:border-accent"
                                />
                              </div>
                              <input
                                type="text"
                                autoComplete="off"
                                spellCheck={false}
                                value={s3AccessKey}
                                onChange={(e) => setS3AccessKey(e.target.value)}
                                placeholder="Access Key ID"
                                className="w-full rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 text-ink-primary outline-none focus:border-accent"
                              />
                              <input
                                type="password"
                                autoComplete="off"
                                spellCheck={false}
                                value={s3SecretKey}
                                onChange={(e) => setS3SecretKey(e.target.value)}
                                placeholder="Secret Access Key"
                                className="w-full rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 text-ink-primary outline-none focus:border-accent"
                              />
                              <button
                                type="button"
                                disabled={
                                  s3Busy ||
                                  s3Status?.keyring_available !== true ||
                                  !s3Endpoint.trim() ||
                                  !s3Bucket.trim() ||
                                  !s3AccessKey.trim() ||
                                  !s3SecretKey
                                }
                                onClick={() => void handleS3Connect()}
                                className="w-full rounded-lg bg-accent px-3 py-1.5 font-medium text-accent-ink hover:opacity-90 disabled:opacity-50"
                              >
                                {s3Busy ? 'Conectando...' : 'Conectar Bucket S3'}
                              </button>
                            </div>
                          ) : (
                            <div className="flex flex-wrap gap-2">
                              <button
                                type="button"
                                disabled={s3Busy}
                                onClick={() => void handleS3Sync()}
                                className="flex-1 rounded-lg bg-accent px-2.5 py-1.5 font-medium text-accent-ink hover:opacity-90 disabled:opacity-50"
                              >
                                {s3Busy ? 'Enviando...' : 'Enviar backup agora'}
                              </button>
                              <button
                                type="button"
                                disabled={s3Busy}
                                onClick={() => void handleS3Disconnect()}
                                className="rounded-lg border border-warn/30 bg-warn-soft px-2.5 py-1.5 font-medium text-warn hover:opacity-90 disabled:opacity-50"
                              >
                                Desconectar
                              </button>
                            </div>
                          )}
                          {syncProgress?.provider === 'S3' && (
                            <SyncProgressCard progress={syncProgress} />
                          )}
                          {s3Msg && (
                            <div
                              className={`rounded px-2 py-1 text-[10px] ${
                                s3Msg.isError
                                  ? 'bg-warn-soft text-warn'
                                  : 'bg-accent-soft text-accent'
                              }`}
                            >
                              {s3Msg.text}
                            </div>
                          )}
                          <div className="text-[10px] text-ink-muted">
                            Faz envio manual unidirecional dos arquivos públicos para{' '}
                            <code>/Cerne/public/</code>.
                          </div>
                        </>
                      )}
                    </div>
                  )}
                </div>

                {(settings.syncProvider ?? 'local') === 'gdrive' && (
                <div className="space-y-3 rounded-xl border border-surface-border bg-surface-bg p-4">
                  <div className="flex items-center justify-between">
                    <div>
                      <div className="font-medium text-ink-primary">Google Drive (BYOC)</div>
                      <div className="mt-0.5 text-[11px] text-ink-muted">
                        Sincroniza direto com a sua conta do Google Drive.
                      </div>
                    </div>
                    <button
                      onClick={onToggleSync}
                      disabled={!driveStatus?.connected}
                      className="flex items-center gap-1.5 rounded-lg bg-accent px-3 py-1.5 font-medium text-accent-ink hover:opacity-90 disabled:opacity-50"
                    >
                      <RefreshCw className={`h-3.5 w-3.5 ${syncState === 'syncing' ? 'animate-spin' : ''}`} />
                      {!driveStatus?.connected
                        ? 'Desconectado'
                        : syncState === 'offline'
                          ? 'Status: Offline'
                          : syncState === 'syncing'
                            ? 'Sincronizando...'
                            : 'Em dia'}
                    </button>
                  </div>

                  {isTauriRuntime() && (
                    <div className="space-y-2.5 border-t border-surface-border pt-3 text-[11px]">
                      <div className="flex items-center justify-between text-ink-secondary">
                        <span>Keyring seguro</span>
                        <span className="font-medium text-ink-primary">
                          {driveStatus?.keyring_backend ?? 'Detectando...'}
                        </span>
                      </div>
                      <div className="flex items-center justify-between text-ink-secondary">
                        <span>Conexão OAuth</span>
                        <span
                          className={`font-medium ${driveStatus?.connected ? 'text-accent' : 'text-ink-muted'}`}
                        >
                          {driveStatus?.connected ? 'Conectado ao Google Drive' : 'Desconectado'}
                        </span>
                      </div>
                      {driveStatus?.connected && driveStatus.client_id && (
                        <div className="flex items-center justify-between gap-2 text-ink-secondary">
                          <span className="shrink-0">Credencial (Client ID)</span>
                          <span
                            className="truncate font-mono text-[10px] text-ink-primary"
                            title={driveStatus.client_id}
                          >
                            {driveStatus.client_id}
                          </span>
                        </div>
                      )}
                      {driveStatus?.connected && (
                        <div className="flex items-center justify-between gap-2 text-ink-secondary">
                          <span className="shrink-0">Pasta no Drive</span>
                          {driveStatus.root_folder_id ? (
                            <a
                              href={`https://drive.google.com/drive/folders/${encodeURIComponent(driveStatus.root_folder_id)}`}
                              target="_blank"
                              rel="noreferrer"
                              className="truncate font-medium text-accent hover:underline"
                              title={`ID: ${driveStatus.root_folder_id}`}
                            >
                              Meu Drive / Cerne ↗
                            </a>
                          ) : (
                            <span className="text-ink-muted">Meu Drive / Cerne (pendente)</span>
                          )}
                        </div>
                      )}

                      {driveStatus?.keyring_available === false ? (
                        <div className="rounded-lg bg-surface-panel px-2.5 py-2 text-[10px] leading-relaxed text-ink-muted">
                          {driveStatus.keyring_backend}. Use <strong>Syncthing</strong> para
                          sincronizar entre Linux e Android.
                        </div>
                      ) : !driveStatus?.connected ? (
                        <div className="space-y-2 pt-1">
                          {driveStatus?.builtin_oauth_configured && !showCustomOAuth ? (
                            <>
                              <button
                                disabled={driveBusy || driveStatus?.keyring_available !== true}
                                onClick={() => void handleDriveConnect()}
                                className="w-full rounded-lg bg-accent px-3 py-2 font-medium text-accent-ink hover:opacity-90 disabled:opacity-50"
                              >
                                {driveBusy
                                  ? 'Aguardando navegador...'
                                  : 'Entrar com Google (1 clique)'}
                              </button>
                              <button
                                type="button"
                                onClick={() => setShowCustomOAuth(true)}
                                className="w-full text-center text-[10px] text-ink-muted hover:text-ink-primary hover:underline"
                              >
                                Usar minhas próprias credenciais (avançado)
                              </button>
                            </>
                          ) : (
                            <>
                              {driveStatus?.builtin_oauth_configured && (
                                <button
                                  type="button"
                                  onClick={() => setShowCustomOAuth(false)}
                                  className="text-[10px] text-accent hover:underline"
                                >
                                  ← Voltar para Entrar com Google (1 clique)
                                </button>
                              )}
                              <label className="flex w-full cursor-pointer items-center justify-center gap-1.5 rounded-lg border border-dashed border-surface-border bg-surface-bg px-2.5 py-1.5 font-medium text-ink-secondary transition hover:border-accent/60 hover:bg-surface-hover hover:text-ink-primary">
                                <span>Importar JSON do Google Cloud</span>
                                <input
                                  type="file"
                                  accept="application/json,.json"
                                  className="hidden"
                                  onChange={(e) => {
                                    void handleImportOAuthJson(e.target.files?.[0]);
                                    e.target.value = '';
                                  }}
                                />
                              </label>
                              <input
                                type="text"
                                autoComplete="off"
                                spellCheck={false}
                                value={clientIdInput}
                                onChange={(e) => setClientIdInput(e.target.value)}
                                placeholder="OAuth Client ID (.apps.googleusercontent.com)"
                                className="w-full rounded-lg border border-surface-border bg-surface-card px-2.5 py-1.5 text-ink-primary outline-none focus:border-accent"
                              />
                              <input
                                type="password"
                                autoComplete="off"
                                spellCheck={false}
                                value={clientSecretInput}
                                onChange={(e) => setClientSecretInput(e.target.value)}
                                placeholder="Client Secret (obrigatório para app Desktop)"
                                className="w-full rounded-lg border border-surface-border bg-surface-card px-2.5 py-1.5 text-ink-primary outline-none focus:border-accent"
                              />
                              <button
                                disabled={
                                  driveBusy ||
                                  !clientIdInput.trim() ||
                                  driveStatus?.keyring_available !== true
                                }
                                onClick={() => void handleDriveConnect()}
                                className="w-full rounded-lg bg-accent px-3 py-1.5 font-medium text-accent-ink hover:opacity-90 disabled:opacity-50"
                              >
                                {driveBusy ? 'Aguardando navegador...' : 'Conectar Google Drive'}
                              </button>
                              {!driveStatus?.builtin_oauth_configured && (
                                <p className="text-[10px] leading-snug text-ink-muted">
                                  Para ativar o login em 1 clique neste build, compile com{' '}
                                  <code>CERNE_GDRIVE_CLIENT_ID</code>. Veja{' '}
                                  <strong>Ajuda (F1) → Google Drive</strong>.
                                </p>
                              )}
                            </>
                          )}
                        </div>
                      ) : (
                        <div className="space-y-1.5 pt-1">
                          <div className="flex flex-wrap gap-2">
                            <button
                              disabled={driveBusy}
                              onClick={() => void handleSyncNow()}
                              className="flex-1 rounded-lg bg-accent px-2.5 py-1.5 font-medium text-accent-ink hover:opacity-90 disabled:opacity-50"
                            >
                              {driveBusy ? 'Sincronizando...' : 'Sincronizar agora'}
                            </button>
                            <button
                              disabled={driveBusy}
                              onClick={() => void handleEnsureLayout()}
                              className="rounded-lg border border-surface-border bg-surface-card px-2.5 py-1.5 font-medium text-ink-primary hover:bg-surface-hover disabled:opacity-50"
                            >
                              Pastas
                            </button>
                            <button
                              disabled={driveBusy}
                              onClick={() => void handleDriveDisconnect()}
                              className="rounded-lg border border-warn/30 bg-warn-soft px-2.5 py-1.5 font-medium text-warn hover:opacity-90 disabled:opacity-50"
                            >
                              Desconectar
                            </button>
                          </div>
                          <p className="text-[10px] text-ink-muted">
                            Para trocar a conta ou importar outro arquivo <code>.json</code>, clique
                            em <strong>Desconectar</strong>.
                          </p>
                        </div>
                      )}

                      {syncProgress?.provider === 'Google Drive' && (
                        <SyncProgressCard progress={syncProgress} />
                      )}

                      {driveMsg && (
                        <div className="rounded-lg border border-surface-border bg-surface-card px-2.5 py-1.5 text-ink-secondary">
                          {driveMsg}
                        </div>
                      )}
                    </div>
                  )}
                </div>
                )}

                {(settings.syncProvider ?? 'local') === 'gdrive' && (
                  <>
                    <ToggleRow
                      title="Sincronizar páginas e progresso"
                      description="Mantém a última página lida sincronizada (Google Drive / ReadingV1)."
                      checked={settings.syncReadingProgress}
                      onChange={(v) => onUpdateSettings({ ...settings, syncReadingProgress: v })}
                    />

                    <div className="flex items-center justify-between border-t border-surface-border pt-4">
                      <div>
                        <div className="font-medium text-ink-primary">Intervalo automático</div>
                        <div className="text-[11px] text-ink-muted">
                          Frequência de checagem em segundo plano
                        </div>
                      </div>
                      <select
                        value={settings.syncIntervalMinutes}
                        onChange={(e) =>
                          onUpdateSettings({
                            ...settings,
                            syncIntervalMinutes: Number(e.target.value),
                          })
                        }
                        className="rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 text-ink-primary outline-none"
                      >
                        <option value={5}>5 minutos</option>
                        <option value={15}>15 minutos</option>
                        <option value={30}>30 minutos</option>
                        <option value={60}>1 hora</option>
                      </select>
                    </div>
                  </>
                )}
              </>
            )}

            {tab === 'indexing' && (
              <>
                <div className="rounded-xl border border-surface-border bg-surface-bg/70 p-3.5">
                  <div className="flex items-start justify-between gap-3">
                    <div>
                      <div className="font-semibold text-ink-primary">Arquivos duplicados</div>
                      <div className="mt-0.5 text-[11px] text-ink-muted">
                        Compara o hash exato <code>SHA-256</code> dos arquivos públicos e mantém a
                        cópia mais limpa de cada grupo.
                      </div>
                    </div>
                    <button
                      onClick={() => void handleScanDuplicates()}
                      disabled={dupBusy}
                      className="shrink-0 rounded-lg border border-surface-border bg-surface-card px-2.5 py-1.5 text-[11px] font-medium text-ink-primary transition hover:bg-surface-hover disabled:opacity-50"
                    >
                      {dupBusy ? 'Verificando...' : 'Buscar duplicados'}
                    </button>
                  </div>

                  {dupMsg && (
                    <div className="mt-2.5 rounded-lg bg-surface-panel px-2.5 py-1.5 text-[11px] text-ink-secondary">
                      {dupMsg}
                    </div>
                  )}

                  {dupGroups && dupGroups.length > 0 && (
                    <div className="mt-3 space-y-2.5">
                      <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-ink-secondary">
                        <span>
                          <strong>{dupGroups.length}</strong> grupo(s) ·{' '}
                          <strong>{dupExtraCount}</strong> cópia(s) extra(s) ·{' '}
                          <strong>{formatBytesMb(dupFreedBytes)}</strong>
                        </span>
                        <div className="flex items-center gap-1.5">
                          <button
                            onClick={() => void handleRemoveDuplicates(false)}
                            disabled={dupBusy}
                            className="flex items-center gap-1 rounded-lg bg-accent px-2.5 py-1 font-medium text-accent-ink transition hover:opacity-90 disabled:opacity-50"
                          >
                            <Trash2 className="h-3 w-3" />
                            Mover para Lixeira ({dupExtraCount})
                          </button>
                          <button
                            onClick={() => void handleRemoveDuplicates(true)}
                            disabled={dupBusy}
                            className="rounded-lg border border-warn/40 bg-warn-soft px-2 py-1 font-medium text-warn transition hover:opacity-90 disabled:opacity-50"
                            title="Excluir cópias duplicadas definitivamente"
                          >
                            Excluir
                          </button>
                        </div>
                      </div>

                      <div className="max-h-40 space-y-1.5 overflow-y-auto pr-1">
                        {dupGroups.slice(0, 40).map((g) => (
                          <div
                            key={g.sha256}
                            className="rounded-lg border border-surface-border bg-surface-card p-2 text-[11px]"
                          >
                            <div className="flex items-center justify-between gap-2">
                              <span className="truncate font-medium text-ink-primary">
                                {g.keep.filename}
                              </span>
                              <span className="shrink-0 rounded bg-accent-soft px-1.5 py-0.5 text-[10px] font-medium text-accent">
                                Manter · {formatBytesMb(g.size_bytes)}
                              </span>
                            </div>
                            <div className="mt-1 space-y-0.5 pl-2 text-ink-muted">
                              {g.duplicates.map((d) => (
                                <div key={d.id} className="truncate">
                                  − {d.filename}
                                </div>
                              ))}
                            </div>
                          </div>
                        ))}
                        {dupGroups.length > 40 && (
                          <div className="py-1 text-center text-[10px] text-ink-muted">
                            + {dupGroups.length - 40} grupo(s) adicional(is) serão processados
                            juntos
                          </div>
                        )}
                      </div>
                    </div>
                  )}
                </div>

                <div>
                  <div className="mb-2 text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
                    Formatos indexados no FTS5 (Zona Pública)
                  </div>
                  <div className="flex flex-wrap gap-2">
                    {ALL_FORMATS.map((fmt) => {
                      const active = settings.indexedFormats.includes(fmt);
                      return (
                        <button
                          key={fmt}
                          onClick={() => toggleFormat(fmt)}
                          className={`rounded-lg border px-3 py-1.5 font-medium transition ${
                            active
                              ? 'border-accent bg-accent-soft text-accent'
                              : 'border-surface-border bg-surface-bg text-ink-muted hover:text-ink-primary'
                          }`}
                        >
                          {fmt}
                        </button>
                      );
                    })}
                  </div>
                </div>

                <div className="flex items-center justify-between border-t border-surface-border pt-4">
                  <div>
                    <div className="font-medium text-ink-primary">Limite de texto por arquivo</div>
                    <div className="text-[11px] text-ink-muted">
                      Protege o tamanho do banco local (<code>library.db</code>)
                    </div>
                  </div>
                  <select
                    value={settings.maxIndexMb}
                    onChange={(e) =>
                      onUpdateSettings({ ...settings, maxIndexMb: Number(e.target.value) })
                    }
                    className="rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 text-ink-primary outline-none"
                  >
                    <option value={2}>2 MB (padrão)</option>
                    <option value={4}>4 MB</option>
                    <option value={8}>8 MB</option>
                    <option value={16}>16 MB (máx.)</option>
                  </select>
                </div>

                <ToggleRow
                  title="OCR para PDFs escaneados"
                  badge="Em breve"
                  description="Tesseract OCR opcional para PDFs de imagem — em desenvolvimento."
                  checked={false}
                  disabled
                  onChange={() => {}}
                />
              </>
            )}

            {tab === 'vault' && (
              <>
                <div className="flex items-center justify-between rounded-xl border border-vault/30 bg-vault-soft/50 p-4">
                  <div className="flex items-center gap-3">
                    <Lock className="h-5 w-5 text-vault" />
                    <div>
                      <div className="font-semibold text-ink-primary">
                        Cofre {vaultUnlocked ? 'destrancado' : 'trancado'}
                      </div>
                      <div className="text-[11px] text-ink-secondary">
                        Argon2id (64 MiB · t=3 · p=1) + XChaCha20-Poly1305 STREAM + Padmé
                      </div>
                    </div>
                  </div>
                  <button
                    onClick={() => {
                      onClose();
                      if (!hasVaultHeader) {
                        onOpenVaultSetup();
                      } else {
                        onToggleVault();
                      }
                    }}
                    className="rounded-lg bg-vault px-3 py-1.5 font-medium text-white hover:opacity-90"
                  >
                    {!hasVaultHeader ? 'Criar Cofre' : vaultUnlocked ? 'Trancar' : 'Destrancar'}
                  </button>
                </div>

                <div className="space-y-2 text-[11px] leading-relaxed text-ink-secondary">
                  <p>
                    • Nenhum nome, caminho, hash ou conteúdo do Cofre é gravado em{' '}
                    <code>library.db</code> nem indexado no FTS5 público.
                  </p>
                  <p>
                    • A <strong>Auto-organização</strong> nunca lê ou move arquivos do Cofre.
                  </p>
                  <p>
                    • Sem a senha-mestra ou a <strong>Recovery Key</strong> (11×5 Crockford Base32),
                    não há como recuperar os dados cifrados.
                  </p>
                </div>
              </>
            )}

            {tab === 'about' && (
              <div className="space-y-4 text-ink-secondary">
                <div className="flex items-center gap-3.5 rounded-xl border border-surface-border bg-surface-bg p-4">
                  <img
                    src={cerneIcon}
                    alt="Cerne"
                    className="h-12 w-12 shrink-0 rounded-xl object-cover shadow-sm"
                  />
                  <div className="min-w-0">
                    <div className="text-base font-semibold text-ink-primary">Cerne</div>
                    <div className="text-xs text-ink-muted">
                      Biblioteca pessoal offline-first
                    </div>
                  </div>
                </div>

                <div className="grid grid-cols-2 gap-2 text-[11px]">
                  <div className="rounded-lg border border-surface-border bg-surface-bg px-3 py-2">
                    <div className="text-ink-muted">Versão</div>
                    <div className="mt-0.5 font-semibold text-ink-primary">{APP_VERSION}</div>
                  </div>
                  <div className="rounded-lg border border-surface-border bg-surface-bg px-3 py-2">
                    <div className="text-ink-muted">Plataformas</div>
                    <div className="mt-0.5 font-semibold text-ink-primary">Linux &amp; Android</div>
                  </div>
                  <div className="col-span-2 rounded-lg border border-surface-border bg-surface-bg px-3 py-2">
                    <div className="text-ink-muted">Licença</div>
                    <div className="mt-0.5 font-semibold text-ink-primary">AGPL-3.0-or-later</div>
                  </div>
                </div>

                <p className="text-xs leading-relaxed text-ink-secondary">
                  Núcleo nativo em Rust com SQLite WAL + FTS5 e Cofre E2EE
                  (Argon2id + XChaCha20-Poly1305), shell Tauri v2 e interface
                  React + TypeScript + Tailwind.
                </p>

                <div className="space-y-1.5 rounded-xl border border-surface-border bg-surface-bg p-3.5 text-[11px]">
                  <div className="font-semibold text-ink-primary">Créditos</div>
                  <div className="flex items-center justify-between gap-2 text-ink-secondary">
                    <span>Autoria e desenvolvimento</span>
                    <span className="font-medium text-ink-primary">Jhosef Beirigo</span>
                  </div>
                  <div className="flex items-center justify-between gap-2 text-ink-secondary">
                    <span>Coautoria</span>
                    <span className="font-medium text-ink-primary">Gemini</span>
                  </div>
                  <div className="flex items-center justify-between gap-2 text-ink-secondary">
                    <span>Ícone e tema Lis</span>
                    <span className="font-medium text-ink-primary">Elisama</span>
                  </div>
                </div>

                <div className="space-y-2 rounded-xl border border-surface-border bg-surface-bg p-3.5">
                  <div className="flex items-center justify-between gap-3">
                    <div className="min-w-0">
                      <div className="text-xs font-medium text-ink-primary">Atualizações</div>
                      <div className="text-[11px] text-ink-muted">
                        Consulta as releases oficiais no GitHub
                      </div>
                    </div>
                    <button
                      type="button"
                      onClick={() => void handleCheckUpdates()}
                      disabled={updateBusy}
                      className="flex shrink-0 items-center gap-1.5 rounded-lg border border-surface-border bg-surface-card px-2.5 py-1.5 text-[11px] font-medium text-ink-primary transition hover:bg-surface-hover disabled:opacity-50"
                    >
                      <RefreshCw className={`h-3.5 w-3.5 ${updateBusy ? 'animate-spin' : ''}`} />
                      {updateBusy ? 'Verificando...' : 'Verificar atualizações'}
                    </button>
                  </div>
                  {updateInfo && (
                    <div
                      className={`rounded-lg px-2.5 py-1.5 text-[11px] ${
                        updateInfo.status === 'available'
                          ? 'bg-accent-soft text-accent'
                          : updateInfo.status === 'error'
                            ? 'bg-warn-soft text-warn'
                            : 'bg-surface-panel text-ink-secondary'
                      }`}
                    >
                      <div>{updateInfo.message}</div>
                      {updateInfo.url && (
                        <a
                          href={updateInfo.url}
                          target="_blank"
                          rel="noreferrer"
                          className="mt-1 inline-block font-semibold underline"
                        >
                          Baixar release no GitHub →
                        </a>
                      )}
                    </div>
                  )}
                </div>
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}

function ToggleRow({
  title,
  badge,
  description,
  checked,
  disabled = false,
  onChange,
}: {
  title: string;
  badge?: string;
  description: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (value: boolean) => void;
}) {
  return (
    <div
      className={`flex items-center justify-between gap-4 border-t border-surface-border pt-4 ${
        disabled ? 'opacity-60' : ''
      }`}
    >
      <div>
        <div className="flex items-center gap-1.5 font-medium text-ink-primary">
          <span>{title}</span>
          {badge && (
            <span className="rounded bg-surface-panel px-1.5 py-0.5 text-[10px] font-semibold text-ink-muted">
              {badge}
            </span>
          )}
        </div>
        <div className="text-[11px] text-ink-muted">{description}</div>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        aria-label={title}
        disabled={disabled}
        onClick={() => !disabled && onChange(!checked)}
        className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent ${
          checked ? 'bg-accent' : 'bg-surface-border'
        } ${disabled ? 'cursor-not-allowed' : 'cursor-pointer'}`}
      >
        <span
          className={`inline-block h-4 w-4 transform rounded-full bg-white shadow transition-transform ${
            checked ? 'translate-x-6' : 'translate-x-1'
          }`}
        />
      </button>
    </div>
  );
}
