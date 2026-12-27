/** Catálogo de fontes locais (100% offline-first) com foco em leitura serifada. */

export type ReaderFontCategory = 'serif' | 'sans' | 'mono';

export interface ReaderFontOption {
  id: string;
  label: string;
  category: ReaderFontCategory;
  css: string;
}

export const READER_FONTS: readonly ReaderFontOption[] = [
  // Serifadas (otimizadas para leitura longa)
  {
    id: 'noto-serif',
    label: 'Noto Serif',
    category: 'serif',
    css: '"Noto Serif", Georgia, Cambria, serif',
  },
  {
    id: 'palatino',
    label: 'Palatino (P052)',
    category: 'serif',
    css: '"P052", "Palatino Linotype", Palatino, Georgia, serif',
  },
  {
    id: 'century',
    label: 'Century (C059)',
    category: 'serif',
    css: '"C059", "Century Schoolbook", Georgia, serif',
  },
  {
    id: 'bookman',
    label: 'Bookman',
    category: 'serif',
    css: '"URW Bookman", "Bookman Old Style", Georgia, serif',
  },
  {
    id: 'noto-display',
    label: 'Noto Display',
    category: 'serif',
    css: '"Noto Serif Display", "Noto Serif", Georgia, serif',
  },
  {
    id: 'georgia',
    label: 'Georgia',
    category: 'serif',
    css: 'Georgia, Cambria, "Liberation Serif", serif',
  },
  {
    id: 'liberation-serif',
    label: 'Liberation Serif',
    category: 'serif',
    css: '"Liberation Serif", "Nimbus Roman", "Times New Roman", serif',
  },
  {
    id: 'nimbus-roman',
    label: 'Nimbus Roman',
    category: 'serif',
    css: '"Nimbus Roman", "Liberation Serif", serif',
  },
  // Sem serifa
  {
    id: 'noto-sans',
    label: 'Noto Sans',
    category: 'sans',
    css: '"Noto Sans", "Adwaita Sans", system-ui, sans-serif',
  },
  {
    id: 'liberation-sans',
    label: 'Liberation Sans',
    category: 'sans',
    css: '"Liberation Sans", "Nimbus Sans", sans-serif',
  },
  // Monoespaçada
  {
    id: 'jetbrains-mono',
    label: 'JetBrains Mono',
    category: 'mono',
    css: '"JetBrainsMono Nerd Font", "JetBrains Mono", ui-monospace, monospace',
  },
  {
    id: 'liberation-mono',
    label: 'Liberation Mono',
    category: 'mono',
    css: '"Liberation Mono", "Nimbus Mono PS", ui-monospace, monospace',
  },
] as const;

export function normalizeReaderFontId(raw: unknown): string {
  if (raw === 'serif') return 'noto-serif';
  if (raw === 'sans') return 'noto-sans';
  if (typeof raw === 'string' && READER_FONTS.some((f) => f.id === raw)) {
    return raw;
  }
  return 'noto-serif';
}

export function getReaderFontCss(fontId: string): string {
  return READER_FONTS.find((f) => f.id === fontId)?.css ?? READER_FONTS[0].css;
}
