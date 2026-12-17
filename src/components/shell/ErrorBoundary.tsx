import { Component, type ErrorInfo, type ReactNode } from "react";
import { t } from "@/i18n";
import { ipc } from "@/lib/ipc";

interface Props {
  children: ReactNode;
  /** Compact fallback for scoped regions (active view / LiveDock) so the shell stays usable. */
  compact?: boolean;
  /** Optional reset handler (e.g. navigate back or clear local error without reloading the whole app). */
  onReset?: () => void;
}

interface State {
  error: Error | null;
}

/** Last line of defence: show the error instead of an empty window, and log it to the backend. */
export class ErrorBoundary extends Component<Props, State> {
  override state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  override componentDidCatch(error: Error, info: ErrorInfo): void {
    void ipc.log("error", `React render error: ${error.message}\n${error.stack ?? ""}\n${info.componentStack ?? ""}`);
  }

  private reset = () => {
    this.setState({ error: null });
    this.props.onReset?.();
  };

  override render() {
    const { error } = this.state;
    if (!error) return this.props.children;
    if (this.props.compact) {
      return (
        <div className="flex h-full min-h-32 items-center justify-center p-4">
          <div className="flex max-w-lg flex-col gap-3 rounded-xl border bg-card p-4 text-card-foreground">
            <h2 className="text-sm font-semibold">{t("shell.renderErrorTitle")}</h2>
            <pre className="max-h-40 overflow-auto rounded-md bg-muted p-2 font-mono text-[11px] whitespace-pre-wrap text-destructive">
              {error.message}
            </pre>
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={this.reset}
                className="cursor-pointer rounded-md bg-primary px-3 py-1.5 text-xs font-medium text-primary-foreground outline-none transition-colors duration-150 hover:bg-primary/85 focus-visible:ring-2 focus-visible:ring-ring/50"
              >
                {t("common.retry")}
              </button>
              <button
                type="button"
                onClick={() => window.location.reload()}
                className="cursor-pointer rounded-md border px-3 py-1.5 text-xs font-medium text-foreground outline-none transition-colors duration-150 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring/50"
              >
                {t("shell.reload")}
              </button>
            </div>
          </div>
        </div>
      );
    }
    return (
      <main className="flex h-full items-center justify-center p-8">
        <div className="flex max-w-2xl flex-col gap-4 rounded-xl border bg-card p-6 text-card-foreground">
          <h1 className="text-lg font-semibold">{t("shell.renderErrorTitle")}</h1>
          <pre className="max-h-[50vh] overflow-auto rounded-md bg-muted p-3 font-mono text-xs whitespace-pre-wrap text-destructive">
            {error.message}
            {"\n\n"}
            {error.stack}
          </pre>
          <button
            type="button"
            onClick={() => window.location.reload()}
            className="cursor-pointer self-start rounded-md bg-primary px-4 py-2 text-sm font-medium text-primary-foreground outline-none transition-colors duration-150 hover:bg-primary/85 focus-visible:ring-2 focus-visible:ring-ring/50"
          >
            {t("shell.reload")}
          </button>
        </div>
      </main>
    );
  }
}
