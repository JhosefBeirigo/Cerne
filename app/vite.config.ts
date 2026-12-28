import { defineConfig, type Plugin } from 'vite';
import react from '@vitejs/plugin-react';

/**
 * WebKitGTK (Linux AppImage) serve o app em `tauri://localhost` (esquema customizado).
 * Nesse ambiente, `iframe.src = URL.createObjectURL(blob)` recebe origem opaca (`null`),
 * fazendo `iframe.contentDocument` retornar `null` e travar o `foliate-js` em "Abrindo livro…".
 * Carregar o capítulo via `iframe.srcdoc` sob `tauri:` herda a origem `tauri://localhost`,
 * mantendo `contentDocument` acessível e 100% same-origin.
 */
function foliateWebkitGtkSrcdocPlugin(): Plugin {
  const helper = `
let __cerneIframeReqSeq = 0;
function __cerneSetIframeSrc(iframe, src) {
  const reqId = ++__cerneIframeReqSeq;
  iframe.dataset.cerneReqId = String(reqId);
  if (
    typeof src === 'string' &&
    src.startsWith('blob:') &&
    typeof window !== 'undefined' &&
    window.location &&
    window.location.protocol === 'tauri:'
  ) {
    fetch(src)
      .then((r) => r.text())
      .then((raw) => {
        if (iframe.dataset.cerneReqId !== String(reqId)) return;
        const cleaned = raw
          .replace(/^\\uFEFF?\\s*<\\?xml[\\s\\S]*?\\?>\\s*/i, '')
          .replace(
            /<(a|b|i|u|s|em|strong|small|span|div|p|section|article|aside|header|footer|nav|main|h[1-6]|ul|ol|li|dl|dt|dd|blockquote|pre|code|title|style|script|table|thead|tbody|tfoot|tr|td|th|caption|figure|figcaption|sup|sub|label|button|textarea|select|option)(\\b[^>]*)\\/>/gi,
            '<$1$2></$1>',
          );
        iframe.removeAttribute('src');
        iframe.srcdoc = cleaned;
      })
      .catch(() => {
        if (iframe.dataset.cerneReqId !== String(reqId)) return;
        iframe.src = src;
      });
    return;
  }
  iframe.removeAttribute('srcdoc');
  iframe.src = src;
}
`;
  return {
    name: 'cerne-foliate-webkitgtk-srcdoc',
    transform(code, id) {
      const norm = id.split('?')[0].replace(/\\/g, '/');
      if (norm.endsWith('/foliate-js/paginator.js')) {
        if (!code.includes('this.#iframe.src = src')) return null;
        return {
          code: helper + code.replace('this.#iframe.src = src', '__cerneSetIframeSrc(this.#iframe, src)'),
          map: null,
        };
      }
      if (norm.endsWith('/foliate-js/fixed-layout.js')) {
        if (!code.includes('iframe.src = src')) return null;
        return {
          code: helper + code.replace('iframe.src = src', '__cerneSetIframeSrc(iframe, src)'),
          map: null,
        };
      }
      return null;
    },
  };
}

export default defineConfig({
  plugins: [react(), foliateWebkitGtkSrcdocPlugin()],
  server: {
    host: true,
    port: 5173,
    strictPort: true,
  },
});
