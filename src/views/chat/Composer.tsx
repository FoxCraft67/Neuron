import { createPortal } from "react-dom";
import {
  type ChangeEvent,
  type ClipboardEvent,
  type KeyboardEvent,
  type PointerEvent,
  memo,
  useCallback,
  useEffect,
  useMemo,
  useLayoutEffect,
  type ReactNode,
  useRef,
  useState,
} from "react";
import { ArrowUp, Paperclip, Square } from "lucide-react";
import { useFitLevel } from "@/hooks/useFitLevel";
import { useScrollerHeightVar } from "@/hooks/useScrollerHeightVar";
import { cn } from "cn";
import type { AgentKind } from "@/bindings/AgentKind";
import type { Attachment } from "@/bindings/Attachment";
import type { SlashCommand } from "@/bindings/SlashCommand";
import { TOGGLE_PLAN_EVENT } from "@/components/chat/ModeSwitch";
import { MentionMenu, type MentionOption } from "@/components/chat/MentionMenu";
import { SlashMenu } from "@/components/chat/SlashMenu";
import { AGENTS } from "@/lib/agents";
import { deviceOfThread } from "@/lib/deviceRouting";
import { mentionAt } from "@/lib/group";
import { fuzzyScore, normalize } from "@/lib/fuzzy";
import { caretInOpenFence, continueBlock, type TextEdit, toggleWrap } from "@/lib/markdownInput";
import { draftKey, onComposerFill, useDrafts } from "@/stores/drafts";
import {
  COMPOSER_AUTO_MAX_HEIGHT,
  COMPOSER_MIN_HEIGHT,
  composerMaxHeight,
  useLayout,
} from "@/stores/layout";
import { useLive } from "@/stores/live";
import { EMPTY_COMMANDS, slashKey, useSlash } from "@/stores/slash";
import { AttachmentTray } from "@/components/attachments/AttachmentTray";
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupTextarea,
} from "@/components/ui/input-group";
import { ComposerContextMeter } from "@/components/chat/ContextMeter";
import { ThreadSettingsBar } from "@/components/chat/ThreadSettingsBar";
import { ComposerContextIndicator } from "@/components/context/ComposerContextIndicator";
import { events, ipc, ipcErrorMessage } from "@/lib/ipc";
import { PASTE_ATTACHMENTS_EVENT, type PastedAttachments } from "@/lib/pasteGuard";
import { IS_LINUX, IS_PHONE_APP, IS_WINDOWS } from "@/lib/platform";
import { useTheme } from "@/stores/theme";
import { toast } from "@/stores/toast";
import { useChat } from "@/stores/chat";
import { NewMessagesPill } from "./NewMessagesPill";
import { TaskPlanBar } from "./TaskPlanBar";
import { locale, t } from "@/i18n";

/** Pointer travel (px) before a press on the top edge counts as a resize drag. */
const RESIZE_DRAG_THRESHOLD = 3;

/** ArrayBuffer → base64, in chunks (no stack overflow on large images). */
function toBase64(buffer: ArrayBuffer): string {
  const bytes = new Uint8Array(buffer);
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
}

/**
 * Apply a Markdown edit to the input. `insertText` keeps it in the native undo history (Ctrl+Z) and fires the
 * input event React listens to; `setRangeText` is the fallback where `execCommand` is unavailable.
 */
function applyEdit(el: HTMLTextAreaElement, edit: TextEdit): void {
  el.focus();
  el.setSelectionRange(edit.start, edit.end);
  let done = edit.start === edit.end && edit.text === "";
  if (!done) {
    // Deprecated, but still the only way to keep the undo history of a textarea (WebView2 and WebKitGTK).
    done = edit.text === "" ? document.execCommand("delete") : document.execCommand("insertText", false, edit.text);
  }
  if (!done) {
    el.setRangeText(edit.text, edit.start, edit.end, "end");
    el.dispatchEvent(new Event("input", { bubbles: true }));
  }
  el.setSelectionRange(edit.selStart, edit.selEnd);
}

/** Clipboard images are all called "image.png": give them a readable, unique name. */
function pastedName(file: File): string {
  if (file.name && file.name !== "image.png") return file.name;
  const ext = file.type.split("/")[1]?.replace("jpeg", "jpg") || "png";
  const stamp = new Date().toLocaleTimeString(locale()).replace(/:/g, "-");
  return `pasted-image-${stamp}.${ext}`;
}

interface ComposerProps {
  /** null = draft chat (not created yet): `submit` handles the first message. */
  threadId: string | null;
  projectId: string | null;
  /** Custom submit (draft chat). Resolve true when the message was accepted. */
  submit?: (text: string, attachments: Attachment[]) => Promise<boolean>;
  /** Left side of the bottom bar. Defaults to the chat's model / effort / permission selectors. */
  toolbar?: ReactNode;
  placeholder?: string;
  active: boolean;
  onSent: () => void;
  /** Show the floating "Nouveaux messages" pill above the input. */
  showPill: boolean;
  onPillClick: () => void;
  /** Provider + folder + device for the « / » menu (draft chat). Existing chats read them from the live store. */
  slashAgent?: AgentKind;
  slashCwd?: string | null;
  slashDevice?: string | null;
  /** Same column as the timeline, whose left gutter (pl-10) holds the agent cursor (none on a phone-sized screen). */
  timelineGutter?: boolean;
  /** First Escape pressed while the agent runs: prompt a second press to stop. */
  stopConfirm?: boolean;
  /** Strip between the conversation and the message box (participants of a group). */
  above?: ReactNode;
  /** Draft group chat: who can be mentioned (an existing group is read from the live store). */
  participants?: readonly MentionOption[];
}

