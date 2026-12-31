import { KeyRound, Lock, ShieldAlert, X } from 'lucide-react';
import { useState, type FormEvent } from 'react';
import { isValidRecoveryKeyFormat, normalizeRecoveryKey } from '../lib/cerneApi';
import { invokeCommand, isTauriRuntime } from '../lib/tauriBridge';
import { confirmAction } from './ConfirmDialog';

interface VaultUnlockModalProps {
  open: boolean;
  hasVaultHeader: boolean;
  onClose: () => void;
  onUnlock: () => void;
  onOpenSetup: () => void;
}

export function VaultUnlockModal({
  open,
  hasVaultHeader,
  onClose,
  onUnlock,
  onOpenSetup,
}: VaultUnlockModalProps) {
  const [tab, setTab] = useState<'password' | 'recovery'>('password');
  const [password, setPassword] = useState('');
  const [recoveryKey, setRecoveryKey] = useState('');
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const resetAndClose = () => {
    setPassword('');
    setRecoveryKey('');
    setError(null);
    setLoading(false);
    onClose();
  };

  if (!open) return null;

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    if (tab === 'password') {
      if ([...password].length === 0 || new Blob([password]).size > 1024) {
        setError('Informe uma senha-mestra válida (até 1024 bytes).');
        return;
      }
    } else if (!isValidRecoveryKeyFormat(recoveryKey)) {
      setError('A Recovery Key deve conter 55 caracteres em Crockford Base32 (11 grupos de 5).');
      return;
    }

    if (isTauriRuntime()) {
      setLoading(true);
      try {
        if (tab === 'password') {
          await invokeCommand<void>('vault_unlock_password', { password });
        } else {
          await invokeCommand<void>('vault_unlock_recovery', { recoveryKey });
        }
      } catch (err) {
        const msg = typeof err === 'string' ? err : 'Falha ao destrancar o Cofre.';
        if (tab === 'password' && msg.startsWith('ARGON2_CONFIRMATION_REQUIRED:')) {
          const confirmed = await confirmAction({
            title: 'Parâmetros Argon2id altos',
            message:
              'Este Cofre usa parâmetros Argon2id altos (mais uso de memória/CPU). Deseja continuar com o desbloqueio?',
            confirmLabel: 'Continuar',
          });
          if (confirmed) {
            try {
              await invokeCommand<void>('vault_unlock_password', {
                password,
                confirmExpensive: true,
              });
            } catch (err2) {
              setError(typeof err2 === 'string' ? err2 : 'Falha ao destrancar o Cofre.');
              setLoading(false);
              return;
            }
          } else {
            setError('Desbloqueio cancelado.');
            setLoading(false);
            return;
          }
        } else {
          setError(msg);
          setLoading(false);
          return;
        }
      }
      setLoading(false);
    }

    setPassword('');
    setRecoveryKey('');
    onUnlock();
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Destrancar Cofre E2EE"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 p-4"
    >
      <div className="w-full max-w-md rounded-2xl border border-surface-border bg-surface-card p-6 shadow-2xl">
        <div className="flex items-start justify-between gap-4">
          <div className="flex items-center gap-2.5">
            <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-vault-soft text-vault">
              <Lock className="h-4 w-4" />
            </div>
            <div>
              <h2 className="text-base font-semibold text-ink-primary">Destrancar Cofre E2EE</h2>
              <p className="text-xs text-ink-muted">Argon2id + XChaCha20-Poly1305</p>
            </div>
          </div>
          <button
            onClick={resetAndClose}
            className="rounded-md p-1 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
            aria-label="Fechar"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="mt-5 flex rounded-lg bg-surface-panel p-1 text-xs font-medium">
          <button
            type="button"
            onClick={() => {
              setTab('password');
              setError(null);
            }}
            className={`flex-1 rounded-md py-1.5 transition ${
              tab === 'password'
                ? 'bg-surface-card text-ink-primary shadow-sm'
                : 'text-ink-muted hover:text-ink-primary'
            }`}
          >
            Senha-mestra
          </button>
          <button
            type="button"
            onClick={() => {
              setTab('recovery');
              setError(null);
            }}
            className={`flex flex-1 items-center justify-center gap-1.5 rounded-md py-1.5 transition ${
              tab === 'recovery'
                ? 'bg-surface-card text-ink-primary shadow-sm'
                : 'text-ink-muted hover:text-ink-primary'
            }`}
          >
            <KeyRound className="h-3.5 w-3.5" />
            Recovery Key
          </button>
        </div>

        <form onSubmit={handleSubmit} className="mt-4 space-y-4">
          {tab === 'password' ? (
            <div>
              <label className="mb-1.5 block text-xs font-medium text-ink-secondary">
                Senha-mestra
              </label>
              <input
                type="password"
                autoFocus
                autoComplete="off"
                spellCheck={false}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                placeholder="Digite sua senha-mestra"
                className="w-full rounded-lg border border-surface-border bg-surface-bg px-3 py-2 text-sm text-ink-primary outline-none transition focus:border-vault"
              />
            </div>
          ) : (
            <div>
              <label className="mb-1.5 block text-xs font-medium text-ink-secondary">
                Recovery Key (11 grupos de 5)
              </label>
              <textarea
                rows={2}
                autoFocus
                autoComplete="off"
                spellCheck={false}
                value={recoveryKey}
                onChange={(e) => setRecoveryKey(normalizeRecoveryKey(e.target.value))}
                placeholder="XXXXX-XXXXX-XXXXX-..."
                className="w-full resize-none rounded-lg border border-surface-border bg-surface-bg px-3 py-2 font-mono text-xs text-ink-primary outline-none transition focus:border-vault"
              />
            </div>
          )}

          {error && (
            <div className="rounded-lg bg-warn-soft px-3 py-2 text-xs text-warn">{error}</div>
          )}

          <div className="flex items-start gap-2 rounded-lg bg-vault-soft/60 p-3 text-[11px] leading-relaxed text-ink-secondary">
            <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0 text-vault" />
            <span>
              Sem a senha-mestra ou a Recovery Key, ninguém consegue decifrar os arquivos do Cofre.
              Nenhum texto do Cofre entra no índice FTS5 público.
            </span>
          </div>

          <div className="flex items-center justify-between gap-2 pt-1">
            {!hasVaultHeader ? (
              <button
                type="button"
                onClick={() => {
                  resetAndClose();
                  onOpenSetup();
                }}
                className="text-xs font-medium text-vault underline-offset-2 hover:underline"
              >
                Criar Cofre pela 1ª vez
              </button>
            ) : (
              <span />
            )}
            <div className="flex gap-2">
              <button
                type="button"
                onClick={resetAndClose}
                className="rounded-lg border border-surface-border px-3.5 py-2 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover"
              >
                Cancelar
              </button>
              <button
                type="submit"
                disabled={loading}
                className="rounded-lg bg-vault px-4 py-2 text-xs font-semibold text-white transition hover:opacity-90 disabled:opacity-50"
              >
                {loading ? 'Destrancando...' : 'Destrancar'}
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  );
}
