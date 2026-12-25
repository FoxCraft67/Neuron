import { type KeyboardEvent, memo, useEffect, useRef, useState } from "react";
import { Check, ShieldAlert, X } from "lucide-react";
import type { ChatItem } from "@/bindings/ChatItem";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Kbd } from "@/components/ui/Kbd";
import { IS_PHONE_APP } from "@/lib/platform";
import { useChat } from "@/stores/chat";
import { ToolBody } from "./ToolBody";
import { t } from "@/i18n";

type PermissionItem = Extract<ChatItem, { kind: "permission" }>;

export const PermissionCard = memo(function PermissionCard({
  item,
  threadId,
}: {
  item: PermissionItem;
  threadId: string;
}) {
  const [submitting, setSubmitting] = useState(false);
  const allowRef = useRef<HTMLButtonElement>(null);
  const isPending = item.state === "pending";

  useEffect(() => {
    if (!isPending || IS_PHONE_APP) return;
    // Never steal focus from a field the user is typing in: their next Enter would silently
    // approve the tool instead of sending their message.
    const focused = document.activeElement;
    if ((focused instanceof HTMLTextAreaElement || focused instanceof HTMLInputElement) && focused.value.trim() !== "") {
      return;
    }
    // Group chat: nor from another agent's request, about to be answered.
    if (focused?.closest("[data-permission-card]")) return;
    allowRef.current?.focus({ preventScroll: true });
  }, [isPending]);

  const respond = (allow: boolean) => {
    if (!isPending || submitting) return;
    setSubmitting(true);
    void useChat
      .getState()
      .respondPermission(threadId, item.id, allow)
      .then((done) => {
        if (done) {
          // The answered card's buttons unmount: hand focus back to the composer on desktop.
          if (!IS_PHONE_APP) {
            requestAnimationFrame(() => document.querySelector<HTMLTextAreaElement>("textarea[data-composer]")?.focus());
          }
        } else {
          setSubmitting(false);
        }
      });
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (!isPending || submitting) return;
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      respond(false);
    } else if (e.key === "Enter") {
      if (e.target === e.currentTarget || e.target === allowRef.current) {
        e.preventDefault();
        e.stopPropagation();
        respond(true);
      }
    }
  };

  if (!isPending) {
    const allowed = item.state === "allowed";
    return (
      <div className="flex items-center gap-3 rounded-xl border bg-card px-3 py-2 text-sm animate-in fade-in-0 duration-200">
        <ShieldAlert className="size-4 shrink-0 text-muted-foreground" />
        <span className="max-w-[50%] shrink-0 truncate font-medium text-foreground" title={item.toolName}>
          {item.toolName}
        </span>
        <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground" title={item.description}>
          {item.description}
        </span>
        {allowed ? (
          <Badge variant="outline" className="shrink-0 border-ok/30 text-ok animate-in zoom-in-75 fade-in-0 duration-200">
            <Check />
            {t("chat.allowed")}
          </Badge>
        ) : (
          <Badge variant="outline" className="shrink-0 border-destructive/30 text-destructive animate-in zoom-in-75 fade-in-0 duration-200">
            <X />
            {t("chat.denied")}
          </Badge>
        )}
      </div>
    );
  }

  return (
    <Alert
      tabIndex={-1}
      data-permission-card
      onKeyDown={onKeyDown}
      className="border-warn/50 px-4 py-3 outline-none"
    >
      <ShieldAlert className="text-warn" />
      <AlertTitle className="font-semibold wrap-anywhere text-foreground">
        {t("chat.permissionRequired", { tool: item.toolName })}
      </AlertTitle>
      {item.description && (
        <AlertDescription className="col-start-2 min-w-0 whitespace-pre-wrap wrap-anywhere select-text">
          {item.description}
        </AlertDescription>
      )}
      <div className="col-start-2 mt-2 min-w-0">
        <ToolBody name={item.toolName} input={item.input} output={null} />
      </div>
      <div className="col-start-2 mt-3 flex flex-wrap items-center gap-2">
        <Button ref={allowRef} size="sm" className="active:scale-[0.97]" disabled={submitting} onClick={() => respond(true)}>
          <Check />
          {t("chat.allow")}
        </Button>
        <Button variant="outline" size="sm" className="active:scale-[0.97]" disabled={submitting} onClick={() => respond(false)}>
          <X />
          {t("chat.deny")}
        </Button>
        <div className="ml-auto flex items-center gap-1.5 text-xs text-muted-foreground">
          <Kbd>{t("chat.kbdEnter")}</Kbd>
          <span>{t("chat.allowHint")}</span>
          <span>·</span>
          <Kbd>{t("chat.kbdEscape")}</Kbd>
          <span>{t("chat.denyHint")}</span>
        </div>
      </div>
    </Alert>
  );
});
