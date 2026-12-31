export type Zone = 'public' | 'vault';
export type DocFormat = 'PDF' | 'EPUB' | 'DOCX' | 'ODT' | 'XLSX' | 'ODS' | 'XLS' | 'HTML' | 'MD' | 'TXT';
export type SyncState = 'offline' | 'synced' | 'syncing';

export type ThemeId =
  | 'cerne-dark'
  | 'cerne-light'
  | 'lis'
  | 'dracula'
  | 'catppuccin-mocha'
  | 'nord'
  | 'gruvbox-dark'
  | 'solarized-light';

export interface ThemeOption {
  id: ThemeId;
  label: string;
  swatch: string;
}

export const THEMES: ThemeOption[] = [
  { id: 'cerne-dark', label: 'Cerne Escuro', swatch: '#5aa38c' },
  { id: 'cerne-light', label: 'Cerne Claro', swatch: '#2c5e4f' },
  { id: 'lis', label: 'Lis', swatch: '#a855f7' },
  { id: 'dracula', label: 'Dracula', swatch: '#bd93f9' },
  { id: 'catppuccin-mocha', label: 'Catppuccin Mocha', swatch: '#cba6f7' },
  { id: 'nord', label: 'Nord', swatch: '#88c0d0' },
  { id: 'gruvbox-dark', label: 'Gruvbox Dark', swatch: '#b8bb26' },
  { id: 'solarized-light', label: 'Solarized Light', swatch: '#2aa198' },
];

export const ALL_FORMATS: DocFormat[] = ['PDF', 'EPUB', 'DOCX', 'MD', 'TXT'];

export interface LibraryDocument {
  id: string;
  zone: Zone;
  title: string;
  author?: string;
  logicalPath: string;
  folder: string;
  format: DocFormat;
  sizeBytes: number;
  updatedAt: string;
  createdAtMs?: number;
  updatedAtMs?: number;
  readingUpdatedAtMs?: number;
  readingPercent: number;
  currentPage?: number;
  totalPages?: number;
  downloaded: boolean;
  favorite?: boolean;
  conflict?: 'EDIT_VS_EDIT' | 'EDIT_VS_DELETE' | 'CREATE_VS_CREATE';
  conflictRemoteExcerpt?: string;
  deletedAt?: string;
  excerpt: string;
  /** Data URL / caminho local da capa (extraída do EPUB, 1ª página do PDF ou adicionada manualmente). */
  coverUrl?: string;
  hasCover?: boolean;
  coverVersion?: number;
}

export interface FolderItem {
  id: string;
  name: string;
  zone: Zone;
}

export const INITIAL_FOLDERS: FolderItem[] = [
  { id: 'livros', name: 'Livros', zone: 'public' },
  { id: 'artigos', name: 'Artigos', zone: 'public' },
  { id: 'notas', name: 'Notas', zone: 'public' },
  { id: 'vault-pessoal', name: 'Documentos Pessoais', zone: 'vault' },
  { id: 'vault-diario', name: 'Diário & Ideias', zone: 'vault' },
];

