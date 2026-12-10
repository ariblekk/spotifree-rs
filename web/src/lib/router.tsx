import { useCallback, useMemo, useSyncExternalStore } from "react";
import type { AnchorHTMLAttributes, ReactNode } from "react";

/// Stand-in for the react-router-dom APIs these pages used. Astro owns routing
/// now, so navigation is a plain anchor and a full page load, and the query
/// string is the only location state the pages read.
/// ponytail: reload per navigation; swap to a real router only if that shows.

const listeners = new Set<() => void>();

function subscribe(listener: () => void) {
  listeners.add(listener);
  window.addEventListener("popstate", listener);
  return () => {
    listeners.delete(listener);
    window.removeEventListener("popstate", listener);
  };
}

function currentSearch() {
  return typeof window === "undefined" ? "" : window.location.search;
}

type SetParams = (
  next: Record<string, string> | URLSearchParams,
  options?: { replace?: boolean },
) => void;

export function useSearchParams(): [URLSearchParams, SetParams] {
  const search = useSyncExternalStore(subscribe, currentSearch, () => "");
  const params = useMemo(() => new URLSearchParams(search), [search]);

  const setParams = useCallback<SetParams>((next, options) => {
    const query = new URLSearchParams(next).toString();
    const url = `${window.location.pathname}${query ? `?${query}` : ""}${window.location.hash}`;
    const push = options?.replace ? history.replaceState : history.pushState;
    push.call(history, null, "", url);
    for (const listener of listeners) listener();
  }, []);

  return [params, setParams];
}

export function useNavigate() {
  return useCallback((to: string | number) => {
    if (typeof to === "number") history.go(to);
    else window.location.assign(to);
  }, []);
}

interface LinkProps extends AnchorHTMLAttributes<HTMLAnchorElement> {
  to: string;
  replace?: boolean;
  children?: ReactNode;
}

export function Link({ to, replace: _ignored, children, ...rest }: LinkProps) {
  return (
    <a href={to} {...rest}>
      {children}
    </a>
  );
}
