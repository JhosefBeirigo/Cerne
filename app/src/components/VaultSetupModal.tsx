import { Check, Copy, KeyRound, ShieldAlert, ShieldCheck, X } from 'lucide-react';
import { useEffect, useRef, useState, type FormEvent } from 'react';
import { invokeCommand, isTauriRuntime } from '../lib/tauriBridge';

const CROCKFORD = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';

function generatePreviewRecoveryKey(): string {
  const bytes = new Uint8Array(55);
  crypto.getRandomValues(bytes);
  let raw = '';
  for (let i = 0; i < 55; i++) {
    raw += CROCKFORD[bytes[i] % 32];
  }
  return raw.match(/.{1,5}/g)?.join('-') ?? raw;
}

interface VaultSetupModalProps {
  open: boolean;
  onClose: () => void;
  onComplete: () => void;
}

export function VaultSetupModal({ open, onClose, onComplete }: VaultSetupModalProps) {
  const [step, setStep] = useState<'password' | 'recovery'>('password');
  const [password, setPassword] = useState('');
  const [confirm, setConfirm] = useState('');
  const [recoveryKey, setRecoveryKey] = useState('');
  const [copied, setCopied] = useState(false);
  const [confirmedSaved, setConfirmedSaved] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const clipTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (clipTimerRef.current !== null) {
        window.clearTimeout(clipTimerRef.current);
      }
    };
  }, []);

  if (!open) return null;

  const resetAndClose = () => {
    setStep('password');
    setPassword('');
    setConfirm('');
    setRecoveryKey('');
    setCopied(false);
    setConfirmedSaved(false);
    setError(null);
    onClose();
  };

  const handleCreate = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    if ([...password].length < 10) {
      setError('A senha-mestra deve ter pelo menos 10 caracteres.');
      return;
    }
    if (new TextEncoder().encode(password).length > 1024) {
      setError('A senha-mestra excede o limite de 1024 bytes.');
      return;
    }
    if (password !== confirm) {
      setError('As senhas não coincidem.');
      return;
    }
    setLoading(true);
    try {
      const rk = isTauriRuntime()
        ? await invokeCommand<string>('vault_setup', { password })
        : generatePreviewRecoveryKey();
      setRecoveryKey(rk);
      setPassword('');
      setConfirm('');
      setStep('recovery');
    } catch (err) {
      setError(typeof err === 'string' ? err : 'Não foi possível criar o Cofre.');
    } finally {
      setLoading(false);
    }
  };

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(recoveryKey);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 2000);
      if (clipTimerRef.current !== null) {
        window.clearTimeout(clipTimerRef.current);
      }
      // Política de segurança: limpa o clipboard após 30 s.
      clipTimerRef.current = window.setTimeout(() => {
        void navigator.clipboard.writeText('').catch(() => {});
        clipTimerRef.current = null;
      }, 30_000);
    } catch {
      // ignore
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-sm">
      <div className="w-full max-w-md rounded-2xl border border-surface-border bg-surface-card p-6 shadow-2xl">
        <div className="flex items-start justify-between gap-4">
          <div className="flex items-center gap-2.5">
            <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-vault-soft text-vault">
              {step === 'password' ? (
                <ShieldCheck className="h-4 w-4" />
              ) : (
                <KeyRound className="h-4 w-4" />
              )}
            </div>
            <div>
              <h2 className="text-base font-semibold text-ink-primary">
                {step === 'password' ? 'Criar Cofre E2EE' : 'Guarde sua Recovery Key'}
              </h2>
              <p className="text-xs text-ink-muted">
                {step === 'password'
                  ? 'Criptografia local Argon2id + XChaCha20-Poly1305'
                  : 'Exibida apenas uma vez (11 grupos de 5)'}
              </p>
            </div>
          </div>
          {step === 'password' && (
            <button
              onClick={resetAndClose}
              className="rounded-md p-1 text-ink-muted hover:bg-surface-hover hover:text-ink-primary"
              aria-label="Fechar"
            >
              <X className="h-4 w-4" />
            </button>
          )}
        </div>

        {step === 'password' ? (
          <form onSubmit={handleCreate} className="mt-5 space-y-3.5">
            <div>
              <label className="mb-1 block text-xs font-medium text-ink-secondary">
                Senha-mestra (mín. 10 caracteres)
              </label>
              <input
                type="password"
                autoFocus
                required
                autoComplete="new-password"
                spellCheck={false}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                placeholder="Escolha uma frase-senha forte"
                className="w-full rounded-lg border border-surface-border bg-surface-bg px-3 py-2 text-sm text-ink-primary outline-none focus:border-vault"
              />
            </div>
            <div>
              <label className="mb-1 block text-xs font-medium text-ink-secondary">
                Confirmar senha-mestra
              </label>
              <input
                type="password"
                required
                autoComplete="new-password"
                spellCheck={false}
                value={confirm}
                onChange={(e) => setConfirm(e.target.value)}
                placeholder="Repita a senha-mestra"
                className="w-full rounded-lg border border-surface-border bg-surface-bg px-3 py-2 text-sm text-ink-primary outline-none focus:border-vault"
              />
            </div>

            {error && (
              <div className="rounded-lg bg-warn-soft px-3 py-2 text-xs text-warn">{error}</div>
            )}

            <div className="flex items-start gap-2 rounded-lg bg-vault-soft/60 p-3 text-[11px] leading-relaxed text-ink-secondary">
              <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0 text-vault" />
              <span>
                O Cerne não possui servidor central. Se você perder a senha-mestra e a Recovery Key,
                os arquivos do Cofre serão irrecuperáveis.
              </span>
            </div>

            <div className="flex justify-end gap-2 pt-1">
              <button
                type="button"
                onClick={resetAndClose}
                className="rounded-lg border border-surface-border px-3.5 py-2 text-xs font-medium text-ink-secondary hover:bg-surface-hover"
              >
                Cancelar
              </button>
              <button
                type="submit"
                disabled={loading}
                className="rounded-lg bg-vault px-4 py-2 text-xs font-semibold text-white transition hover:opacity-90 disabled:opacity-50"
              >
                {loading ? 'Criando...' : 'Criar Cofre'}
              </button>
            </div>
          </form>
        ) : (
          <div className="mt-5 space-y-4">
            <div className="rounded-xl border border-vault/30 bg-surface-bg p-3.5">
              <div className="break-all font-mono text-xs leading-relaxed tracking-wider text-ink-primary select-all">
                {recoveryKey}
              </div>
              <button
                type="button"
                onClick={handleCopy}
                className="mt-3 flex items-center gap-1.5 rounded-lg border border-surface-border bg-surface-card px-2.5 py-1 text-xs font-medium text-ink-secondary transition hover:bg-surface-hover hover:text-ink-primary"
              >
                {copied ? <Check className="h-3.5 w-3.5 text-accent" /> : <Copy className="h-3.5 w-3.5" />}
                {copied ? 'Copiada' : 'Copiar Recovery Key'}
              </button>
            </div>

            <label className="flex cursor-pointer items-start gap-2 text-xs text-ink-secondary">
              <input
                type="checkbox"
                checked={confirmedSaved}
                onChange={(e) => setConfirmedSaved(e.target.checked)}
                className="mt-0.5 h-4 w-4 accent-vault"
              />
              <span>
                Confirmo que guardei minha Recovery Key em local seguro fora deste dispositivo.
              </span>
            </label>

            <div className="flex justify-end">
              <button
                type="button"
                disabled={!confirmedSaved}
                onClick={() => {
                  setRecoveryKey('');
                  setConfirmedSaved(false);
                  setStep('password');
                  onComplete();
                }}
                className="rounded-lg bg-vault px-4 py-2 text-xs font-semibold text-white transition hover:opacity-90 disabled:opacity-40"
              >
                Concluir e abrir Cofre
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