export const INITIAL_DOCUMENTS: LibraryDocument[] = [
  {
    id: 'doc-1',
    zone: 'public',
    title: 'Dom Casmurro',
    author: 'Machado de Assis',
    logicalPath: 'Livros/Dom Casmurro.epub',
    folder: 'livros',
    format: 'EPUB',
    sizeBytes: 1_248_000,
    updatedAt: 'Hoje, 14:20',
    readingPercent: 64,
    currentPage: 168,
    totalPages: 262,
    downloaded: true,
    favorite: true,
    excerpt:
      'Uma noite destas, vindo da cidade para o Engenho Novo, encontrei no trem da Central um rapaz aqui do bairro...',
  },
  {
    id: 'doc-2',
    zone: 'public',
    title: 'Designing Data-Intensive Applications',
    author: 'Martin Kleppmann',
    logicalPath: 'Livros/DDIA.pdf',
    folder: 'livros',
    format: 'PDF',
    sizeBytes: 24_800_000,
    updatedAt: 'Ontem, 21:05',
    readingPercent: 32,
    currentPage: 195,
    totalPages: 611,
    downloaded: true,
    excerpt:
      'A data system is reliable if it continues to work correctly even when things go wrong...',
  },
  {
    id: 'doc-3',
    zone: 'public',
    title: 'Hybrid Logical Clocks — Resumo',
    logicalPath: 'Artigos/HLC-Resumo.md',
    folder: 'artigos',
    format: 'MD',
    sizeBytes: 18_420,
    updatedAt: '24 dez',
    readingPercent: 100,
    downloaded: true,
    excerpt:
      'Relógios lógicos híbridos combinam tempo físico (wall_ms) com contador monotônico para ordenação causal...',
  },
  {
    id: 'doc-4',
    zone: 'public',
    title: 'Padmé Length Padding',
    author: 'EPFL / DEDIS',
    logicalPath: 'Artigos/Padme-Padding.pdf',
    folder: 'artigos',
    format: 'PDF',
    sizeBytes: 842_300,
    updatedAt: '22 dez',
    readingPercent: 15,
    currentPage: 3,
    totalPages: 18,
    downloaded: false,
    conflict: 'EDIT_VS_EDIT',
    excerpt:
      'Padmé limita o vazamento de comprimento em contêineres cifrados a O(log log L) bits com overhead máximo de ~6,25%...',
  },
  {
    id: 'doc-5',
    zone: 'public',
    title: 'Lista de Leitura 2027',
    logicalPath: 'Notas/Lista-Leitura-2027.txt',
    folder: 'notas',
    format: 'TXT',
    sizeBytes: 4_120,
    updatedAt: '20 dez',
    readingPercent: 0,
    downloaded: true,
    excerpt:
      '1. Grande Sertão: Veredas\n2. Memórias Póstumas de Brás Cubas\n3. The Art of Doing Science and Engineering...',
  },
  {
    id: 'doc-6',
    zone: 'public',
    title: 'Especificação Editorial v1',
    logicalPath: 'Artigos/Especificacao-Editorial.docx',
    folder: 'artigos',
    format: 'DOCX',
    sizeBytes: 128_000,
    updatedAt: '19 dez',
    readingPercent: 50,
    downloaded: true,
    excerpt:
      'Guia de formatação, fontes e espaçamento recomendados para leitura confortável em telas e e-ink...',
  },
  {
    id: 'doc-7',
    zone: 'public',
    title: 'Comprovante Monitor 27',
    logicalPath: 'Notas/Comprovante-Monitor.pdf',
    folder: 'notas',
    format: 'PDF',
    sizeBytes: 214_500,
    updatedAt: '15 dez',
    readingPercent: 0,
    downloaded: true,
    excerpt:
      'DANFE / Nota Fiscal Eletrônica nº 000.412.889 — CNPJ 00.000.000/0001-00. Valor total R$ 1.899,00.',
  },
  {
    id: 'vdoc-1',
    zone: 'vault',
    title: 'Planejamento Financeiro 2027',
    logicalPath: 'Documentos Pessoais/Planejamento-2027.pdf',
    folder: 'vault-pessoal',
    format: 'PDF',
    sizeBytes: 312_000,
    updatedAt: 'Hoje, 09:42',
    readingPercent: 100,
    downloaded: true,
    excerpt:
      'Cifrado com XChaCha20-Poly1305 (STREAM) e padding Padmé. Conteúdo disponível somente com o Cofre destrancado.',
  },
  {
    id: 'vdoc-2',
    zone: 'vault',
    title: 'Certificados e Backups',
    logicalPath: 'Documentos Pessoais/Certificados.txt',
    folder: 'vault-pessoal',
    format: 'TXT',
    sizeBytes: 6_400,
    updatedAt: '18 dez',
    readingPercent: 0,
    downloaded: true,
    excerpt:
      'Referências de backup local e inventário offline. Nenhuma substring secreta é indexada no FTS5 público.',
  },
  {
    id: 'vdoc-3',
    zone: 'vault',
    title: 'Notas Privadas — Projeto Cerne',
    logicalPath: 'Diário & Ideias/Projeto-Cerne.md',
    folder: 'vault-diario',
    format: 'MD',
    sizeBytes: 12_900,
    updatedAt: 'Hoje, 19:15',
    readingPercent: 40,
    downloaded: true,
    excerpt:
      'Ideias para as próximas versões: leitor EPUB integrado com sanitização por allowlist e busca instantânea offline.',
  },
];

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function normalizeRecoveryKey(input: string): string {
  const cleaned = input
    .toUpperCase()
    .replace(/[^0-9A-HJKMNP-TV-ZILO]/g, '')
    .slice(0, 55);
  return cleaned.match(/.{1,5}/g)?.join('-') ?? '';
}

export function isValidRecoveryKeyFormat(input: string): boolean {
  const raw = input.replace(/[-\s]/g, '').toUpperCase();
  return raw.length === 55 && /^[0-9A-HJKMNP-TV-ZILO]+$/.test(raw);
}
