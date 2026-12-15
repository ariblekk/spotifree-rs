import { Button } from "@/components/ui/button";
import { ArrowUpRight, FileMusic, LayoutDashboard, LogOut } from "lucide-react";

export type AdminView = "overview" | "distribute" | "editor";

interface Props {
  view: AdminView;
  busy: boolean;
  onNavigate: (view: AdminView) => void;
  onLogout: () => void;
}

export default function AdminSidebar({ view, busy, onNavigate, onLogout }: Props) {
  return (
    <aside className="flex flex-col border-b bg-sidebar text-sidebar-foreground md:sticky md:top-0 md:h-svh md:border-r md:border-b-0">
      <a href="/admin" className="flex items-center gap-3 px-6 py-7 text-xl font-bold tracking-tight"><img src="/logo.webp" alt="blexsy" width={40} height={40} className="size-10 shrink-0 rounded-lg object-contain" /><span className="text-xs font-normal text-muted-foreground">STUDIO</span></a>
      <p className="hidden px-6 pb-3 font-mono text-[10px] uppercase tracking-[0.2em] text-muted-foreground md:block">Workspace</p>
      <nav aria-label="Admin workspace" className="flex gap-1 px-3 pb-3 md:flex-col">
        {([ ["overview", "Overview", LayoutDashboard], ["distribute", "Distribute", FileMusic] ] as const).map(([key, label, Icon]) =>
          <Button key={key} variant={view === key || (key === "distribute" && view === "editor") ? "secondary" : "ghost"} className="h-auto flex-1 flex-col py-3 text-xs sm:flex-row sm:justify-start sm:text-sm md:flex-none" aria-current={view === key || (key === "distribute" && view === "editor") ? "page" : undefined} onClick={() => onNavigate(key)}>
            <Icon data-icon="inline-start" /><span>{label}</span>
          </Button>)}
      </nav>
      <div className="hidden flex-1 md:block" />
      <div className="flex items-center justify-between gap-2 border-t p-3 md:flex-col md:items-stretch">
        <a href="/" className="flex items-center gap-2 px-3 py-2 text-sm text-muted-foreground hover:text-foreground"><ArrowUpRight className="size-4" aria-hidden="true" /> Open Spotifree</a>
        <Button variant="ghost" className="justify-start" disabled={busy} onClick={onLogout}><LogOut data-icon="inline-start" />Log out</Button>
      </div>
      <div className="hidden items-center gap-3 border-t px-6 py-5 md:flex"><span className="flex size-8 items-center justify-center bg-primary text-xs font-bold text-primary-foreground">B</span><div><p className="text-sm font-medium">Administrator</p><p className="text-xs text-muted-foreground">Private workspace</p></div></div>
    </aside>
  );
}
