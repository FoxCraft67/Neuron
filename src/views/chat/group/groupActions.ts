import { t } from "@/i18n";
import { ipc, ipcErrorMessage } from "@/lib/ipc";
import { toast } from "@/stores/toast";

/** Resumes a paused or stopped group, or only one of its agents. */
export async function resumeGroup(threadId: string, memberId: string | null = null): Promise<void> {
  try {
    await ipc.continueGroup(threadId, memberId);
  } catch (err) {
    toast({ tone: "danger", title: t("chat.groupResumeFailed"), description: ipcErrorMessage(err) });
  }
}
