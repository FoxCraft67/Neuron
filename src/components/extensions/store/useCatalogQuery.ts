import { useCallback, useEffect, useRef, useState } from "react";
import type { AgentKind } from "@/bindings/AgentKind";
import type { CatalogMarketplace } from "@/bindings/CatalogMarketplace";
import type { CatalogPlugin } from "@/bindings/CatalogPlugin";
import type { CatalogSort } from "@/bindings/CatalogSort";
import { ipc, ipcErrorMessage } from "@/lib/ipc";

const PAGE_SIZE = 30;
/** While a catalog is still being read by its CLI (Codex: 1-2 min cold), search again at this pace. */
const PENDING_POLL_MS = 5000;

export interface UseCatalogQueryParams {
  agent: AgentKind | null;
  query: string;
  marketplace: string | null;
  sort: CatalogSort;
  hideInstalled: boolean;
}

export interface CatalogQueryResult {
  items: CatalogPlugin[];
  total: number;
  marketplaces: CatalogMarketplace[];
  warnings: string[];
  /** Agents whose catalog is still being read in the background. */
  pendingAgents: AgentKind[];
  loading: boolean;
  loadingMore: boolean;
  error: string | null;
  loadMore: () => void;
  reload: (refresh: boolean) => void;
}

function pluginKey(p: CatalogPlugin): string {
  return `${p.agent}:${p.id}`;
}

/** Server-side paginated plugin catalog query with stale-response protection. */
export function useCatalogQuery({
  agent,
  query,
  marketplace,
  sort,
  hideInstalled,
}: UseCatalogQueryParams): CatalogQueryResult {
  const [items, setItems] = useState<CatalogPlugin[]>([]);
  const [total, setTotal] = useState(0);
  const [marketplaces, setMarketplaces] = useState<CatalogMarketplace[]>([]);
  const [warnings, setWarnings] = useState<string[]>([]);
  const [pendingAgents, setPendingAgents] = useState<AgentKind[]>([]);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const reqIdRef = useRef(0);
  const itemsRef = useRef<CatalogPlugin[]>([]);
  const totalRef = useRef(0);
  const busyRef = useRef(false);

  itemsRef.current = items;
  totalRef.current = total;
  busyRef.current = loading || loadingMore;

  const fetchFirstPage = useCallback(
    (refresh: boolean, silent = false) => {
      const reqId = ++reqIdRef.current;
      if (!silent) setLoading(true);
      setLoadingMore(false);
      setError(null);
      const limit = silent ? Math.max(PAGE_SIZE, itemsRef.current.length) : PAGE_SIZE;

      void ipc
        .searchPluginCatalog({
          agent,
          query,
          marketplace,
          sort,
          offset: 0,
          limit,
          hideInstalled,
          refresh,
        })
        .then((page) => {
          if (reqId !== reqIdRef.current) return;
          setItems(page.items);
          setTotal(page.total);
          setMarketplaces(page.marketplaces);
          setWarnings(page.warnings);
          setPendingAgents(page.loading);
          setLoading(false);
          setError(null);
        })
        .catch((err: unknown) => {
          if (reqId !== reqIdRef.current) return;
          setLoading(false);
          setError(ipcErrorMessage(err));
        });
    },
    [agent, query, marketplace, sort, hideInstalled],
  );

  useEffect(() => {
    fetchFirstPage(false);
    return () => {
      reqIdRef.current += 1;
    };
  }, [fetchFirstPage]);

  // Silent refresh preserving current pagination depth until every catalog has been read.
  useEffect(() => {
    if (pendingAgents.length === 0) return;
    const timer = setTimeout(() => {
      if (!busyRef.current) fetchFirstPage(false, true);
    }, PENDING_POLL_MS);
    return () => clearTimeout(timer);
  }, [pendingAgents, loadingMore, fetchFirstPage]);

  const reload = useCallback(
    (refresh: boolean) => {
      fetchFirstPage(refresh);
    },
    [fetchFirstPage],
  );

  const loadMore = useCallback(() => {
    if (busyRef.current) return;
    const offset = itemsRef.current.length;
    if (offset >= totalRef.current) return;

    const reqId = ++reqIdRef.current;
    setLoadingMore(true);
    setError(null);

    void ipc
      .searchPluginCatalog({
        agent,
        query,
        marketplace,
        sort,
        offset,
        limit: PAGE_SIZE,
        hideInstalled,
        refresh: false,
      })
      .then((page) => {
        if (reqId !== reqIdRef.current) return;
        setItems((prev) => {
          const seen = new Set(prev.map(pluginKey));
          const merged = [...prev];
          for (const item of page.items) {
            const k = pluginKey(item);
            if (!seen.has(k)) {
              seen.add(k);
              merged.push(item);
            }
          }
          return merged;
        });
        setTotal(page.total);
        setMarketplaces(page.marketplaces);
        setWarnings(page.warnings);
        setLoadingMore(false);
      })
      .catch((err: unknown) => {
        if (reqId !== reqIdRef.current) return;
        setLoadingMore(false);
        setError(ipcErrorMessage(err));
      });
  }, [agent, query, marketplace, sort, hideInstalled]);

  return {
    items,
    total,
    marketplaces,
    warnings,
    pendingAgents,
    loading,
    loadingMore,
    error,
    loadMore,
    reload,
  };
}
