/** Modal de Ajuda com documentação rápida, tabela completa de atalhos e guia passo a passo do Google Drive (BYOC). */

import { BookOpen, Cloud, Keyboard, X } from 'lucide-react';
import { useEffect, useState } from 'react';

type HelpTab = 'docs' | 'shortcuts' | 'gdrive';

interface HelpModalProps {
  open: boolean;
  onClose: () => void;
}

const APP_SHORTCUTS: [string, string][] = [
  ['Ctrl + K', 'Abrir paleta de comandos e busca rápida'],
  ['F1', 'Abrir esta janela de Ajuda'],
  ['Esc', 'Fechar painel / modal / leitor atual'],
];

const READER_SHORTCUTS: [string, string][] = [
  ['Ctrl + Scroll', 'Aumentar / diminuir zoom (PDF: largura/DPI; EPUB: fonte)'],
  ['Ctrl + + / - / 0', 'Zoom + / - / restaurar padrão'],
  ['Ctrl + 1', 'Ajustar página inteira (Fit Page)'],
  ['Ctrl + 2', 'Ajustar à largura da janela (Fit Width)'],
  ['Ctrl + 3', 'Largura confortável de leitura (720px)'],
  ['← / →', 'Página ou capítulo anterior / próximo'],
  ['Espaço / Shift + Espaço', 'Rolar uma tela (ou avançar/voltar página)'],
  ['j / k', 'Rolar suavemente para baixo / cima'],
  ['Home / End', 'Ir para o início / fim do documento'],
  ['g / Ctrl + G', 'Ir diretamente para página ou capítulo'],
  ['r', 'Alternar modo Rolagem / Páginas'],
  ['f', 'Modo foco (ocultar / mostrar barras)'],
  ['b', 'Marcar / desmarcar página ou capítulo atual'],
  ['?', 'Abrir / fechar guia rápido de atalhos no leitor'],
];

