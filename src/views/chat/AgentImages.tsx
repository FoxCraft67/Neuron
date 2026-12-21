import { memo, useEffect, useMemo, useRef, useState } from "react";
import type { Attachment } from "@/bindings/Attachment";
import { MessageAttachments } from "@/components/attachments/MessageAttachments";
import { deviceOfThread } from "@/lib/deviceRouting";
import { ipc } from "@/lib/ipc";
import { useDevices } from "@/stores/devices";
import { extractImagePaths } from "./imagePaths";

interface AgentImagesProps {
  threadId: string;
  /** Final text of the agent message. */
  text: string;
}

/**
 * Images the agent created or pointed at in its message, shown under it (thumbnails + full-size viewer).
 * Paths come from the text; the backend keeps the existing image files and opens them to the asset protocol.
 * On remote/mobile chats, retries automatically if the host reconnects after a transient fetch failure.
 */
export const AgentImages = memo(function AgentImages({ threadId, text }: AgentImagesProps) {
  const paths = useMemo(() => extractImagePaths(text), [text]);
  const key = paths.join("\n");
  const device = deviceOfThread(threadId);
  const hostConnected = useDevices(
    (s) => device === null || Boolean(s.devices?.hosts.some((h) => h.nodeId === device && h.connected)),
  );
  const [images, setImages] = useState<Attachment[]>([]);
  const [retrySeq, setRetrySeq] = useState(0);
  const failedRef = useRef(false);

  // If a remote fetch failed while the phone was reconnecting, trigger one retry once the host is back online.
  useEffect(() => {
    if (hostConnected && failedRef.current) {
      failedRef.current = false;
      setRetrySeq((n) => n + 1);
    }
  }, [hostConnected]);

  useEffect(() => {
    if (!key) {
      failedRef.current = false;
      setImages([]);
      return;
    }
    let cancelled = false;
    failedRef.current = false;
    ipc
      .agentImages(threadId, key.split("\n"))
      .then((found) => {
        if (!cancelled) setImages(found);
      })
      .catch(() => {
        if (!cancelled) {
          failedRef.current = true;
          setImages([]);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [threadId, key, retrySeq]);

  if (images.length === 0) return null;
  return (
    <div className="mt-3 animate-in fade-in-0 duration-200">
      <MessageAttachments items={images} align="start" />
    </div>
  );
});
