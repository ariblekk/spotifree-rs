import { Button } from "@/components/ui/button";
import { RefreshCw } from "lucide-react";
import type { AdminView } from "./AdminSidebar";

interface Props {
  view: AdminView;
  busy: boolean;
  onRefresh: () => void;
}

export default function AdminSiteHeader({ view, busy, onRefresh }: Props) {
  return (
    <header className="flex min-h-20 flex-wrap items-center justify-between gap-3 border-b px-5 py-4 lg:px-10">
      <p className="text-lg font-semibold text-foreground">{view === "overview" ? "Overview" : view === "editor" ? "Lyrics editor" : "Distribute"}</p>
      <div className="flex items-center gap-4"><span role="status" className="text-xs text-muted-foreground">{busy ? "Working…" : "Admin session active"}</span><Button variant="outline" size="sm" disabled={busy} onClick={onRefresh}><RefreshCw data-icon="inline-start" />Refresh</Button></div>
    </header>
  );
}
