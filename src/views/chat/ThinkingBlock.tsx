import { type UIEvent, memo, useEffect, useRef, useState } from "react";
import { cn } from "cn";
import { Brain, ChevronRight } from "lucide-react";
import type { ChatItem } from "@/bindings/ChatItem";
import { Button } from "@/components/ui/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/components/ui/collapsible";
import { t } from "@/i18n";

type ThinkingItem = Extract<ChatItem, { kind: "thinking" }>;

export const ThinkingBlock = memo(function ThinkingBlock({ item }: { item: ThinkingItem }) {
  const [manual, setManual] = useState<boolean | null>(null);

  const open = manual ?? item.streaming;
  const bodyRef = useRef<HTMLDivElement>(null);
  const followRef = useRef(true);

  // While it is being written, stay on the latest line unless the user scrolled up.
  useEffect(() => {
    const body = bodyRef.current;
    if (body && open && item.streaming && followRef.current) body.scrollTop = body.scrollHeight;
  }, [item.text, item.streaming, open]);

  const onScroll = (e: UIEvent<HTMLDivElement>) => {
    const el = e.currentTarget;
    followRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
  };

  if (!item.text.trim()) return null;

  return (
    <Collapsible open={open} onOpenChange={setManual} className="flex flex-col">
      <CollapsibleTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          className="w-fit px-0 text-muted-foreground hover:bg-transparent hover:text-foreground has-[>svg]:px-0 dark:hover:bg-transparent"
        >
          <Brain />
          <span>{t("chat.thinking")}{item.streaming ? "…" : ""}</span>
          <ChevronRight className={cn("transition-transform duration-150 ease-snappy", open && "rotate-90")} />
        </Button>
      </CollapsibleTrigger>
      <CollapsibleContent
        ref={bodyRef}
        onScroll={onScroll}
        className="mt-1 ml-2 max-h-80 overflow-auto border-l-2 pl-3 text-sm italic leading-6 break-words whitespace-pre-wrap text-muted-foreground select-text data-[state=closed]:animate-collapsible-up data-[state=open]:animate-collapsible-down"
      >
        {item.text}
      </CollapsibleContent>
    </Collapsible>
  );
});