const NO_PARTICIPANTS: readonly MentionOption[] = [];

/** Ctrl+<key> (⌘ on macOS) → Markdown marker wrapped around the selection. */
const MARKDOWN_KEYS: Partial<Record<string, string>> = { b: "**", i: "*", e: "`" };
const SHIFT_MARKDOWN_KEYS: Partial<Record<string, string>> = { x: "~~" };

/** Safety cap on rows in the « / » menu (the list scrolls; 200 covers all built-ins + skills). */
const SLASH_LIMIT = 200;

const KIND_ORDER: Record<SlashCommand["kind"], number> = {
  command: 0,
  manage: 1,
  skill: 2,
};

function rankCommands(commands: SlashCommand[], query: string): SlashCommand[] {
  if (!query) return commands.slice(0, SLASH_LIMIT);
  const q = normalize(query);
  return commands
    .map((c) => ({ c, score: fuzzyScore(q, normalize(c.name)) }))
    .filter((r): r is { c: SlashCommand; score: number } => r.score !== null)
    .sort((a, b) => b.score - a.score || KIND_ORDER[a.c.kind] - KIND_ORDER[b.c.kind] || a.c.name.localeCompare(b.c.name))
    .slice(0, SLASH_LIMIT)
    .map((r) => r.c);
}

