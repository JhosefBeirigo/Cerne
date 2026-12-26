import { KeyRound, Lock, ShieldAlert, X } from 'lucide-react';
import { useState, type FormEvent } from 'react';
import { isValidRecoveryKeyFormat, normalizeRecoveryKey } from '../lib/cerneApi';

interface VaultUnlockModalProps {
  open: boolean;
  onClose: () => void;
  onUnlock: () => void;
}

export function VaultUnlockModal({ open, onClose, onUnlock }: VaultUnlockModalProps) {
  const [tab, setTab] = useState<'password' | 'recovery'>('password');
  const [password, setPassword] = useState('');
  const [recoveryKey, setRecoveryKey] = useState('');
  const [error, setError] = useState<string | null>(null);

  if (!open) return null;

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    if (tab === 'password') {
      if (password.trim().length < 4) {
        setError('Informe a senha-mestra para desbloquear (protótipo: mín. 4 caracteres).');
        return;
      }
    } else if (!isValidRecoveryKeyFormat(recoveryKey)) {
      setError('A Recovery Key deve conter 55 caracteres em Crockford Base32 (11 grupos de 5).');
      return;
    }
    setPassword('');
    setRecoveryKey('');
    onUnlock();
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-sm">
      <div className="w-full max-w-md rounded-2xl border border-surface-border bg-surface-card p-6 shadow-2xl">
        <div className="flex items-start justify-between gap-4">
          <div className="flex items-center gap-2.5">
            <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-vault-soft text-vault">
              <Lock className="h-4.5 w-4.5" />
            </div>
            <div>
              <h2 className="text-base font-semibold text-ink-primary">Destrancar Cofre E2EE</h2>
              <p className="text-xs text-ink-muted">Argon2id + XChaCha20-Poly1305</p>
            </div>
          </div>
          <button
            onClick={onClose}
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

          <div className="flex justify-end gap-2 pt-1">
            <button
              type="button"
              onClick={onClose}
              className="rounded-lg border border-surface-border px-3.5 py-2 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover"
            >
              Cancelar
            </button>
            <button
              type="submit"
              className="rounded-lg bg-vault px-4 py-2 text-xs font-semibold text-white transition hover:opacity-90"
            >
              Destrancar
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
