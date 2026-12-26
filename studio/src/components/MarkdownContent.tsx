import { useState, type ReactElement } from 'react';
import Markdown, { type Components } from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { cn } from '@/lib/utils';

const components: Components = {
  a: ({ href, children }) => {
    if (!href || !/^https?:\/\//i.test(href)) return <>{children}</>;
    const url = URL.parse(href);
    return url && !url.username && !url.password
      ? <a href={href} target="_blank" rel="noopener noreferrer" className="underline underline-offset-4">{children}</a>
      : <>{children}</>;
  },
  img: ({ alt }) => <>{alt}</>,
  pre: ({ children }) => {
    const code = children as ReactElement<{ className?: string; children?: string }>;
    const lang = code?.props?.className?.replace(/^language-/, '') ?? '';
    const block = <CodeBlock lang={lang} code={String(code?.props?.children ?? '').replace(/\n$/, '')} />;
    return lang === 'diff'
      ? <details className="rounded-lg border border-border p-3"><summary className="cursor-pointer font-medium">View patch</summary><div className="mt-3">{block}</div></details>
      : block;
  },
  table: ({ children }) => <div className="overflow-x-auto rounded-lg border border-border"><table className="w-full border-collapse text-left text-sm">{children}</table></div>,
};

export function InlineMarkdown({ text, className }: { text: string; className?: string }) {
  return <span className={cn('break-words', className)}>
    <Markdown remarkPlugins={[remarkGfm]} skipHtml components={components}
      allowedElements={['a', 'code', 'strong', 'em', 'del']} unwrapDisallowed>{text}</Markdown>
  </span>;
}

const keywords = new Set('as async await bool break case class const continue def else enum export false fn for from function if impl import in let match mod mut new null pub return self static struct super trait true type use var void while with yield'.split(' '));
const codeLanguages = new Set('rust rs js javascript ts typescript jsx tsx json py python csharp cs go java'.split(' '));

function CodeBlock({ lang, code }: { lang: string; code: string }) {
  const [copy, setCopy] = useState<'ready' | 'copied' | 'failed'>('ready');
  const tokens = codeLanguages.has(lang.toLowerCase())
    ? code.split(/(\/\/[^\n]*|\/\*[\s\S]*?\*\/|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|\b\d+(?:\.\d+)?\b|\b[A-Za-z_]\w*\b)/g)
    : [code];
  return <div className="overflow-hidden rounded-md border border-border bg-muted/50">
    <div className="flex items-center justify-between gap-3 border-b border-border px-3 py-1.5 text-xs text-muted-foreground">
      <span className="font-mono">{lang || 'Code'}</span>
      <button type="button" className="rounded px-2 py-1 hover:bg-muted focus-visible:outline" onClick={() => {
        void navigator.clipboard.writeText(code).then(() => setCopy('copied'), () => setCopy('failed'));
      }}>{copy === 'copied' ? 'Copied' : copy === 'failed' ? 'Copy failed' : 'Copy'}</button>
    </div>
    <pre className="overflow-x-auto p-3 font-mono text-xs leading-relaxed"><code>{tokens.map((token, index) => {
      if (index % 2 === 0) return token;
      const color = keywords.has(token) ? 'text-sky-700 dark:text-sky-300'
        : token.startsWith('//') || token.startsWith('/*') ? 'text-muted-foreground'
        : /^["']/.test(token) ? 'text-emerald-700 dark:text-emerald-300'
        : /^\d/.test(token) ? 'text-amber-800 dark:text-amber-300' : '';
      return color ? <span key={index} className={color}>{token}</span> : token;
    })}</code></pre>
  </div>;
}

export function MarkdownContent({ text, className }: { text: string; className?: string }) {
  return <div className={cn(
    'space-y-3 break-words text-sm leading-7 text-foreground',
    '[&_h1]:text-xl [&_h2]:text-lg [&_h3]:text-base [&_:is(h1,h2,h3,h4,h5,h6)]:font-semibold [&_:is(h1,h2,h3,h4,h5,h6)]:leading-snug',
    '[&_ul]:list-disc [&_ol]:list-decimal [&_:is(ul,ol)]:space-y-1 [&_:is(ul,ol)]:pl-5',
    '[&_blockquote]:border-l-2 [&_blockquote]:border-border [&_blockquote]:pl-3 [&_blockquote]:text-muted-foreground',
    '[&_thead]:bg-muted/60 [&_:is(th,td)]:border-b [&_:is(th,td)]:border-border [&_:is(th,td)]:px-3 [&_:is(th,td)]:py-2',
    '[&_:not(pre)>code]:rounded [&_:not(pre)>code]:bg-muted [&_:not(pre)>code]:px-1 [&_:not(pre)>code]:text-[0.9em]',
    className,
  )}>
    <Markdown remarkPlugins={[remarkGfm]} components={components} skipHtml>{text}</Markdown>
  </div>;
}
