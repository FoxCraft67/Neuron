import { type ComponentProps, type CSSProperties, memo, type ReactNode, use, useMemo } from "react";
import { cn } from "cn";
import ReactMarkdown, { type Components } from "react-markdown";
import rehypeHighlight from "rehype-highlight";
import remarkGfm from "remark-gfm";
import { CodeBlock } from "./CodeBlock";
import { chatUrlTransform } from "./links";
import { MarkdownLink } from "./MarkdownLink";
import { MentionContext } from "./mentions";
import { remarkBreaks, remarkLooseStrong, remarkMentions } from "./remarkChat";
import { settleStreamingTail, splitBlocks } from "./splitBlocks";
import "./markdown.css";
import { t } from "@/i18n";

type ReactMarkdownProps = ComponentProps<typeof ReactMarkdown>;

const REMARK: ReactMarkdownProps["remarkPlugins"] = [remarkGfm, remarkLooseStrong];
const REMARK_BREAKS: ReactMarkdownProps["remarkPlugins"] = [remarkGfm, remarkLooseStrong, remarkBreaks];
const REHYPE: ReactMarkdownProps["rehypePlugins"] = [[rehypeHighlight, { detect: false }]];
const NO_REHYPE: ReactMarkdownProps["rehypePlugins"] = [];
const COMPONENTS: Components = {
  pre: ({ children }) => <CodeBlock>{children}</CodeBlock>,
  a: ({ href, children }) => <MarkdownLink href={href}>{children}</MarkdownLink>,
  // Local files can't be loaded from markdown (the chat shows an agent's images under its message instead);
  // remote images are blocked by the CSP, so they become links.
  img: ({ src, alt }) => {
    const url = typeof src === "string" ? src : "";
    if (url.startsWith("data:image/")) return <img src={url} alt={alt ?? ""} />;
    if (/^https?:/i.test(url)) return <MarkdownLink href={url}>{alt || url}</MarkdownLink>;
    return null;
  },
  table: ({ children }) => (
    <div className="md-table">
      <table>{children}</table>
    </div>
  ),
};

interface MarkdownProps {
  /** Source markdown. */
  children: string;
  /** "sm" = corps de texte (chat, éditeur) ; "xs" = popovers/aperçus compacts. Défaut "sm". */
  size?: "sm" | "xs";
  /** Mode document : affiche « Section vide » sous les titres sans contenu (aperçus de contexte). */
  doc?: boolean;
  /** Classes du wrapper (ex. "chat-streaming chat-reveal min-h-7"). Les blocs restent enfants DIRECTS du wrapper. */
  className?: string;
  /** Élément rendu après le contenu, dans le wrapper (ex. caret autonome du chat). */
  trailing?: ReactNode;
  /**
   * Coloration syntaxique des blocs de code (défaut : oui). Désactivée pendant qu'une réponse s'écrit : le message
   * est ré-analysé à chaque mise à jour, colorer tous ses blocs à chaque fois saccade (surtout sous Linux).
   */
  highlight?: boolean;
  /**
   * Réponse en cours d'écriture : rendue bloc par bloc (seul le dernier change, les autres ne sont pas ré-analysés à
   * chaque mise à jour). Analysée d'un seul tenant une fois terminée.
   */
  streaming?: boolean;
  /** Chat text: a single line break stays a line break (as in ChatGPT / Claude), not a space. */
  breaks?: boolean;
}

/** Document mode: the « Section vide » annotation is CSS `content`, fed by a custom property in the UI language. */
function docStyle(): CSSProperties {
  const style: CSSProperties & Record<"--md-empty-label", string> = {
    "--md-empty-label": JSON.stringify(t("chat.emptySection")),
  };
  return style;
}

interface BlockProps {
  text: string;
  highlight: boolean;
  breaks: boolean;
}

/** One parsed piece of Markdown (a whole text, or one top-level block of a streaming answer). */
const MarkdownBlock = memo(function MarkdownBlock({ text, highlight, breaks }: BlockProps) {
  const targets = use(MentionContext);
  const remark = useMemo(() => {
    const base = breaks ? REMARK_BREAKS : REMARK;
    return targets && targets.length > 0 ? [...(base ?? []), () => remarkMentions(targets)] : base;
  }, [breaks, targets]);
  return (
    <ReactMarkdown
      remarkPlugins={remark}
      rehypePlugins={highlight ? REHYPE : NO_REHYPE}
      components={COMPONENTS}
      urlTransform={chatUrlTransform}
    >
      {text}
    </ReactMarkdown>
  );
});

/** Reference link definitions (`[id]: https://...`) require whole-document parsing once streaming completes. */
const REF_LINK_DEF = /^[ \t]{0,3}\[[^\]]+\]:[ \t]*\S/m;

/** Top-level blocks: settled blocks keep their exact string & memoized syntax highlighting across stream end. */
function renderBlocks(text: string, streaming: boolean): string[] {
  const blocks = splitBlocks(text);
  if (streaming) {
    const last = blocks.length - 1;
    if (last >= 0) blocks[last] = settleStreamingTail(blocks[last] ?? "");
  }
  return blocks;
}

export const Markdown = memo(function Markdown({
  children,
  size = "sm",
  doc = false,
  className,
  trailing,
  highlight = true,
  streaming = false,
  breaks = false,
}: MarkdownProps) {
  // Keep block-level rendering across the streaming -> settled transition (unless reference link definitions exist),
  // so settled blocks never remount or re-run rehypeHighlight when the agent finishes writing.
  const useBlockMode = streaming || (!doc && !REF_LINK_DEF.test(children));
  const blocks = useMemo(
    () => (useBlockMode ? renderBlocks(children, streaming) : null),
    [useBlockMode, children, streaming],
  );

  return (
    <div
      className={cn(
        "md-prose select-text",
        size === "xs" ? "md-xs text-xs leading-5" : "text-sm leading-7",
        doc && "md-doc",
        className,
      )}
      style={doc ? docStyle() : undefined}
    >
      {blocks ? (
        blocks.map((block, i) => {
          const isStreamingTail = streaming && i === blocks.length - 1;
          return (
            <MarkdownBlock
              key={i}
              text={block}
              highlight={highlight && !isStreamingTail}
              breaks={breaks}
            />
          );
        })
      ) : (
        <MarkdownBlock text={children} highlight={highlight} breaks={breaks} />
      )}
      {trailing}
    </div>
  );
});
