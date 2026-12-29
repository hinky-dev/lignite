// The console's left navigation as a tree. The core's own pages are fixed;
// plugins say where theirs go: under which item, and after which sibling.
// Pure, so it can be tested.

export type NavItem = {
  /** Stable name other items refer to, e.g. `portal`, `system`, or a plugin's id. */
  id: string;
  label: string;
  section: 'workspace' | 'system';
  /** The item this one sits under. Absent: the top level. */
  parent?: string | null;
  /** The sibling this one follows. Absent or unknown: after its last sibling. */
  after?: string | null;
  icon?: string;
  /** Set for a plugin's page. */
  plugin?: boolean;
};

export type NavNode = NavItem & { children: NavNode[] };

export type Nav = {
  workspace: NavNode[];
  system: NavNode[];
  /** Plugins that could not be put where they asked, with the reason. They are shown at the end of the top level. */
  misplaced: Array<{ id: string; why: string }>;
};

/** Items sit at most this deep: a top-level item and its children. */
const MAX_DEPTH = 2;

function insert(list: NavNode[], node: NavNode) {
  const at = node.after ? list.findIndex(n => n.id === node.after) : -1;
  if (at < 0) list.push(node);
  else list.splice(at + 1, 0, node);
}

/**
 * Builds the tree. `core` items are placed first, in the order given.
 * `plugins` are then placed where they ask; one that names a parent that is
 * not there, or would sit too deep, goes to the end of the top level instead
 * of disappearing.
 */
export function buildNav(core: NavItem[], plugins: NavItem[]): Nav {
  const nav: Nav = { workspace: [], system: [], misplaced: [] };
  const placed = new Map<string, { node: NavNode; depth: number }>();
  const place = (item: NavItem, fallback: boolean): boolean => {
    if (placed.has(item.id)) {
      if (fallback) nav.misplaced.push({ id: item.id, why: 'another item already has that name' });
      return true;
    }
    const node: NavNode = { ...item, children: [] };
    if (!item.parent) {
      // A plugin at the top level joins the section of the item it asks to follow.
      const beside = item.plugin && item.after ? placed.get(item.after) : undefined;
      if (beside?.depth === 1) node.section = beside.node.section;
      insert(nav[node.section], node);
      placed.set(item.id, { node, depth: 1 });
      return true;
    }
    const parent = placed.get(item.parent);
    if (!parent) return false;
    if (parent.depth >= MAX_DEPTH) {
      nav.misplaced.push({ id: item.id, why: `${parent.node.label} is itself inside another item, and the navigation is two levels deep` });
      const top: NavNode = { ...node, parent: null, after: null, section: 'workspace' };
      nav.workspace.push(top);
      placed.set(item.id, { node: top, depth: 1 });
      return true;
    }
    node.section = parent.node.section;
    insert(parent.node.children, node);
    placed.set(item.id, { node, depth: parent.depth + 1 });
    return true;
  };
  for (const item of core) if (!place(item, true)) throw new Error(`core page ${item.id} names a parent that is not there`);
  // A plugin may sit under another plugin, in whatever order they are listed:
  // keep going until a pass places nothing more.
  let waiting = plugins.map(p => ({ ...p, plugin: true }));
  for (;;) {
    const still = waiting.filter(p => !place(p, true));
    if (still.length === waiting.length) break;
    waiting = still;
  }
  for (const item of waiting) {
    nav.misplaced.push({ id: item.id, why: `there is no item named ${item.parent} to put it under` });
    const top: NavNode = { ...item, parent: null, after: null, section: 'workspace', children: [] };
    nav.workspace.push(top);
    placed.set(item.id, { node: top, depth: 1 });
  }
  return nav;
}

/** Every item in the order it is shown, parents before their children. */
export function flatten(nodes: NavNode[]): NavNode[] {
  return nodes.flatMap(n => [n, ...flatten(n.children)]);
}

/** Where an item sits, in words: "under System", or "at the top level, after Guest portal". */
export function placeOf(nav: Nav, id: string): string {
  for (const top of [...nav.workspace, ...nav.system]) {
    if (top.id === id) {
      const list = nav.workspace.includes(top) ? nav.workspace : nav.system;
      const before = list[list.indexOf(top) - 1];
      return before ? `at the top level, after ${before.label}` : 'at the top of the navigation';
    }
    if (top.children.some(c => c.id === id)) return `under ${top.label}`;
  }
  return 'nowhere yet';
}
