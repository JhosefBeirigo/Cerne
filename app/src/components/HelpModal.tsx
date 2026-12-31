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
      className="cerne-fade-in fixed inset-0 z-50 flex items-end justify-center bg-black/55 p-0 sm:items-center sm:p-4"
      onClick={onClose}
    >
      <div
        className="cerne-pop flex h-[90dvh] w-full max-w-2xl flex-col overflow-hidden rounded-t-2xl border border-surface-border bg-surface-card shadow-2xl sm:h-[540px] sm:max-h-[88vh] sm:flex-row sm:rounded-2xl"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Navegação responsiva: horizontal no mobile, lateral no desktop */}
        <nav className="flex shrink-0 flex-col border-b border-surface-border bg-surface-panel sm:w-44 sm:border-b-0 sm:border-r sm:p-3">
          <div className="flex items-center justify-between px-4 pb-2 pt-3 sm:px-2 sm:pb-3 sm:pt-0">
            <div className="text-xs font-semibold text-ink-primary">Ajuda</div>
            <button
              onClick={onClose}
              className="rounded-md p-1 text-ink-muted transition hover:bg-surface-hover hover:text-ink-primary sm:hidden"
              aria-label="Fechar ajuda"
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
                    (SQLite FTS5) e sincronização opcional via <strong>Syncthing</strong> (PC ↔ Android),{' '}
                    <strong>WebDAV</strong>, <strong>S3</strong> ou sua própria conta do{' '}
                    <strong>Google Drive</strong>.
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
                  <h3 className="font-semibold text-ink-primary">Sanitizar &amp; Duplicados</h3>
                  <p>
                    Clique em <strong>Sanitizar</strong> no topo para extrair capas de PDFs e EPUBs em
                    segundo plano, limpar nomes de livros e liberar espaço removendo cópias exatamente
                    iguais (por hash <code>SHA-256</code>).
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
                  O Cerne usa o modelo <strong>BYOC</strong> (<em>Bring Your Own Cloud</em>): cada
                  pessoa conecta a <strong>própria conta do Google Drive</strong> com o escopo
                  mínimo <code>drive.file</code> (o app só enxerga arquivos criados por ele mesmo,
                  nunca o resto do seu Drive).
                </div>

                <div className="space-y-3">
                  <div className="rounded-xl border border-surface-border bg-surface-bg p-3">
                    <h3 className="mb-1.5 font-semibold text-ink-primary">
                      Passo 1 — Criar projeto no Google Cloud
                    </h3>
                    <ol className="list-decimal space-y-1 pl-4 text-[11px]">
                      <li>
                        Acesse <span className="font-mono text-ink-primary">console.cloud.google.com</span>{' '}
                        e faça login com a sua conta Google.
                      </li>
                      <li>
                        No seletor de projetos no topo, clique em <strong>Novo projeto</strong>,
                        dê o nome <strong>Cerne</strong> e clique em <strong>Criar</strong>.
                      </li>
                      <li>Confirme que o projeto <strong>Cerne</strong> está selecionado no topo.</li>
                    </ol>
                  </div>

                  <div className="rounded-xl border border-surface-border bg-surface-bg p-3">
                    <h3 className="mb-1.5 font-semibold text-ink-primary">
                      Passo 2 — Ativar a Google Drive API
                    </h3>
                    <ol className="list-decimal space-y-1 pl-4 text-[11px]">
                      <li>
                        No menu lateral, vá em <strong>APIs e Serviços → Biblioteca</strong>.
                      </li>
                      <li>
                        Pesquise por <strong>Google Drive API</strong>, abra o resultado e clique
                        em <strong>Ativar</strong>.
                      </li>
                    </ol>
                  </div>

                  <div className="rounded-xl border border-surface-border bg-surface-bg p-3">
                    <h3 className="mb-1.5 font-semibold text-ink-primary">
                      Passo 3 — Configurar a Tela de Permissão OAuth
                    </h3>
                    <ol className="list-decimal space-y-1 pl-4 text-[11px]">
                      <li>
                        Vá em <strong>APIs e Serviços → Tela de permissão OAuth</strong> (ou{' '}
                        <strong>Google Auth Platform → Branding / Públicos</strong>).
                      </li>
                      <li>
                        Escolha o tipo <strong>Externo</strong> e preencha: nome do app{' '}
                        <strong>Cerne</strong>, seu e-mail de suporte e e-mail de contato do
                        desenvolvedor.
                      </li>
                      <li>
                        Em <strong>Escopos / Acesso a dados</strong>, adicione o escopo{' '}
                        <code>.../auth/drive.file</code> (não sensível).
                      </li>
                      <li>
                        Em <strong>Usuários de teste</strong>, adicione o{' '}
                        <strong>seu próprio e-mail Gmail</strong> (enquanto estiver em modo{' '}
                        <em>Testing</em>, apenas e-mails listados aqui conseguem autorizar).
                      </li>
                    </ol>
                    <p className="mt-2 rounded-lg bg-surface-panel px-2.5 py-1.5 text-[10px] text-ink-muted">
                      <strong className="text-ink-primary">Dica para uso público:</strong> se você
                      quiser que qualquer outra pessoa use o mesmo Client ID sem adicioná-la como
                      testadora, mude o status de <em>Testing</em> para{' '}
                      <strong>Production</strong> (cada pessoa continuará logando apenas na própria
                      conta dela).
                    </p>
                  </div>

                  <div className="rounded-xl border border-surface-border bg-surface-bg p-3">
                    <h3 className="mb-1.5 font-semibold text-ink-primary">
                      Passo 4 — Criar e baixar o arquivo .json (Desktop app)
                    </h3>
                    <ol className="list-decimal space-y-1 pl-4 text-[11px]">
                      <li>
                        Vá em <strong>APIs e Serviços → Credenciais</strong> (ou{' '}
                        <strong>Google Auth Platform → Clientes</strong>).
                      </li>
                      <li>
                        Clique em <strong>Criar credenciais → ID do cliente OAuth</strong>.
                      </li>
                      <li>
                        Em <em>Tipo de aplicativo</em>, escolha{' '}
                        <strong>App para computador (Desktop app)</strong> e dê o nome{' '}
                        <strong>Cerne Desktop</strong>.
                      </li>
                      <li>
                        Clique em <strong>Criar</strong> e depois em{' '}
                        <strong>Baixar JSON</strong> (arquivo <code>client_secret_...json</code>).
                      </li>
                    </ol>
                  </div>

                  <div className="rounded-xl border border-surface-border bg-surface-bg p-3">
                    <h3 className="mb-1.5 font-semibold text-ink-primary">
                      Passo 5 — Importar e conectar no Cerne
                    </h3>
                    <ol className="list-decimal space-y-1 pl-4 text-[11px]">
                      <li>
                        No Cerne, abra <strong>Configurações → Sincronização</strong>.
                      </li>
                      <li>
                        Clique em <strong>Importar JSON do Google Cloud</strong> e selecione o
                        arquivo <code>.json</code> baixado (ou cole manualmente o{' '}
                        <strong>Client ID</strong> e o <strong>Client Secret</strong>).
                      </li>
                      <li>
                        Clique em <strong>Conectar Google Drive</strong>. O navegador abrirá a tela
                        de login do Google — se aparecer <em>&ldquo;App não verificado&rdquo;</em>{' '}
                        no seu próprio projeto, clique em <strong>Avançado → Acessar Cerne</strong>.
                      </li>
                      <li>
                        Autorize o acesso. O Cerne salvará o token no chaveiro nativo (
                        <strong>KWallet / Secret Service</strong> no Linux; ponte{' '}
                        <strong>Android Keystore</strong> planejada para o celular) e criará
                        automaticamente a pasta <code>Cerne/</code> com <code>public/</code>,{' '}
                        <code>.meta/</code> e <code>vault/</code>.
                      </li>
                    </ol>
                  </div>

                  <div className="rounded-xl border border-surface-border bg-surface-bg p-3 text-[11px]">
                    <h3 className="mb-1 font-semibold text-ink-primary">Problemas comuns</h3>
                    <ul className="list-disc space-y-1 pl-4 text-ink-muted">
                      <li>
                        <strong className="text-ink-primary">Erro 403 / access_denied:</strong> seu
                        Gmail não foi adicionado em <em>Usuários de teste</em> ou o escopo{' '}
                        <code>drive.file</code> não foi ativado.
                      </li>
                      <li>
                        <strong className="text-ink-primary">JSON inválido:</strong> confirme que o
                        tipo criado foi <strong>App para computador (Desktop app)</strong> e não{' '}
                        <em>Aplicativo da Web</em>.
                      </li>
                      <li>
                        <strong className="text-ink-primary">Privacidade:</strong> seu Client Secret
                        e tokens nunca ficam em texto puro no banco <code>library.db</code> nem em
                        arquivos do repositório.
                      </li>
                    </ul>
                  </div>
                </div>
              </>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
