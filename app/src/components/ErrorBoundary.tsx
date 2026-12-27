import { Component, type ErrorInfo, type ReactNode } from 'react';

interface State {
  hasError: boolean;
}

export class ErrorBoundary extends Component<{ children: ReactNode }, State> {
  state: State = { hasError: false };

  static getDerivedStateFromError(): State {
    return { hasError: true };
  }

  componentDidCatch(_error: Error, _info: ErrorInfo) {
    // Erro tratado de forma segura sem expor stack ou metadados sensíveis na UI.
  }

  render() {
    if (this.state.hasError) {
      return (
        <div className="flex h-screen w-screen flex-col items-center justify-center bg-surface-bg p-6 text-center text-ink-primary">
          <h1 className="text-base font-semibold">Algo inesperado aconteceu</h1>
          <p className="mt-2 max-w-sm text-xs text-ink-muted">
            Os dados locais permanecem protegidos. Recarregue a interface para continuar.
          </p>
          <button
            onClick={() => window.location.reload()}
            className="mt-4 rounded-lg bg-accent px-4 py-2 text-xs font-semibold text-accent-ink"
          >
            Recarregar
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}
