/** Assistente de configuração inicial (exibido na primeira vez que o usuário abre o Cerne). */

import {
  Check,
  ChevronDown,
  Cloud,
  Database,
  Folder,
  FolderOpen,
  HardDrive,
  RefreshCw,
  Sparkles,
} from 'lucide-react';
import { useEffect, useState } from 'react';
import { THEMES, type ThemeId } from '../lib/cerneApi';
import { READER_FONTS, getReaderFontCss, normalizeReaderFontId } from '../lib/readerFonts';
import {
  STACK_PRESET_OPTIONS,
  getStackGroups,
  type StackPresetId,
} from '../lib/sidebarStacks';
import { invokeCommand, isTauriRuntime } from '../lib/tauriBridge';
import type { SyncProviderId } from './SettingsModal';

interface OnboardingModalProps {
  open: boolean;
  theme: ThemeId;
  uiFontFamily: string;
  uiFontSize: number;
  stacksPreset: StackPresetId;
  syncProvider: SyncProviderId;
  onChangeTheme: (theme: ThemeId) => void;
  onChangeTypography: (fontId: string, fontSize: number) => void;
  onChangeStacksPreset: (preset: StackPresetId) => void;
  onChangeSyncProvider: (provider: SyncProviderId) => void;
  onComplete: () => void;
}

const SYNC_OPTIONS: {
  id: SyncProviderId;
  title: string;
  badge?: string;
  description: string;
  icon: typeof Cloud;
}[] = [
  {
    id: 'webdav',
    title: 'WebDAV (Koofr / InfiniCLOUD / Nextcloud)',
    badge: 'Mais fácil',
    description: '10–20 GB grátis. URL + Usuário + Senha de app, sem OAuth.',
    icon: Cloud,
  },
  {
    id: 'syncthing',
    title: 'Syncthing (P2P sem nuvem)',
    badge: 'Linux & Android',
    description: 'Sincroniza Linux e Android direto via Wi-Fi ou internet, sem conta na nuvem.',
    icon: RefreshCw,
  },
  {
    id: 's3',
    title: 'S3-compatível (Cloudflare R2 / Backblaze B2)',
    badge: '10 GB grátis',
    description: 'Endpoint + Bucket + Access Key, sem navegador (AWS SigV4 nativo).',
    icon: Database,
  },
  {
    id: 'gdrive',
    title: 'Google Drive (BYOC)',
    badge: 'Linux & Android',
    description: 'Usa o escopo restrito drive.file na sua própria conta Google.',
    icon: Cloud,
  },
  {
    id: 'local',
    title: 'Apenas neste dispositivo',
    description: '100% offline. Você pode ativar a sincronização quando quiser.',
    icon: HardDrive,
  },
];

