import { createContext } from "react";
import type { MentionTarget } from "@/lib/group";

/** Who can be mentioned in the texts below (group chats): their `@Name` are highlighted. */
export const MentionContext = createContext<readonly MentionTarget[] | null>(null);
