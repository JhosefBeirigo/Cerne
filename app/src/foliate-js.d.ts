declare module 'foliate-js/view.js' {
  export interface FoliateTocItem {
    label: string;
    href: string;
    subitems?: FoliateTocItem[] | null;
  }

  export interface FoliateRelocateDetail {
    fraction?: number;
    section?: { current: number; total: number };
    location?: { current: number; next: number; total: number };
    tocItem?: FoliateTocItem | null;
    pageItem?: { label?: string } | null;
    cfi?: string;
    time?: { section: number; total: number };
  }

  export interface FoliateRenderer extends HTMLElement {
    setStyles?: (styles: string) => void;
    prev?: () => Promise<void> | void;
    next?: () => Promise<void> | void;
    goTo?: (target: unknown) => Promise<void> | void;
  }

  export interface FoliateViewElement extends HTMLElement {
    book?: {
      toc?: FoliateTocItem[];
      metadata?: { title?: string | Record<string, string>; language?: string | string[] };
      sections?: unknown[];
    };
    renderer?: FoliateRenderer;
    open: (file: File | Blob | string) => Promise<void>;
    close: () => void;
    init: (opts?: { lastLocation?: string | null; showTextStart?: boolean }) => Promise<void>;
    prev: () => Promise<void> | void;
    next: () => Promise<void> | void;
    goTo: (target: string | number | { fraction: number }) => Promise<void> | void;
    goToFraction: (fraction: number) => Promise<void> | void;
    search?: (opts: {
      query: string;
      wholeWords?: boolean;
      matchCase?: boolean;
      matchDiacritics?: boolean;
    }) => AsyncGenerator<
      | string
      | number
      | { progress?: number; cfi?: string; excerpt?: string; label?: string; subitems?: Array<{ cfi: string; excerpt?: string }> },
      void,
      unknown
    >;
    clearSearch?: () => void;
  }

  export const View: { new (): FoliateViewElement };
}
