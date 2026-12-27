import { For, Show } from 'solid-js';
import { Blocks, TriangleAlert } from 'lucide-solid';
import { applied, cfg, plugins, setPage, update, pluginPage } from '../store';
import { Toggle } from '../ui';
import { pluginOn, pluginState, setPluginEnabled, type PluginInfo } from '../plugins';
import { flatten, placeOf, type Nav } from '../nav';

/**
 * Every plugin the router knows about, with a switch. Switching one on puts
 * its page in the navigation at once; like every other change it takes
 * effect on the router when the draft is applied.
 */
export default function Plugins(props: { nav: Nav; folder: string }) {
  const draftOn = (p: PluginInfo) => pluginOn(cfg(), p.id);
  const appliedOn = (p: PluginInfo) => !!applied() && pluginOn(applied()!, p.id);
  const state = (p: PluginInfo) => pluginState(p, draftOn(p), appliedOn(p));
  const misplaced = (p: PluginInfo) => props.nav.misplaced.find(m => m.id === p.id);
  /** Where a plugin that is off says its page would go. */
  const wouldSit = (p: PluginInfo) => {
    const label = (id?: string | null) => (id ? flatten([...props.nav.workspace, ...props.nav.system]).find(n => n.id === id)?.label : undefined);
    if (p.nav.parent) return `under ${label(p.nav.parent) || p.nav.parent}`;
    return label(p.nav.after) ? `at the top level, after ${label(p.nav.after)}` : 'at the top level';
  };
  return (
    <>
      <section class="surface">
        <div class="section-title"><h2>Plugins</h2><span class="tiny-tag">{plugins().filter(draftOn).length} ON</span></div>
        <p class="section-note">A plugin adds one capability to the router and one page to this console, in the place it names. Switch one on and its page appears in the navigation; Review &amp; apply puts it into effect on the router. Switching one off stops what it runs and removes what it asked of the firewall.</p>
        <div class="plugin-list">
          <For each={plugins()}>
            {p => (
              <div class="plugin-card" classList={{ on: draftOn(p), unusable: !!p.problem }}>
                <span class="plugin-icon"><Blocks size={18} /></span>
                <div class="plugin-body">
                  <div class="plugin-name"><strong>{p.name}</strong><span class="tiny-tag">{p.origin === 'shipped' ? 'SHIPS WITH LIGNITE' : 'INSTALLED ON THIS ROUTER'}</span><span class="plugin-state" classList={{ [state(p).tone]: true }}>{state(p).label}</span></div>
                  <p>{p.summary}</p>
                  <Show when={!p.problem}>
                    <small>
                      <Show when={draftOn(p)} fallback={<>Its page will sit {wouldSit(p)} in the navigation.</>}>
                        Its page is {placeOf(props.nav, p.id)} in the navigation. <button class="text-button" onClick={() => setPage(pluginPage(p.id))}>Open {p.nav.label}</button>
                      </Show>
                      <Show when={p.version}> · version {p.version}</Show>
                    </small>
                  </Show>
                  <Show when={p.problem}><div class="connection-warning"><TriangleAlert size={13} /> This plugin cannot be used: {p.problem}.</div></Show>
                  <Show when={misplaced(p) && draftOn(p)}><div class="connection-warning">It could not be put where it asked: {misplaced(p)!.why}. It is shown at the end of the navigation instead.</div></Show>
                  <Show when={p.note}><small class="plugin-note">{p.note}</small></Show>
                  <Show when={appliedOn(p) && !draftOn(p)}><div class="connection-warning">When you apply, the router stops what {p.name} runs and takes its rules out of the firewall. Its settings are kept in case you switch it back on.</div></Show>
                </div>
                <Toggle label={`${p.name} plugin`} checked={draftOn(p)} disabled={!!p.problem && !draftOn(p)} onChange={on => update(c => setPluginEnabled(c, p, on))} />
              </div>
            )}
          </For>
          <Show when={!plugins().length}><div class="empty">The router has not said which plugins it has yet.</div></Show>
        </div>
      </section>
      <section class="surface">
        <div class="section-title"><h2>Plugins from elsewhere</h2><span class="tiny-tag">FOR DEVELOPERS</span></div>
        <ul class="plain-list">
          <li><b>A plugin is a folder</b> under <code>{props.folder}</code> holding a manifest, <code>plugin.json</code>, and one program. Once the folder is there it is listed above.</li>
          <li><b>The program must be a compiled native executable.</b> Scripts and programs that need a language runtime are refused.</li>
          <li><b>A plugin is trusted as much as Lignite itself.</b> Its program runs as root on the router. Only install plugins whose author you trust; nothing checks who wrote one.</li>
          <li><b>A plugin never edits the firewall.</b> It asks for what it needs, such as a port opened to a network, and the router writes the rules. What each plugin asked for is listed on the Firewall page.</li>
        </ul>
      </section>
    </>
  );
}
