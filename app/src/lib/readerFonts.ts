/** Catálogo de fontes embutidas (100% offline-first em Android e Linux) com foco em leitura. */

export type ReaderFontCategory = 'serif' | 'sans' | 'mono';

export interface ReaderFontOption {
  id: string;
  label: string;
  category: ReaderFontCategory;
  css: string;
}

interface BundledFontFace {
  family: string;
  file: string;
  weight: number;
  style: 'normal' | 'italic';
}

const BUNDLED_FONT_FACES: readonly BundledFontFace[] = [
  { family: 'Cerne Literata', file: 'literata-400.woff2', weight: 400, style: 'normal' },
  { family: 'Cerne Literata', file: 'literata-400-italic.woff2', weight: 400, style: 'italic' },
  { family: 'Cerne Literata', file: 'literata-700.woff2', weight: 700, style: 'normal' },
  { family: 'Cerne Lora', file: 'lora-400.woff2', weight: 400, style: 'normal' },
  { family: 'Cerne Lora', file: 'lora-400-italic.woff2', weight: 400, style: 'italic' },
  { family: 'Cerne Lora', file: 'lora-700.woff2', weight: 700, style: 'normal' },
  { family: 'Cerne EB Garamond', file: 'eb-garamond-400.woff2', weight: 400, style: 'normal' },
  { family: 'Cerne EB Garamond', file: 'eb-garamond-400-italic.woff2', weight: 400, style: 'italic' },
  { family: 'Cerne EB Garamond', file: 'eb-garamond-700.woff2', weight: 700, style: 'normal' },
  { family: 'Cerne Merriweather', file: 'merriweather-400.woff2', weight: 400, style: 'normal' },
  { family: 'Cerne Merriweather', file: 'merriweather-400-italic.woff2', weight: 400, style: 'italic' },
  { family: 'Cerne Merriweather', file: 'merriweather-700.woff2', weight: 700, style: 'normal' },
  { family: 'Cerne Inter', file: 'inter-400.woff2', weight: 400, style: 'normal' },
  { family: 'Cerne Inter', file: 'inter-700.woff2', weight: 700, style: 'normal' },
  { family: 'Cerne JetBrains Mono', file: 'jetbrains-mono-400.woff2', weight: 400, style: 'normal' },
];

/** Gera declarações `@font-face` com URL absoluta para funcionar dentro dos iframes de EPUB. */
export function buildReaderFontFacesCss(origin = ''): string {
  const base = origin.replace(/\/+$/, '');
  return BUNDLED_FONT_FACES.map(
    (f) =>
      `@font-face { font-family: "${f.family}"; src: url("${base}/fonts/${f.file}") format("woff2"); font-weight: ${f.weight}; font-style: ${f.style}; font-display: swap; }`,
  ).join('\n');
}

export const READER_FONTS: readonly ReaderFontOption[] = [
  // Serifadas embutidas (funcionam identicamente no Android e Linux, 100% offline)
  {
    id: 'literata',
    label: 'Literata',
    category: 'serif',
    css: '"Cerne Literata", "Noto Serif", Georgia, serif',
  },
  {
    id: 'lora',
    label: 'Lora',
    category: 'serif',
    css: '"Cerne Lora", "Noto Serif", Georgia, serif',
  },
  {
    id: 'eb-garamond',
    label: 'EB Garamond',
    category: 'serif',
    css: '"Cerne EB Garamond", Georgia, serif',
  },
  {
    id: 'merriweather',
    label: 'Merriweather',
    category: 'serif',
    css: '"Cerne Merriweather", Georgia, serif',
  },
  {
    id: 'noto-serif',
    label: 'Noto Serif (Sistema)',
    category: 'serif',
    css: '"Noto Serif", Georgia, Cambria, serif',
  },
  // Sem serifa
  {
    id: 'inter',
    label: 'Inter',
    category: 'sans',
    css: '"Cerne Inter", "Noto Sans", system-ui, sans-serif',
  },
  {
    id: 'noto-sans',
    label: 'Sem Serifa (Sistema)',
    category: 'sans',
    css: '"Noto Sans", Roboto, system-ui, sans-serif',
  },
  // Monoespaçada
  {
    id: 'jetbrains-mono',
    label: 'JetBrains Mono',
    category: 'mono',
    css: '"Cerne JetBrains Mono", "JetBrains Mono", ui-monospace, monospace',
  },
] as const;

export function normalizeReaderFontId(raw: unknown): string {
  if (raw === 'serif') return 'literata';
  if (raw === 'sans') return 'inter';
  if (raw === 'palatino' || raw === 'nimbus-roman') return 'eb-garamond';
  if (raw === 'century' || raw === 'noto-display') return 'literata';
  if (raw === 'bookman' || raw === 'liberation-serif') return 'merriweather';
  if (raw === 'georgia') return 'lora';
  if (raw === 'liberation-sans') return 'inter';
  if (raw === 'liberation-mono') return 'jetbrains-mono';
  if (typeof raw === 'string' && READER_FONTS.some((f) => f.id === raw)) {
    return raw;
  }
  return 'literata';
}

export function getReaderFontCss(fontId: string): string {
  const normalized = normalizeReaderFontId(fontId);
  return READER_FONTS.find((f) => f.id === normalized)?.css ?? READER_FONTS[0].css;
}