export function HelpModal({ open, onClose }: HelpModalProps) {
  const [tab, setTab] = useState<HelpTab>('docs');

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [open, onClose]);

  if (!open) return null;

  const tabs: { id: HelpTab; label: string; icon: typeof BookOpen }[] = [
    { id: 'docs', label: 'Documentação', icon: BookOpen },
    { id: 'shortcuts', label: 'Atalhos', icon: Keyboard },
    { id: 'gdrive', label: 'Google Drive', icon: Cloud },
  ];

  return (
    <div
      className="cerne-fade-in fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-sm"
      onClick={onClose}
    >
      <div
        className="cerne-pop flex h-[540px] max-h-[88vh] w-full max-w-2xl overflow-hidden rounded-2xl border border-surface-border bg-surface-card shadow-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Navegação lateral */}
        <nav className="flex w-44 shrink-0 flex-col border-r border-surface-border bg-surface-panel p-3">
          <div className="px-2 pb-3 text-xs font-semibold text-ink-primary">Ajuda</div>
          <div className="space-y-0.5">
            {tabs.map((item) => {
              const Icon = item.icon;
              const active = tab === item.id;
              return (
                <button
                  key={item.id}
                  onClick={() => setTab(item.id)}
                  className={`flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-xs transition ${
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
        <div className="flex min-w-0 flex-1 flex-col">
          <div className="flex items-center justify-between border-b border-surface-border px-5 py-3.5">
            <h2 className="text-sm font-semibold text-ink-primary">
              {tabs.find((t) => t.id === tab)?.label}
            </h2>
            <button
              onClick={onClose}
              className="rounded-md p-1 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary"
              aria-label="Fechar ajuda"
            >
              <X className="h-4 w-4" />
            </button>
          </div>

          <div className="flex-1 space-y-4 overflow-y-auto p-5 text-xs leading-relaxed text-ink-secondary">
            {tab === 'docs' && (
              <>
                <section className="space-y-1.5">
                  <h3 className="font-semibold text-ink-primary">O que é o Cerne</h3>
                  <p>
                    Uma biblioteca pessoal <strong>offline-first</strong> para Linux e Android. Seus
                    livros, PDFs, planilhas e notas ficam no disco local com busca instantânea
                    (SQLite FTS5) e sincronização opcional na sua própria conta do Google Drive.
                  </p>
                </section>

                <section className="space-y-1.5">
                  <h3 className="font-semibold text-ink-primary">Pilhas &amp; Pastas</h3>
                  <p>
                    A barra lateral mostra as <strong>Pilhas</strong> (<code>PDF</code>,{' '}
                    <code>Planilhas</code>, <code>Notas</code> e <code>Livros</code>) com subgrupos
                    inteligentes. Para criar, renomear, excluir ou mover vários arquivos de uma vez,
                    abra <strong>Pastas &amp; Organizar</strong>.
                  </p>
                </section>

                <section className="space-y-1.5">
                  <h3 className="font-semibold text-ink-primary">Capas &amp; Duplicados</h3>
                  <p>
                    Clique em <strong>Capas</strong> no topo para extrair capas de PDFs e EPUBs em
                    segundo plano. Para liberar espaço removendo cópias exatamente iguais (por hash{' '}
                    <code>SHA-256</code>), acesse{' '}
                    <strong>Configurações → Dados &amp; Índice → Arquivos duplicados</strong>.
                  </p>
                </section>

                <section className="space-y-1.5">
                  <h3 className="font-semibold text-ink-primary">Cofre E2EE</h3>
                  <p>
                    Arquivos guardados no <strong>Cofre</strong> são cifrados localmente com{' '}
                    <code>Argon2id</code> + <code>XChaCha20-Poly1305 STREAM</code>. Nenhum nome,
                    caminho ou conteúdo do Cofre entra no banco público nem na busca FTS5. O Cofre
                    tranca automaticamente após 5 minutos de inatividade.
                  </p>
                </section>

                <section className="rounded-xl border border-surface-border bg-surface-bg p-3 text-[11px]">
                  <strong className="text-ink-primary">Testar no navegador da rede local:</strong>{' '}
                  para abrir a interface em celulares ou outros PCs na mesma rede Wi-Fi/LAN, rode
                  em <code>app/</code>:
                  <code className="mt-1.5 block rounded bg-surface-panel px-2 py-1 font-mono text-ink-primary">
                    npm run dev:lan
                  </code>
                  <span className="mt-1 block text-ink-muted">
                    E acesse <code>http://&lt;IP-da-maquina&gt;:5173</code> (no modo navegador,
                    dados ficam em <code>localStorage</code> sem acesso ao SQLite/Cofre nativo).
                  </span>
                </section>

                <section className="rounded-xl border border-surface-border bg-surface-bg p-3 text-[11px]">
                  <strong className="text-ink-primary">Dica (PDF ultra-rápido no Arch Linux):</strong>{' '}
                  o Cerne usa automaticamente o motor C do SumatraPDF (<strong>MuPDF</strong>) se
                  estiver instalado, com fallback para Poppler (<code>pdftoppm</code>). Para ativar
                  o MuPDF:
                  <code className="mt-1.5 block rounded bg-surface-panel px-2 py-1 font-mono text-ink-primary">
                    sudo pacman -S mupdf-tools
                  </code>
                </section>
              </>
            )}

            {tab === 'shortcuts' && (
              <>
                <section className="space-y-2">
                  <h3 className="text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
                    Geral
                  </h3>
                  <div className="divide-y divide-surface-border/60 rounded-xl border border-surface-border bg-surface-bg px-3">
                    {APP_SHORTCUTS.map(([key, desc]) => (
                      <div key={key} className="flex items-center justify-between gap-3 py-2">
                        <span>{desc}</span>
                        <kbd className="shrink-0 rounded border border-surface-border bg-surface-card px-1.5 py-0.5 font-mono text-[10px] text-ink-primary">
                          {key}
                        </kbd>
                      </div>
                    ))}
                  </div>
                </section>

                <section className="space-y-2">
                  <h3 className="text-[11px] font-semibold uppercase tracking-wider text-ink-muted">
                    Leitor PDF &amp; EPUB (SumatraPDF / KOReader)
                  </h3>
                  <div className="divide-y divide-surface-border/60 rounded-xl border border-surface-border bg-surface-bg px-3">
                    {READER_SHORTCUTS.map(([key, desc]) => (
                      <div key={key} className="flex items-center justify-between gap-3 py-2">
                        <span>{desc}</span>
                        <kbd className="shrink-0 rounded border border-surface-border bg-surface-card px-1.5 py-0.5 font-mono text-[10px] text-ink-primary">
                          {key}
                        </kbd>
                      </div>
                    ))}
                  </div>
                </section>
              </>
            )}

            {tab === 'gdrive' && (
              <>
                <div className="rounded-xl border border-accent/30 bg-accent-soft/50 p-3 text-[11px] text-ink-primary">
                  O Cerne usa o modelo <strong>BYOC</strong> (<em>Bring Your Own Cloud</em>): você
                  conecta sua própria conta do Google Drive com o escopo restrito{' '}
                  <code>drive.file</code> (o app só enxerga os arquivos criados por ele mesmo).
                </div>

                <ol className="list-decimal space-y-2.5 pl-4">
                  <li>
                    Acesse o{' '}
                    <span className="font-mono text-ink-primary">console.cloud.google.com</span> e
                    crie um projeto (ex.: <strong>Cerne</strong>).
                  </li>
                  <li>
                    Em <strong>APIs e Serviços → Biblioteca</strong>, procure por{' '}
                    <strong>Google Drive API</strong> e clique em <strong>Ativar</strong>.
                  </li>
                  <li>
                    Em <strong>Tela de permissão OAuth</strong>, escolha <strong>Externo</strong>{' '}
                    (ou Teste), preencha o nome do app e adicione o <strong>seu e-mail Gmail</strong>{' '}
                    em <em>Usuários de teste</em>.
                  </li>
                  <li>
                    Em <strong>Credenciais → Criar credenciais → ID do cliente OAuth</strong>,
                    escolha o tipo <strong>App para computador (Desktop app)</strong>.
                  </li>
                  <li>
                    Copie o <strong>Client ID</strong> e o <strong>Client Secret</strong> gerados.
                  </li>
                  <li>
                    No Cerne, abra <strong>Configurações → Sincronização</strong>, cole as duas
                    chaves e clique em <strong>Conectar Google Drive</strong>.
                  </li>
                  <li>
                    Autorize no navegador. O token de atualização é salvo com segurança no chaveiro
                    nativo do sistema (<strong>KWallet</strong> ou <strong>Secret Service</strong>)
                    e o Cerne cria automaticamente a pasta <code>Cerne/</code> com{' '}
                    <code>public/</code>, <code>.meta/</code> e <code>vault/</code>.
                  </li>
                </ol>

                <div className="rounded-xl border border-surface-border bg-surface-bg p-3 text-[11px] text-ink-muted">
                  <strong className="text-ink-primary">Privacidade:</strong> o Client Secret e os
                  tokens nunca ficam gravados em texto puro no banco <code>library.db</code> nem em
                  arquivos do repositório.
                </div>
              </>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
