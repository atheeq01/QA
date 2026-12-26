import { useState } from 'react';
import { DropdownMenu } from 'radix-ui';
import { Ellipsis, MessageCircle, PanelLeftClose, PanelLeftOpen, Pencil, Pin, Plus, Search, Trash2 } from 'lucide-react';
import { Button, Input } from '@/components/ui/primitives';

type Chat = { id: string; title?: string; pinned?: boolean; updated_ms?: number };
type Manage = 'rename' | 'pin' | 'delete';

export function ConversationSidebar({ chats, selected, disabled, create, select, manage, clearAll, embedded = false }: {
  chats: Chat[]; selected: string; disabled: boolean; create: () => void;
  select: (id: string) => void; manage: (action: Manage, id: string) => void; clearAll?: () => void; embedded?: boolean;
}) {
  const [collapsed, setCollapsed] = useState(false);
  const [query, setQuery] = useState('');
  const startOfToday = new Date().setHours(0, 0, 0, 0);
  const visible = chats.filter(chat => (chat.title || 'Untitled chat').toLowerCase().includes(query.trim().toLowerCase()))
    .sort((a, b) => (b.updated_ms ?? 0) - (a.updated_ms ?? 0));
  const groups = [
    { label: 'Pinned', items: visible.filter(chat => chat.pinned) },
    { label: 'Today', items: visible.filter(chat => !chat.pinned && (chat.updated_ms ?? 0) >= startOfToday) },
    { label: 'Earlier', items: visible.filter(chat => !chat.pinned && (chat.updated_ms ?? 0) < startOfToday) },
  ];
  const menuItem = 'flex cursor-default select-none items-center gap-2 rounded px-2 py-1.5 text-sm outline-none data-[highlighted]:bg-muted';
  const asideClass = embedded
    ? 'w-full min-w-0 p-1'
    : `self-start rounded-xl border border-border bg-card p-3 md:sticky md:top-3 ${collapsed ? 'md:w-14' : 'md:w-60 xl:w-72'}`;
  return <aside aria-label="Conversations" className={asideClass}>
    <div className="flex items-center justify-between gap-2">
      {!collapsed && <h2 className={embedded ? 'px-1 text-[11px] font-medium text-muted-foreground' : 'text-sm font-semibold'}>Conversations</h2>}
      <Button size="icon" variant="ghost" className="size-7" aria-label={collapsed ? 'Show conversations' : 'Hide conversations'} onClick={() => setCollapsed(!collapsed)}>
        {collapsed ? <PanelLeftOpen className="size-4" /> : <PanelLeftClose className="size-4" />}
      </Button>
    </div>
    {!collapsed && <>
      <div className="mt-2.5 flex gap-1.5">
        <Button variant="outline" className="flex-1" disabled={disabled} onClick={create}><Plus className="size-4" /> New chat</Button>
        {clearAll && chats.length > 0 && (
          <Button variant="ghost" size="icon" className="shrink-0 text-muted-foreground hover:text-destructive" disabled={disabled} onClick={clearAll} title="Clear all chats" aria-label="Clear all chats" data-testid="clear-all-chats-sidebar">
            <Trash2 className="size-4" />
          </Button>
        )}
      </div>
      <div className="relative mt-2.5">
        <Search className="pointer-events-none absolute left-2.5 top-2.5 size-4 text-muted-foreground" />
        <Input aria-label="Search conversations" placeholder="Search conversations…" className="h-9 pl-8 text-sm" value={query} onChange={event => setQuery(event.target.value)} />
      </div>
      <div className="mt-2 max-h-64 space-y-3 overflow-y-auto md:max-h-[calc(100dvh-17rem)]">
        {!visible.length && <p className="py-2 text-sm text-muted-foreground">{query ? 'No matching conversations.' : 'No saved conversations.'}</p>}
        {groups.filter(group => group.items.length).map(group => <div key={group.label}>
          <h3 className="mb-1 px-2 text-xs text-muted-foreground">{group.label}</h3>
          <ul className="space-y-0.5">{group.items.map(chat => {
            const title = chat.title || 'Untitled chat';
            return <li key={chat.id} className={`group flex items-center rounded-md hover:bg-muted ${selected === chat.id ? 'bg-muted' : ''}`}>
              <button type="button" data-chat-id={chat.id} className="flex min-w-0 flex-1 items-center gap-2 rounded-md px-2 py-2 text-left text-sm focus-visible:outline-2 focus-visible:outline-ring"
                aria-current={selected === chat.id ? 'true' : undefined} disabled={disabled} onClick={() => select(chat.id)} title={title}>
                {chat.pinned ? <Pin className="size-3.5 shrink-0" /> : <MessageCircle className="size-3.5 shrink-0" />}
                <span className="truncate">{title}</span>
              </button>
              <DropdownMenu.Root>
                <DropdownMenu.Trigger asChild><Button size="icon" variant="ghost" className="mr-0.5 size-7" aria-label={`Actions for ${title}`} disabled={disabled}><Ellipsis className="size-4" /></Button></DropdownMenu.Trigger>
                <DropdownMenu.Portal><DropdownMenu.Content align="end" sideOffset={5} className="z-50 min-w-40 rounded-lg border border-border bg-card p-1 text-card-foreground shadow-lg">
                  <DropdownMenu.Item className={menuItem} onSelect={() => manage('rename', chat.id)}><Pencil className="size-4" /> Rename chat</DropdownMenu.Item>
                  <DropdownMenu.Item className={menuItem} onSelect={() => manage('pin', chat.id)}><Pin className="size-4" /> {chat.pinned ? 'Unpin chat' : 'Pin chat'}</DropdownMenu.Item>
                  <DropdownMenu.Separator className="my-1 h-px bg-border" />
                  <DropdownMenu.Item className={`${menuItem} text-destructive`} onSelect={() => manage('delete', chat.id)}><Trash2 className="size-4" /> Delete chat</DropdownMenu.Item>
                </DropdownMenu.Content></DropdownMenu.Portal>
              </DropdownMenu.Root>
            </li>;
          })}</ul>
        </div>)}
      </div>
    </>}
  </aside>;
}
