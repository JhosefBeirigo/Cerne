import { memo } from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';

interface MarkdownNoteReaderProps {
  content: string;
  textColor: string;
  borderColor: string;
}

const MarkdownNoteReader = memo(function MarkdownNoteReader({
  content,
  textColor,
  borderColor,
}: MarkdownNoteReaderProps) {
  return (
    <article
      className="select-text space-y-3 text-[inherit] leading-[inherit]"
      style={{ color: textColor }}
    >
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        components={{
          h1: ({ children }) => (
            <h1 className="mb-3 mt-6 border-b pb-1.5 text-[1.5em] font-bold" style={{ borderColor }}>
              {children}
            </h1>
          ),
          h2: ({ children }) => (
            <h2 className="mb-2 mt-5 text-[1.28em] font-semibold">{children}</h2>
          ),
          h3: ({ children }) => (
            <h3 className="mb-1.5 mt-4 text-[1.12em] font-semibold">{children}</h3>
          ),
          p: ({ children }) => <p className="my-2.5 leading-relaxed">{children}</p>,
          ul: ({ children }) => <ul className="my-2 list-disc space-y-1 pl-6">{children}</ul>,
          ol: ({ children }) => <ol className="my-2 list-decimal space-y-1 pl-6">{children}</ol>,
          blockquote: ({ children }) => (
            <blockquote
              className="my-3 border-l-4 pl-4 italic opacity-85"
              style={{ borderColor }}
            >
              {children}
            </blockquote>
          ),
          code: ({ className, children }) => {
            const isBlock = Boolean(className);
            if (isBlock) {
              return (
                <code
                  className="block overflow-x-auto rounded-lg border p-3 font-mono text-[0.86em]"
                  style={{ borderColor, backgroundColor: 'rgba(128,128,128,0.08)' }}
                >
                  {children}
                </code>
              );
            }
            return (
              <code
                className="rounded px-1.5 py-0.5 font-mono text-[0.88em]"
                style={{ backgroundColor: 'rgba(128,128,128,0.12)' }}
              >
                {children}
              </code>
            );
          },
          pre: ({ children }) => <pre className="my-3">{children}</pre>,
          table: ({ children }) => (
            <div className="my-3 overflow-x-auto rounded-lg border" style={{ borderColor }}>
              <table className="w-full border-collapse text-[0.88em]">{children}</table>
            </div>
          ),
          th: ({ children }) => (
            <th
              className="border-b px-3 py-1.5 text-left font-semibold"
              style={{ borderColor, backgroundColor: 'rgba(128,128,128,0.08)' }}
            >
              {children}
            </th>
          ),
          td: ({ children }) => (
            <td className="border-b px-3 py-1.5" style={{ borderColor }}>
              {children}
            </td>
          ),
          hr: () => <hr className="my-5 opacity-25" style={{ borderColor }} />,
          a: ({ href, children }) => {
            const safeHref =
              href && /^(https?:|mailto:|#)/i.test(href.trim()) ? href.trim() : undefined;
            return (
              <a
                href={safeHref}
                target={safeHref?.startsWith('http') ? '_blank' : undefined}
                rel="noopener noreferrer"
                className="underline decoration-current/40 underline-offset-2 hover:decoration-current"
              >
                {children}
              </a>
            );
          },
        }}
      >
        {content}
      </ReactMarkdown>
    </article>
  );
});

export default MarkdownNoteReader;
