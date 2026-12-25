import { XCircle } from "lucide-react";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { t } from "@/i18n";
import { useChat } from "@/stores/chat";

/** The conversation couldn't be read: why, and « retry ». */
export function HistoryError({ threadId, error }: { threadId: string; error: string }) {
  return (
    <Alert variant="destructive" className="p-4">
      <XCircle />
      <AlertTitle>{t("chat.historyLoadError")}</AlertTitle>
      <AlertDescription className="col-start-2 select-text whitespace-pre-wrap break-words">{error}</AlertDescription>
      <div className="col-start-2 mt-3">
        <Button
          variant="outline"
          size="sm"
          className="text-foreground"
          onClick={() => void useChat.getState().load(threadId, true)}
        >
          {t("common.retry")}
        </Button>
      </div>
    </Alert>
  );
}