/** Sticky message input. Memoized: the parent re-renders on every streamed frame, this must not. */
export const Composer = memo(function Composer({
  threadId,
  projectId,
  submit,
  toolbar,
  placeholder,
  active,
  onSent,
  showPill,
  onPillClick,
  slashAgent,
  slashCwd,
  slashDevice,
  timelineGutter = false,
  stopConfirm = false,
  above,
  participants,
}: ComposerProps) {
  const draftId = draftKey(threadId, projectId);
  const [value, setValue] = useState(() => useDrafts.getState().drafts[draftId]?.text ?? "");
  const [attachments, setAttachments] = useState<Attachment[]>(
    () => useDrafts.getState().drafts[draftId]?.attachments ?? [],
  );
  /** Files being copied/saved (skeleton tiles; sending waits for them). */
  const [importing, setImporting] = useState(0);
  const [submitting, setSubmitting] = useState(false);
  const submittingRef = useRef(false);
  const [dragging, setDragging] = useState(false);
  const [resizing, setResizing] = useState(false);
  const composerHeight = useLayout((s) => s.composerHeight);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const singleLineHeightRef = useRef(0);
  const composerAreaRef = useRef<HTMLDivElement>(null);
  // `--composer-h` is only read by the Windows 11 Acrylic glass backdrop scrollbar tint (styles/index.css).
  const needComposerHeightVar = useTheme(
    (s) => IS_WINDOWS && s.theme === "glass" && s.backdrop !== "none" && !s.wallpaper,
  );
  const barRef = useScrollerHeightVar("--composer-h", needComposerHeightVar, '[data-surface="main"]');
  const resizePreviewRef = useRef<HTMLDivElement>(null);
  const resizeDragRef = useRef<{
    pointerId: number;
    y: number;
    height: number;
    maxHeight: number;
    moved: boolean;
    next: number | null;
    raf: number | null;
    cleanup: () => void;
  } | null>(null);

  const device = slashDevice !== undefined ? slashDevice : threadId ? deviceOfThread(threadId) : null;

  // « / » menu: top-level commands while typing `/word`, and subcommands while typing `/cmd sub` for commands
  // that advertise subcommands (`/plugin `, `/mcp `, `/features `, `/doctor `).
  const liveAgent = useLive((st) => (threadId ? st.threads[threadId]?.agent : undefined));
  const liveCwd = useLive((st) => (threadId ? (st.threads[threadId]?.cwd ?? null) : null));
  const agent = slashAgent ?? liveAgent;
  // Group chat: « @ » picks who the message is for. No « / »: the commands belong to one CLI.
  const liveMembers = useLive((st) => (threadId ? st.threads[threadId]?.group?.members : undefined));
  const mentionable: readonly MentionOption[] = participants ?? liveMembers ?? NO_PARTICIPANTS;
  const isGroup = mentionable.length > 0;
  const [caret, setCaret] = useState(0);
  const [mentionDismissedAt, setMentionDismissedAt] = useState<string | null>(null);
  const [mentionIndex, setMentionIndex] = useState(0);
  const mention = isGroup && mentionDismissedAt !== value ? mentionAt(value, caret) : null;
  const mentionQuery = mention?.query ?? null;
  const mentionOptions = useMemo(() => {
    if (mentionQuery === null) return NO_PARTICIPANTS;
    const q = normalize(mentionQuery);
    const everyone: MentionOption = { handle: t("chat.mentionEveryone"), agent: null };
    return [...mentionable, everyone].filter(
      (o) => normalize(o.handle).includes(q) || (o.agent !== null && normalize(AGENTS[o.agent].label).startsWith(q)),
    );
  }, [mentionQuery, mentionable]);
  const mentionOpen = mentionOptions.length > 0;
  useEffect(() => setMentionIndex(0), [mentionQuery]);
  const pickMention = (option: MentionOption) => {
    const el = textareaRef.current;
    if (!el || !mention) return;
    const end = mention.start + option.handle.length + 2;
    applyEdit(el, { start: mention.start, end: caret, text: `@${option.handle} `, selStart: end, selEnd: end });
    setCaret(end);
  };
  const cwd = slashCwd !== undefined ? slashCwd : liveCwd;
  const slashEntry = useSlash((st) => (agent ? st.entries[slashKey(agent, cwd, device)] : undefined));
  const slashCommands = slashEntry?.commands ?? EMPTY_COMMANDS;
  const topSlashMatch = /^\/(\S*)$/.exec(value);
  const subSlashMatch = !topSlashMatch ? /^\/(\S+)\s+(\S*)$/.exec(value) : null;
  const subSlashCmd = subSlashMatch?.[1] ?? null;
  const slashParent = useMemo(() => {
    if (!subSlashCmd) return null;
    const raw = subSlashCmd.toLowerCase();
    const canonical = raw === "plugins" ? "plugin" : raw;
    const cmd = slashCommands.find((c) => c.name.toLowerCase() === canonical);
    return cmd && cmd.subcommands.length > 0 ? cmd : null;
  }, [subSlashCmd, slashCommands]);
  const slashQuery = topSlashMatch ? topSlashMatch[1] : slashParent && subSlashMatch ? subSlashMatch[2] : null;
  const [slashDismissedAt, setSlashDismissedAt] = useState<string | null>(null);
  const [slashIndex, setSlashIndex] = useState(0);
  const slashOpen = slashQuery !== null && agent !== undefined && !isGroup && slashDismissedAt !== value;
  const slashSource = useMemo<SlashCommand[]>(() => {
    if (!slashParent) return slashCommands;
    return slashParent.subcommands.map((s) => ({
      name: s.name,
      description: s.description,
      argumentHint: s.argumentHint,
      kind: "command",
      subcommands: [],
    }));
  }, [slashParent, slashCommands]);
  const slashFiltered = useMemo(
    () => (slashOpen ? rankCommands(slashSource, slashQuery ?? "") : EMPTY_COMMANDS),
    [slashOpen, slashSource, slashQuery],
  );
  const slashActivePrefix = !isGroup && (topSlashMatch !== null || subSlashMatch !== null);
  useEffect(() => {
    if (slashActivePrefix && agent) useSlash.getState().load(agent, cwd, device);
  }, [slashActivePrefix, agent, cwd, device]);
  useEffect(() => setSlashIndex(0), [slashQuery, slashParent?.name]);

  // Stable: the menu rows are memoized.
  const slashParentName = slashParent?.name ?? null;
  const pickSlash = useCallback(
    (command: SlashCommand) => {
      pendingCaretEndRef.current = true;
      if (slashParentName) {
        const suffix = command.argumentHint ? " " : "";
        setValue(`/${slashParentName} ${command.name}${suffix}`);
      } else {
        setValue(`/${command.name} `);
      }
      textareaRef.current?.focus();
    },
    [slashParentName],
  );

  const historyRef = useRef<string[] | null>(null);
  const historyProjectRef = useRef<string | null>(projectId);
  const historyIndexRef = useRef(-1);
  const draftRef = useRef("");
  const pendingCaretEndRef = useRef(value.length > 0);
  const fetchingHistoryRef = useRef(false);
  const draftIdRef = useRef(draftId);

  if (historyProjectRef.current !== projectId) {
    historyProjectRef.current = projectId;
    historyRef.current = null;
    historyIndexRef.current = -1;
  }

  useEffect(() => {
    if (draftIdRef.current !== draftId) {
      draftIdRef.current = draftId;
      const saved = useDrafts.getState().drafts[draftId];
      const nextText = saved?.text ?? "";
      pendingCaretEndRef.current = nextText.length > 0;
      setValue(nextText);
      setAttachments(saved?.attachments ?? []);
      return;
    }
    useDrafts.getState().set(draftId, { text: value, attachments });
  }, [draftId, value, attachments]);

  useEffect(
    () =>
      onComposerFill((targetKey, text) => {
        if (targetKey !== draftId) return;
        historyIndexRef.current = -1;
        draftRef.current = "";
        setSlashDismissedAt(null);
        pendingCaretEndRef.current = true;
        setValue(text);
        const el = textareaRef.current;
        if (el) {
          el.focus();
          if (el.value === text) {
            pendingCaretEndRef.current = false;
            const len = text.length;
            el.setSelectionRange(len, len);
          }
        }
      }),
    [draftId],
  );

  useEffect(() => {
    if (!IS_PHONE_APP) textareaRef.current?.focus();
    historyIndexRef.current = -1;
  }, [threadId]);

  const syncHeight = useCallback(() => {
    const el = textareaRef.current;
    if (!el || resizeDragRef.current?.moved) return;
    const manual = IS_PHONE_APP ? null : useLayout.getState().composerHeight;
    if (manual !== null) {
      const next = `${Math.min(manual, composerMaxHeight())}px`;
      if (el.style.height !== next) el.style.height = next;
      if (el.style.overflowY !== "") el.style.overflowY = "";
      return;
    }
    // Fast path: when already at single-line height and the text still fits on one line, avoid toggling
    // `height = "auto"` on every keystroke (which forced a synchronous layout reflow on the whole chat).
    const singleH = singleLineHeightRef.current;
    if (singleH > 0 && !el.value.includes("\n") && el.style.height === `${singleH}px` && el.scrollHeight <= singleH + 1) {
      return;
    }
    const prevScrollTop = el.scrollTop;
    el.style.height = "auto";
    const maxAuto = Math.min(COMPOSER_AUTO_MAX_HEIGHT, composerMaxHeight());
    const scrollH = el.scrollHeight;
    if (!el.value.includes("\n") && el.value.length === 0 && scrollH > 0) {
      singleLineHeightRef.current = scrollH;
    }
    const overflows = scrollH > maxAuto;
    el.style.height = `${Math.min(scrollH, maxAuto)}px`;
    const nextOverflow = overflows ? "auto" : "hidden";
    if (el.style.overflowY !== nextOverflow) el.style.overflowY = nextOverflow;
    if (overflows) {
      el.scrollTop = prevScrollTop;
    }
  }, []);

  useLayoutEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    syncHeight();
    if (pendingCaretEndRef.current) {
      pendingCaretEndRef.current = false;
      const len = el.value.length;
      el.setSelectionRange(len, len);
    }
  }, [value, composerHeight, syncHeight]);

  // Recompute height when container width changes (line wrapping) or viewport height shrinks.
  // Watch border-box width (ignores the textarea's own scrollbar toggling) and defer to rAF to avoid
  // synchronous ResizeObserver layout loops in WebKitGTK.
  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    let lastWidth = Math.round(el.offsetWidth);
    let raf: number | null = null;
    const scheduleSync = () => {
      if (raf !== null) return;
      raf = requestAnimationFrame(() => {
        raf = null;
        syncHeight();
      });
    };
    const ro = new ResizeObserver((entries) => {
      const inline = entries[0]?.borderBoxSize?.[0]?.inlineSize;
      const width = Math.round(inline ?? el.offsetWidth);
      if (width !== lastWidth) {
        lastWidth = width;
        scheduleSync();
      }
    });
    ro.observe(el, { box: "border-box" });
    window.addEventListener("resize", scheduleSync);
    return () => {
      ro.disconnect();
      window.removeEventListener("resize", scheduleSync);
      if (raf !== null) cancelAnimationFrame(raf);
    };
  }, [syncHeight]);

  useEffect(() => {
    return () => {
      const d = resizeDragRef.current;
      resizeDragRef.current = null;
      if (!d) return;
      d.cleanup();
      if (d.raf !== null) cancelAnimationFrame(d.raf);
    };
  }, []);

  const applyResizePreview = useCallback((deltaY: number) => {
    const guide = resizePreviewRef.current;
    if (guide) guide.style.transform = `translate3d(0, ${deltaY}px, 0)`;
  }, []);

  const setResizePreviewNode = useCallback((node: HTMLDivElement | null) => {
    resizePreviewRef.current = node;
    const d = resizeDragRef.current;
    if (node && d && d.next !== null) {
      node.style.transform = `translate3d(0, ${d.height - d.next}px, 0)`;
    }
  }, []);

  // Use window pointer listeners (instead of setPointerCapture on a moving sticky button) and a
  // lightweight cursor overlay (instead of `:root[data-composer-resizing] *`, which forces WebKitGTK
  // to recalculate styles on the entire DOM). On Linux, move a lightweight guide line with transform
  // during drag and commit the textarea height once on pointerup to avoid continuous sticky/flex
  // reflow freezes in WebKitGTK (issue #34).
  const onResizePointerDown = (e: PointerEvent<HTMLButtonElement>) => {
    if (e.button !== 0 || resizeDragRef.current) return;
    const el = textareaRef.current;
    if (!el) return;
    e.preventDefault();
    const pointerId = e.pointerId;
    const startHeight = el.getBoundingClientRect().height;
    const maxHeight = composerMaxHeight();

    const finish = (commit: boolean) => {
      const d = resizeDragRef.current;
      if (!d) return;
      resizeDragRef.current = null;
      d.cleanup();
      if (d.raf !== null) cancelAnimationFrame(d.raf);
      if (!d.moved) return;
      setResizing(false);
      if (!commit) {
        syncHeight();
        return;
      }
      // Dragging back down to the single-line minimum restores automatic sizing.
      const committed = d.next !== null && d.next <= COMPOSER_MIN_HEIGHT ? null : d.next;
      useLayout.getState().setComposerHeight(committed);
      useLayout.getState().saveComposerHeight();
      // Always resync in case a pending rAF was cancelled or the committed height matched the previous store value.
      syncHeight();
    };

    const onMove = (ev: globalThis.PointerEvent) => {
      const d = resizeDragRef.current;
      if (!d || ev.pointerId !== d.pointerId) return;
      const dy = d.y - ev.clientY;
      if (!d.moved && Math.abs(dy) < RESIZE_DRAG_THRESHOLD) return;
      if (!d.moved) {
        d.moved = true;
        setResizing(true);
      }
      const clamped = Math.round(Math.min(d.maxHeight, Math.max(COMPOSER_MIN_HEIGHT, d.height + dy)));
      if (clamped === d.next) return;
      d.next = clamped;
      if (d.raf !== null) return;
      d.raf = requestAnimationFrame(() => {
        d.raf = null;
        if (d.next === null) return;
        if (IS_LINUX) {
          applyResizePreview(d.height - d.next);
          return;
        }
        const target = textareaRef.current;
        if (!target) return;
        target.style.height = `${d.next}px`;
        if (target.style.overflowY !== "") target.style.overflowY = "";
      });
    };

    const onUp = (ev: globalThis.PointerEvent) => {
      if (ev.pointerId === pointerId) finish(true);
    };
    const onCancel = (ev: globalThis.PointerEvent) => {
      if (ev.pointerId === pointerId) finish(false);
    };
    const onBlur = () => finish(true);

    const cleanup = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
      window.removeEventListener("blur", onBlur);
    };

    resizeDragRef.current = {
      pointerId,
      y: e.clientY,
      height: startHeight,
      maxHeight,
      moved: false,
      next: null,
      raf: null,
      cleanup,
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
    window.addEventListener("blur", onBlur);
  };

  const onResizeReset = () => {
    useLayout.getState().setComposerHeight(null);
    useLayout.getState().saveComposerHeight();
  };

  const onResizeKeyDown = (e: KeyboardEvent<HTMLButtonElement>) => {
    const el = textareaRef.current;
    if (!el) return;
    if (e.key === "ArrowUp" || e.key === "ArrowDown") {
      e.preventDefault();
      const base = useLayout.getState().composerHeight ?? el.getBoundingClientRect().height;
      const next = base + (e.key === "ArrowUp" ? 24 : -24);
      useLayout.getState().setComposerHeight(next <= COMPOSER_MIN_HEIGHT ? null : next);
      useLayout.getState().saveComposerHeight();
    } else if (e.key === "Home" || e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      onResizeReset();
    }
  };

  const canSend = (value.trim().length > 0 || attachments.length > 0) && importing === 0 && !submitting;

  const sendCurrent = async () => {
    const trimmed = value.trim();
    if (!canSend || submittingRef.current) return;

    submittingRef.current = true;
    setSubmitting(true);
    const targetKey = draftId;
    const previous = value;
    const sentAttachments = attachments;
    setValue("");
    setAttachments([]);
    useDrafts.getState().clear(targetKey);
    historyIndexRef.current = -1;
    draftRef.current = "";
    onSent();

    try {
      const ok = submit
        ? await submit(trimmed, sentAttachments)
        : threadId
          ? await useChat.getState().send(threadId, trimmed, sentAttachments)
          : false;
      if (!ok) {
        const existing = useDrafts.getState().drafts[targetKey];
        if (!existing || (existing.text === "" && existing.attachments.length === 0)) {
          useDrafts.getState().set(targetKey, { text: previous, attachments: sentAttachments });
        }
        setValue((current) => (current === "" ? previous : current));
        setAttachments((current) => (current.length === 0 ? sentAttachments : current));
        return;
      }

      if (trimmed && historyRef.current !== null && historyRef.current[0] !== trimmed) {
        historyRef.current = [trimmed, ...historyRef.current];
      }
    } finally {
      submittingRef.current = false;
      setSubmitting(false);
    }
  };

  /** Run an import, showing `count` skeleton tiles meanwhile. */
  const addAttachments = useCallback(async (count: number, load: () => Promise<Attachment[]>) => {
    setImporting((n) => n + count);
    try {
      const added = await load();
      setAttachments((current) => [...current, ...added]);
    } catch (err) {
      toast({ tone: "danger", title: t("chat.attachmentRejected"), description: ipcErrorMessage(err) });
    } finally {
      setImporting((n) => Math.max(0, n - count));
      if (!IS_PHONE_APP) textareaRef.current?.focus();
    }
  }, []);

  // Native OS file drag & drop over the webview: only the visible composer reacts (and never behind a dialog).
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    const isVisible = () => {
      const el = composerAreaRef.current;
      if (!el || el.getClientRects().length === 0) return false;
      if (document.querySelector('[role="dialog"]')) return false;
      return true;
    };
    void events
      .onFileDrop((e) => {
        if (disposed) return;
        if (e.kind === "leave") {
          setDragging(false);
          return;
        }
        if (!isVisible()) {
          setDragging(false);
          return;
        }
        if (e.kind === "enter" || e.kind === "over") {
          setDragging(true);
          return;
        }
        if (e.kind === "drop") {
          setDragging(false);
          if (e.paths.length > 0) {
            void addAttachments(e.paths.length, () => ipc.importAttachments(e.paths));
          }
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => undefined);
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [addAttachments]);

  // Files and images pasted while the backend reads the clipboard (WebKitGTK versions where the page's paste
  // crashes, see lib/pasteGuard.ts): same paths as a drop and as a pasted screenshot.
  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    const onPasted = (e: Event) => {
      const pasted = (e as CustomEvent<PastedAttachments>).detail;
      if (pasted.kind === "files") {
        void addAttachments(pasted.paths.length, () => ipc.importAttachments(pasted.paths));
      } else {
        const name = pastedName(new File([], "image.png", { type: pasted.mime }));
        void addAttachments(1, async () => [await ipc.pasteAttachment(name, pasted.mime, pasted.data)]);
      }
    };
    el.addEventListener(PASTE_ATTACHMENTS_EVENT, onPasted);
    return () => el.removeEventListener(PASTE_ATTACHMENTS_EVENT, onPasted);
  }, [addAttachments]);

  const pickFiles = async () => {
    let paths: string[];
    try {
      paths = await ipc.pickFiles();
    } catch (err) {
      toast({ tone: "danger", title: t("chat.pickFailed"), description: ipcErrorMessage(err) });
      return;
    }
    if (paths.length > 0) void addAttachments(paths.length, () => ipc.importAttachments(paths));
  };

  // Pasted images (screenshots) and files copied from the explorer become attachments; text pastes normally.
  const onPaste = (e: ClipboardEvent<HTMLTextAreaElement>) => {
    const files =
      e.clipboardData.files.length > 0
        ? Array.from(e.clipboardData.files)
        : Array.from(e.clipboardData.items)
            .filter((item) => item.kind === "file")
            .map((item) => item.getAsFile())
            .filter((file): file is File => file !== null);
    if (files.length === 0) return;
    e.preventDefault();
    void addAttachments(files.length, () =>
      Promise.all(
        files.map(async (file) =>
          ipc.pasteAttachment(pastedName(file), file.type, toBase64(await file.arrayBuffer())),
        ),
      ),
    );
  };

  const removeAttachment = (id: string) => setAttachments((current) => current.filter((a) => a.id !== id));

  const recallOlder = async () => {
    if (historyRef.current === null) {
      if (fetchingHistoryRef.current) return;
      fetchingHistoryRef.current = true;
      const requestedProject = projectId;
      try {
        const fetched = await ipc.promptHistory(requestedProject);
        if (historyProjectRef.current !== requestedProject) return;
        historyRef.current = fetched;
      } catch {
        if (historyProjectRef.current !== requestedProject) return;
        historyRef.current = [];
      } finally {
        fetchingHistoryRef.current = false;
      }
    }

    const list = historyRef.current;
    if (!list || list.length === 0) return;
    const nextIdx = historyIndexRef.current + 1;
    const entry = list[nextIdx];
    if (entry === undefined) return;

    if (historyIndexRef.current === -1) {
      draftRef.current = value;
    }
    historyIndexRef.current = nextIdx;
    pendingCaretEndRef.current = true;
    setValue(entry);
  };

  const recallNewer = () => {
    if (historyIndexRef.current < 0) return;
    const nextIdx = historyIndexRef.current - 1;
    historyIndexRef.current = nextIdx;
    pendingCaretEndRef.current = true;
    if (nextIdx < 0) {
      setValue(draftRef.current);
    } else {
      setValue(historyRef.current?.[nextIdx] ?? "");
    }
  };

  const onChange = (e: ChangeEvent<HTMLTextAreaElement>) => {
    historyIndexRef.current = -1;
    setValue(e.target.value);
    setCaret(e.target.selectionStart);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    const el = e.currentTarget;
    const mod = e.ctrlKey || e.metaKey;

    // Markdown: Ctrl+B bold, Ctrl+I italic, Ctrl+E inline code (block over several lines), Ctrl+Maj+X strikethrough.
    // Handled here, the event doesn't reach the window shortcuts (Ctrl+B = sidebar elsewhere).
    if (mod && !e.altKey && !e.nativeEvent.isComposing) {
      const key = e.key.toLowerCase();
      const marker = (e.shiftKey ? SHIFT_MARKDOWN_KEYS : MARKDOWN_KEYS)[key];
      if (marker) {
        e.preventDefault();
        e.stopPropagation();
        applyEdit(el, toggleWrap(el.value, el.selectionStart, el.selectionEnd, marker));
        return;
      }
      // Ctrl+Entrée always sends (even inside an open code block).
      if (key === "enter" && !e.shiftKey) {
        e.preventDefault();
        if (canSend) void sendCurrent();
        return;
      }
    }

    if (mentionOpen) {
      const option = mentionOptions[mentionIndex];
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setMentionDismissedAt(value);
        return;
      }
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const n = mentionOptions.length;
        setMentionIndex((i) => (e.key === "ArrowDown" ? (i + 1) % n : (i - 1 + n) % n));
        return;
      }
      if (option && ((e.key === "Tab" && !e.shiftKey) || (e.key === "Enter" && !e.shiftKey))) {
        e.preventDefault();
        pickMention(option);
        return;
      }
    }

    if (slashOpen) {
      const active = slashFiltered[slashIndex];
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation(); // Échap closes the menu, it must not stop the agent
        setSlashDismissedAt(value);
        return;
      }
      if (active && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
        e.preventDefault();
        const n = slashFiltered.length;
        setSlashIndex((i) => (e.key === "ArrowDown" ? (i + 1) % n : (i - 1 + n) % n));
        return;
      }
      // Tab completes; Entrée completes too, unless the command (or subcommand) is already fully typed (then it sends).
      const exactMatch = slashParentName ? value === `/${slashParentName} ${active?.name}` : value === `/${active?.name}`;
      if (active && (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey && !exactMatch))) {
        e.preventDefault();
        pickSlash(active);
        return;
      }
    }
    // Maj+Tab: Exécuter ⇄ Planifier (as in Claude Code).
    if (e.key === "Tab" && e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey) {
      e.preventDefault();
      window.dispatchEvent(new Event(TOGGLE_PLAN_EVENT));
      return;
    }
    if (e.key === "Enter" && !e.nativeEvent.isComposing && !mod) {
      if (e.shiftKey) {
        // Maj+Entrée in a list / quote: the next line starts with the next marker.
        const edit = continueBlock(el.value, el.selectionStart, el.selectionEnd);
        if (edit) {
          e.preventDefault();
          applyEdit(el, edit);
        }
        return;
      }
      // Inside a code block that isn't closed yet, Entrée is a new line (Ctrl+Entrée sends anyway).
      if (caretInOpenFence(el.value, el.selectionStart)) return;
      e.preventDefault();
      if (canSend) {
        void sendCurrent();
      }
      return;
    }

    if (e.key === "ArrowUp") {
      const onFirstLine =
        value.length === 0 ||
        (el.selectionStart === el.selectionEnd &&
          (el.selectionStart === 0 || value.lastIndexOf("\n", el.selectionStart - 1) === -1));
      if (onFirstLine) {
        e.preventDefault();
        void recallOlder();
      }
      return;
    }

    if (e.key === "ArrowDown" && historyIndexRef.current >= 0) {
      const onLastLine =
        el.selectionStart === el.selectionEnd && value.indexOf("\n", el.selectionStart) === -1;
      if (onLastLine) {
        e.preventDefault();
        recallNewer();
      }
    }
  };

  const fitRef = useFitLevel();
  const leadingControls = (
    <>
      <InputGroupButton
        variant="ghost"
        size="icon-sm"
        className="size-7 shrink-0 rounded-full text-muted-foreground hover:text-foreground"
        aria-label={t("chat.attachFiles")}
        title={t("chat.attachFilesHint")}
        onClick={() => void pickFiles()}
      >
        <Paperclip />
      </InputGroupButton>
      {toolbar ?? (threadId ? <ThreadSettingsBar threadId={threadId} /> : null)}
    </>
  );

  return (
    // Opaque from the input card down: the chat never shows through it. Only a short fade above it.
    <div
      ref={barRef}
      data-surface="bar"
      className={cn(
        "sticky bottom-0 z-10 -mx-4 bg-background px-4 md:-mx-6 md:px-6",
        IS_PHONE_APP ? "px-3 pb-2.5 pt-1.5" : "pb-4 pt-2",
      )}
    >
      <div
        aria-hidden
        data-surface="bar-fade"
        className="pointer-events-none absolute inset-x-0 bottom-full h-6 bg-linear-to-t from-background to-transparent"
      />
      <div className={cn("mx-auto w-full max-w-3xl", timelineGutter && "sm:pl-10")}>
        <div ref={composerAreaRef} className="relative">
          {slashOpen && agent && (
            <div className="absolute inset-x-0 bottom-full z-20 mb-2">
              <SlashMenu
                commands={slashFiltered}
                query={slashQuery ?? ""}
                activeIndex={slashIndex}
                loading={slashEntry?.loading ?? true}
                providerLabel={AGENTS[agent].label}
                parentCommand={slashParentName}
                onPick={pickSlash}
                onHover={setSlashIndex}
              />
            </div>
          )}
          {mentionOpen && (
            <div className="absolute inset-x-0 bottom-full z-20 mb-2">
              <MentionMenu
                options={mentionOptions}
                activeIndex={mentionIndex}
                onPick={pickMention}
                onHover={setMentionIndex}
              />
            </div>
          )}
          {showPill && (
            <div className="absolute -top-10 left-1/2 -translate-x-1/2">
              <NewMessagesPill onClick={onPillClick} />
            </div>
          )}
          {stopConfirm && active && threadId && (
            <div className="pointer-events-none absolute right-0 bottom-full z-20 mb-2">
              <span
                role="status"
                aria-live="polite"
                className="inline-flex items-center rounded-lg border bg-popover px-2.5 py-1 text-xs font-medium text-foreground shadow-sm animate-in fade-in-0 duration-150"
              >
                {t("chat.escAgainToStop")}
              </span>
            </div>
          )}
          <TaskPlanBar threadId={threadId} active={active} />
          {above}
          {/* `has-disabled` reset: the only control ever disabled in here is the send button (empty prompt), which
              must not dim the whole card nor make it see-through (the chat then read through it). */}
          <InputGroup
            className="rounded-xl bg-card shadow-sm transition-[border-color,box-shadow,background-color] duration-200 ease-snappy dark:bg-card has-disabled:bg-card has-disabled:opacity-100 dark:has-disabled:bg-card"
          >
            {!IS_PHONE_APP &&
              resizing &&
              createPortal(<div aria-hidden className="fixed inset-0 z-50 cursor-ns-resize select-none" />, document.body)}
            {!IS_PHONE_APP && resizing && IS_LINUX && (
              <div
                ref={setResizePreviewNode}
                aria-hidden
                className="pointer-events-none absolute inset-x-3 -top-px z-50 flex items-center justify-center"
              >
                <span className="h-0.5 w-full rounded-full bg-ring/70" />
                <span className="absolute h-1 w-9 rounded-full bg-ring" />
              </div>
            )}
            {!IS_PHONE_APP && (
              <button
                type="button"
                aria-label={t("chat.resizeComposer")}
                title={t("chat.resizeComposerHint")}
                onPointerDown={onResizePointerDown}
                onDoubleClick={onResizeReset}
                onKeyDown={onResizeKeyDown}
                className="group/resize absolute inset-x-4 -top-1.5 z-10 flex h-3 touch-none cursor-ns-resize items-center justify-center rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring"
              >
                <span
                  aria-hidden
                  className={cn(
                    "h-1 w-9 rounded-full transition-colors duration-150",
                    resizing ? "bg-ring" : "bg-muted-foreground/25 group-hover/resize:bg-muted-foreground/60",
                  )}
                />
              </button>
            )}
            {(attachments.length > 0 || importing > 0) && (
              <InputGroupAddon align="block-start" className="p-0">
                <AttachmentTray items={attachments} pending={importing} onRemove={removeAttachment} />
              </InputGroupAddon>
            )}
            <InputGroupTextarea
              ref={textareaRef}
              data-composer
              data-paste-attachments
              rows={1}
              value={value}
              onChange={onChange}
              onKeyDown={onKeyDown}
              onSelect={isGroup ? (e) => setCaret(e.currentTarget.selectionStart) : undefined}
              onPaste={onPaste}
              aria-expanded={slashOpen || mentionOpen}
              aria-controls={slashOpen ? "slash-menu-listbox" : mentionOpen ? "mention-menu-listbox" : undefined}
              aria-activedescendant={
                slashOpen && slashFiltered.length > 0
                  ? `slash-option-${slashIndex}`
                  : mentionOpen
                    ? `mention-option-${mentionIndex}`
                    : undefined
              }
              aria-label={t("chat.messageAria")}
              placeholder={
                placeholder ?? t(IS_PHONE_APP ? "chat.composerPlaceholderMobile" : "chat.composerPlaceholder")
              }
              className="min-h-0 max-h-[60vh] flex-none overflow-y-auto px-3.5 pt-3 text-sm leading-6 field-sizing-fixed"
            />
            <InputGroupAddon
              align="block-end"
              className={IS_PHONE_APP ? "flex-wrap items-center gap-x-1 gap-y-1.5" : undefined}
            >
              {IS_PHONE_APP ? (
                leadingControls
              ) : (
                // Always one line: the settings turn into icons when the row gets narrow.
                <div
                  ref={fitRef}
                  className="flex min-w-0 flex-1 items-center gap-1 data-[fit~='6']:overflow-x-auto data-[fit~='6']:[scrollbar-width:none]"
                >
                  {leadingControls}
                </div>
              )}
              <div className="ml-auto flex shrink-0 items-center gap-1.5">
                {threadId && <ComposerContextMeter threadId={threadId} />}
                {!IS_PHONE_APP && threadId && <ComposerContextIndicator threadId={threadId} />}
                {active && threadId && (
                  <InputGroupButton
                    variant="outline"
                    size="icon-sm"
                    className={cn(
                      "size-7 rounded-full animate-in fade-in-0 zoom-in-75 duration-150",
                      stopConfirm && "border-destructive/60 text-destructive",
                    )}
                    aria-label={t("chat.stopAgent")}
                    title={t("chat.stop")}
                    onClick={() => threadId && void useChat.getState().stop(threadId)}
                  >
                    <Square className="size-3.5 fill-current" />
                  </InputGroupButton>
                )}
                <InputGroupButton
                  variant="default"
                  size="icon-sm"
                  className="size-7 rounded-full active:scale-95"
                  aria-label={t("chat.send")}
                  disabled={!canSend}
                  onClick={() => void sendCurrent()}
                >
                  <ArrowUp />
                </InputGroupButton>
              </div>
            </InputGroupAddon>
          </InputGroup>
          {dragging && (
            <div
              role="status"
              aria-live="polite"
              className="pointer-events-none absolute inset-0 z-30 flex items-center justify-center gap-2 rounded-xl border-2 border-dashed border-primary/50 bg-background/80 text-sm font-medium text-foreground transition-opacity duration-150"
            >
              <Paperclip className="size-4 shrink-0" aria-hidden />
              <span>{t("chat.dropToAttach")}</span>
            </div>
          )}
        </div>
      </div>
    </div>
  );
});