export function OnboardingModal({
  open,
  theme,
  uiFontFamily,
  uiFontSize,
  stacksPreset,
  syncProvider,
  onChangeTheme,
  onChangeTypography,
  onChangeStacksPreset,
  onChangeSyncProvider,
  onComplete,
}: OnboardingModalProps) {
  const [step, setStep] = useState<0 | 1 | 2>(0);
  const [syncthingDir, setSyncthingDir] = useState<string>('');
  const [syncthingBusy, setSyncthingBusy] = useState(false);
  const [syncthingMsg, setSyncthingMsg] = useState<string | null>(null);
  useEffect(() => {
    if (open) {
      setStep(0);
      setSyncthingMsg(null);
      if (isTauriRuntime()) {
        void invokeCommand<{
          saved_dir?: string | null;
          display_dir?: string | null;
          detected_dir?: string | null;
        } | null>('syncthing_get_bundle_info')
          .then((info) => {
            const found = info?.display_dir || info?.saved_dir || info?.detected_dir;
            if (found) {
              setSyncthingDir(found);
            }
          })
          .catch(() => {});
      }
    }
  }, [open]);
  if (!open) return null;

  const handlePickSyncthingDir = async () => {
    if (!isTauriRuntime()) {
      setSyncthingMsg('Seleção de pasta disponível no aplicativo instalado (PC/Android).');
      return;
    }
    setSyncthingBusy(true);
    setSyncthingMsg(null);
    try {
      const picked = await invokeCommand<string | null>('syncthing_pick_bundle_dir');
      if (picked) {
        setSyncthingDir(picked);
        setSyncthingMsg('Pasta do Syncthing definida!');
      }
    } catch (err) {
      setSyncthingMsg(typeof err === 'string' ? err : 'Falha ao selecionar pasta.');
    } finally {
      setSyncthingBusy(false);
    }
  };

  const isAndroid =
    typeof window !== 'undefined' &&
    Boolean((window as unknown as { CerneAndroid?: unknown }).CerneAndroid);
  const currentFontId = normalizeReaderFontId(uiFontFamily);
  const currentSize = Math.min(24, Math.max(12, Number.isFinite(uiFontSize) ? uiFontSize : 16));
  const previewGroups = getStackGroups(stacksPreset);

  return (
    <div
      role="dialog"
      aria-modal="true"
      className="cerne-fade-in fixed inset-0 z-50 flex items-end justify-center bg-black/60 p-0 sm:items-center sm:p-4"
    >
      <div
        className="cerne-pop flex max-h-[92dvh] w-full max-w-2xl flex-col overflow-hidden rounded-t-2xl border border-surface-border bg-surface-card shadow-2xl sm:max-h-[90vh] sm:rounded-2xl"
        style={{ paddingBottom: 'env(safe-area-inset-bottom)' }}
      >
        {/* Header */}
        <div className="flex items-center justify-between border-b border-surface-border px-6 py-4">
          <div className="flex items-center gap-3">
            <div className="flex h-8 w-8 items-center justify-center rounded-xl bg-accent text-sm font-bold text-accent-ink">
              C
            </div>
            <div>
              <h2 className="text-sm font-semibold text-ink-primary">Bem-vindo ao Cerne</h2>
              <p className="text-[11px] text-ink-muted">
                Passo {step + 1} de 3 · Você pode alterar tudo depois em Configurações
              </p>
            </div>
          </div>
          <button
            onClick={onComplete}
            className="rounded-lg px-2.5 py-1 text-xs text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
          >
            Pular
          </button>
        </div>

        {/* Body */}
        <div className="flex-1 space-y-5 overflow-y-auto px-6 py-5">
          {step === 0 ? (
            <>
              <div>
                <div className="mb-2 text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
                  1. Escolha o tema
                </div>
                <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
                  {THEMES.map((t) => {
                    const active = theme === t.id;
                    return (
                      <button
                        key={t.id}
                        onClick={() => onChangeTheme(t.id)}
                        className={`flex items-center justify-between rounded-xl border px-3 py-2 text-left text-xs transition ${
                          active
                            ? 'border-accent bg-accent-soft font-medium text-accent'
                            : 'border-surface-border bg-surface-bg text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
                        }`}
                      >
                        <span className="flex min-w-0 items-center gap-2">
                          <span
                            className="h-3 w-3 shrink-0 rounded-full border border-black/15"
                            style={{ backgroundColor: t.swatch }}
                          />
                          <span className="truncate">{t.label}</span>
                        </span>
                        {active && <Check className="h-3 w-3 shrink-0" />}
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="grid grid-cols-1 gap-4 border-t border-surface-border pt-4 sm:grid-cols-2">
                <div>
                  <div className="mb-2 text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
                    2. Fonte da interface
                  </div>
                  <select
                    value={currentFontId}
                    onChange={(e) => onChangeTypography(e.target.value, currentSize)}
                    className="w-full rounded-lg border border-surface-border bg-surface-bg px-3 py-2 text-xs text-ink-primary outline-none"
                  >
                    {READER_FONTS.map((f) => (
                      <option key={f.id} value={f.id}>
                        {f.label} ({f.category})
                      </option>
                    ))}
                  </select>
                </div>

                <div>
                  <div className="mb-2 flex items-center justify-between text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
                    <span>3. Tamanho da interface</span>
                    <span className="tabular-nums text-accent">{currentSize}px</span>
                  </div>
                  <div className="flex items-center gap-2">
                    <button
                      onClick={() => onChangeTypography(currentFontId, currentSize - 1)}
                      className="rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 text-xs font-medium text-ink-primary hover:bg-surface-hover"
                    >
                      A-
                    </button>
                    <input
                      type="range"
                      min={12}
                      max={24}
                      step={1}
                      value={currentSize}
                      onChange={(e) => onChangeTypography(currentFontId, Number(e.target.value))}
                      className="flex-1 accent-[var(--accent)]"
                    />
                    <button
                      onClick={() => onChangeTypography(currentFontId, currentSize + 1)}
                      className="rounded-lg border border-surface-border bg-surface-bg px-2.5 py-1.5 text-xs font-medium text-ink-primary hover:bg-surface-hover"
                    >
                      A+
                    </button>
                  </div>
                </div>
              </div>

              <div
                className="rounded-xl border border-surface-border bg-surface-bg p-3.5 text-ink-secondary"
                style={{ fontFamily: getReaderFontCss(currentFontId) }}
              >
                <div className="text-[11px] font-semibold text-ink-primary">Prévia da interface</div>
                <p className="mt-1 text-xs leading-relaxed">
                  Sua biblioteca pessoal offline-first, com busca instantânea, Cofre cifrado e
                  leitura confortável.
                </p>
              </div>
            </>
          ) : step === 1 ? (
            <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
              <div className="space-y-2">
                <div className="mb-2 text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
                  Estrutura das Pilhas na barra lateral
                </div>
                {STACK_PRESET_OPTIONS.map((opt) => {
                  const active = stacksPreset === opt.id;
                  return (
                    <button
                      key={opt.id}
                      onClick={() => onChangeStacksPreset(opt.id)}
                      className={`flex w-full items-start justify-between gap-2 rounded-xl border p-3 text-left transition ${
                        active
                          ? 'border-accent bg-accent-soft/70 text-accent'
                          : 'border-surface-border bg-surface-bg text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
                      }`}
                    >
                      <div>
                        <div className="text-xs font-semibold">{opt.label}</div>
                        <div className="mt-0.5 text-[11px] leading-snug opacity-85">
                          {opt.description}
                        </div>
                      </div>
                      {active && <Check className="mt-0.5 h-3.5 w-3.5 shrink-0" />}
                    </button>
                  );
                })}
              </div>

              {/* Prévia ao vivo da barra lateral */}
              <div className="rounded-xl border border-surface-border bg-surface-panel p-3.5">
                <div className="mb-2 flex items-center gap-1.5 text-[11px] font-medium text-ink-muted">
                  <Sparkles className="h-3 w-3 text-accent" />
                  Prévia das Pilhas
                </div>
                <div className="space-y-1 text-xs text-ink-secondary">
                  {previewGroups.map((g) => (
                    <div key={g.id}>
                      <div className="flex items-center gap-1.5 font-medium text-ink-primary">
                        {g.children.length > 0 ? (
                          <ChevronDown className="h-3 w-3 text-ink-muted" />
                        ) : (
                          <span className="w-3" />
                        )}
                        <Folder className="h-3.5 w-3.5 opacity-75" />
                        <span>{g.label}</span>
                      </div>
                      {g.children.length > 0 && (
                        <div className="ml-4 mt-0.5 space-y-0.5 border-l border-surface-border/70 pl-2 text-[11px] text-ink-muted">
                          {g.children.map((c) => (
                            <div key={c.id}>{c.label}</div>
                          ))}
                        </div>
                      )}
                    </div>
                  ))}
                </div>
              </div>
            </div>
          ) : (
            <div className="space-y-3">
              <div>
                <div className="text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
                  Como deseja sincronizar sua biblioteca? (opcional)
                </div>
                <p className="mt-0.5 text-[11px] text-ink-muted">
                  Escolha a opção mais prática para você. Todos os métodos mantêm seus arquivos
                  offline-first.
                </p>
              </div>
              <div className="space-y-2">
                {SYNC_OPTIONS.map((opt) => {
                  const Icon = opt.icon;
                  const active = syncProvider === opt.id;
                  return (
                    <button
                      key={opt.id}
                      type="button"
                      onClick={() => onChangeSyncProvider(opt.id)}
                      className={`flex w-full items-start justify-between gap-3 rounded-xl border p-3 text-left transition ${
                        active
                          ? 'border-accent bg-accent-soft/70 text-accent'
                          : 'border-surface-border bg-surface-bg text-ink-secondary hover:bg-surface-hover hover:text-ink-primary'
                      }`}
                    >
                      <div className="flex min-w-0 items-start gap-2.5">
                        <Icon className="mt-0.5 h-4 w-4 shrink-0 opacity-85" />
                        <div className="min-w-0">
                          <div className="flex flex-wrap items-center gap-1.5 text-xs font-semibold text-ink-primary">
                            <span className={active ? 'text-accent' : ''}>{opt.title}</span>
                            {isAndroid &&
                            (opt.id === 'webdav' || opt.id === 's3' || opt.id === 'gdrive') ? (
                              <span className="rounded bg-surface-panel px-1.5 py-0.5 text-[9px] font-semibold text-ink-muted">
                                Somente Desktop
                              </span>
                            ) : (
                              opt.badge && (
                                <span className="rounded bg-accent-soft px-1.5 py-0.5 text-[9px] font-semibold text-accent">
                                  {opt.badge}
                                </span>
                              )
                            )}
                          </div>
                          <div className="mt-0.5 text-[11px] leading-snug opacity-85">
                            {opt.description}
                          </div>
                        </div>
                      </div>
                      {active && <Check className="mt-0.5 h-4 w-4 shrink-0" />}
                    </button>
                  );
                })}
              </div>
              {syncProvider === 'syncthing' && (
                <div className="space-y-2 rounded-xl border border-accent/40 bg-accent-soft/25 p-3.5">
                  <div className="text-xs font-semibold text-ink-primary">
                    Pasta do Syncthing
                  </div>
                  <p className="text-[11px] leading-snug text-ink-muted">
                    Escolha agora a pasta compartilhada com o Syncthing (onde ficam seus livros,
                    capas e progresso de leitura).
                  </p>
                  <div className="flex flex-col gap-2 sm:flex-row sm:items-center">
                    <div className="min-w-0 flex-1 truncate rounded-lg border border-surface-border bg-surface-bg px-3 py-2 font-mono text-[11px] text-ink-secondary">
                      {syncthingDir || 'Nenhuma pasta selecionada'}
                    </div>
                    <button
                      type="button"
                      onClick={() => void handlePickSyncthingDir()}
                      disabled={syncthingBusy}
                      className="flex shrink-0 items-center justify-center gap-1.5 rounded-lg bg-accent px-3 py-2 text-xs font-medium text-accent-ink transition hover:opacity-90 disabled:opacity-50"
                    >
                      <FolderOpen className="h-3.5 w-3.5" />
                      {syncthingBusy ? 'Abrindo…' : syncthingDir ? 'Trocar pasta' : 'Escolher pasta'}
                    </button>
                  </div>
                  {syncthingMsg && (
                    <div className="text-[11px] font-medium text-accent">{syncthingMsg}</div>
                  )}
                </div>
              )}
              {syncProvider !== 'local' && (
                <p className="text-[10px] text-ink-muted">
                  {isAndroid &&
                  (syncProvider === 'webdav' ||
                    syncProvider === 's3' ||
                    syncProvider === 'gdrive') ? (
                    <>
                      No Android, recomendamos <strong>Syncthing</strong> (WebDAV, S3 e Google
                      Drive BYOC estão disponíveis no app Linux por enquanto).
                    </>
                  ) : syncProvider === 'syncthing' ? (
                    <>
                      No <strong>PC</strong>, exporte a biblioteca (livros + capas + nomes sanitizados +
                      progresso) em <strong>Configurações → Sincronização → Syncthing</strong>. No{' '}
                      <strong>Android</strong>, basta selecionar essa mesma pasta e tocar em{' '}
                      <strong>Importar do Syncthing</strong>.
                    </>
                  ) : (
                    <>
                      Depois de concluir, conecte o provedor escolhido em{' '}
                      <strong>Configurações → Sincronização</strong>.
                    </>
                  )}
                </p>
              )}
            </div>
          )}
        </div>

        {/* Footer */}
        <div className="flex items-center justify-between border-t border-surface-border bg-surface-panel/60 px-6 py-3.5">
          <button
            onClick={() => (step > 0 ? setStep((s) => (s - 1) as 0 | 1 | 2) : onComplete())}
            className="rounded-lg border border-surface-border bg-surface-card px-3 py-1.5 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
          >
            {step > 0 ? 'Voltar' : 'Configurar depois'}
          </button>

          {step < 2 ? (
            <button
              onClick={() => setStep((s) => (s + 1) as 0 | 1 | 2)}
              className="rounded-lg bg-accent px-4 py-1.5 text-xs font-medium text-accent-ink transition hover:opacity-90"
            >
              Próximo
            </button>
          ) : (
            <button
              onClick={onComplete}
              className="rounded-lg bg-accent px-4 py-1.5 text-xs font-medium text-accent-ink transition hover:opacity-90"
            >
              Começar a usar
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
