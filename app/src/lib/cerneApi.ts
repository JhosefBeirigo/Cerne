export type Zone = 'public' | 'vault';
export type DocFormat = 'PDF' | 'EPUB' | 'MD' | 'TXT';
export type SyncState = 'offline' | 'synced' | 'syncing';

export interface LibraryDocument {
  id: string;
  zone: Zone;
  title: string;
  logicalPath: string;
  folder: string;
  format: DocFormat;
  sizeBytes: number;
  updatedAt: string;
  readingPercent: number;
  downloaded: boolean;
  favorite?: boolean;
  conflict?: 'EDIT_VS_EDIT' | 'EDIT_VS_DELETE' | 'CREATE_VS_CREATE';
  excerpt: string;
}

export interface FolderItem {
  id: string;
  name: string;
  zone: Zone;
  count: number;
}

export const INITIAL_FOLDERS: FolderItem[] = [
  { id: 'livros', name: 'Livros', zone: 'public', count: 2 },
  { id: 'artigos', name: 'Artigos', zone: 'public', count: 2 },
  { id: 'notas', name: 'Notas', zone: 'public', count: 1 },
  { id: 'vault-pessoal', name: 'Documentos Pessoais', zone: 'vault', count: 2 },
  { id: 'vault-diario', name: 'Diário & Ideias', zone: 'vault', count: 1 },
];

export const INITIAL_DOCUMENTS: LibraryDocument[] = [
  {
    id: 'doc-1',
    zone: 'public',
    title: 'Dom Casmurro',
    logicalPath: 'Livros/Dom Casmurro.epub',
    folder: 'livros',
    format: 'EPUB',
    sizeBytes: 1_248_000,
    updatedAt: 'Hoje, 14:20',
    readingPercent: 64,
    downloaded: true,
    favorite: true,
    excerpt: 'Uma noite destas, vindo da cidade para o Engenho Novo, encontrei no trem da Central um rapaz aqui do bairro...',
  },
  {
    id: 'doc-2',
    zone: 'public',
    title: 'Designing Data-Intensive Applications',
    logicalPath: 'Livros/DDIA.pdf',
    folder: 'livros',
    format: 'PDF',
    sizeBytes: 24_800_000,
    updatedAt: 'Ontem, 21:05',
    readingPercent: 32,
    downloaded: true,
    excerpt: 'A data system is reliable if it continues to work correctly even when things go wrong...',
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
    excerpt: 'Relógios lógicos híbridos combinam tempo físico (wall_ms) com contador monotônico para ordenação causal...',
  },
  {
    id: 'doc-4',
    zone: 'public',
    title: 'Padmé Length Padding',
    logicalPath: 'Artigos/Padme-Padding.pdf',
    folder: 'artigos',
    format: 'PDF',
    sizeBytes: 842_300,
    updatedAt: '22 dez',
    readingPercent: 15,
    downloaded: false,
    conflict: 'EDIT_VS_EDIT',
    excerpt: 'Padmé limita o vazamento de comprimento em contêineres cifrados a O(log log L) bits com overhead máximo de ~6,25%...',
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
    excerpt: '1. Grande Sertão: Veredas\n2. Memórias Póstumas de Brás Cubas\n3. The Art of Doing Science and Engineering...',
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
    excerpt: 'Cifrado com XChaCha20-Poly1305 (STREAM) e padding Padmé. Conteúdo disponível somente com o Cofre destrancado.',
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
    excerpt: 'Referências de backup local e inventário offline. Nenhuma substring secreta é indexada no FTS5 público.',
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
    excerpt: 'Ideias para as próximas versões: leitor EPUB integrado com sanitização por allowlist e busca instantânea offline.',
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
    .replace(/[^0-9A-Z]/g, '')
    .slice(0, 55);
  return cleaned.match(/.{1,5}/g)?.join('-') ?? '';
}

export function isValidRecoveryKeyFormat(input: string): boolean {
  const raw = input.replace(/[-\s]/g, '').toUpperCase();
  return raw.length === 55 && /^[0-9A-HJKMNP-TV-ZOL]+$/.test(raw);
}
