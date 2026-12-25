import type { ComponentProps } from "react";
import { ChevronDown, type LucideIcon } from "lucide-react";
import { cn } from "cn";

interface LaunchTileProps extends Omit<ComponentProps<"button">, "value"> {
  icon: LucideIcon;
  label: string;
  value: string;
  /** Opens a menu: shows the arrow. */
  menu?: boolean;
}

/** Large setting of the new chat page (device, folder…): icon, small label, current value. Usable as a trigger. */
export function LaunchTile({ icon: Icon, label, value, menu, className, ...props }: LaunchTileProps) {
  return (
    <button
      type="button"
      className={cn(
        "group flex h-14 min-w-0 flex-1 basis-48 items-center gap-3 rounded-xl border bg-card px-3 text-left transition-colors duration-150 outline-none hover:bg-accent focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 aria-disabled:cursor-default aria-disabled:hover:bg-card data-[state=open]:bg-accent",
        className,
      )}
      {...props}
    >
      <span className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-muted text-muted-foreground">
        <Icon className="size-4" aria-hidden />
      </span>
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="truncate text-xs text-muted-foreground">{label}</span>
        <span className="truncate text-sm font-medium text-foreground">{value}</span>
      </span>
      {menu && (
        <ChevronDown
          className="size-4 shrink-0 text-muted-foreground transition-transform duration-150 group-data-[state=open]:rotate-180"
          aria-hidden
        />
      )}
    </button>
  );
}
