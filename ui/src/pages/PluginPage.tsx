import { createSignal, For, Show } from 'solid-js';
import { api } from '../api';
import { applied, message, toast } from '../store';
import { useLive } from '../ui';
import { pluginOn, type PluginInfo } from '../plugins';

const say = (value: unknown): string =>
  value === null || value === undefined ? '—' : typeof value === 'boolean' ? (value ? 'Yes' : 'No') : Array.isArray(value) ? value.map(say).join(', ') || 'None' : typeof value === 'object' ? JSON.stringify(value) : String(value);
/** `circuitEstablished` → `Circuit established`. */
const label = (key: string) => key.replace(/([a-z0-9])([A-Z])/g, '$1 $2').replace(/[_-]+/g, ' ').replace(/^./, c => c.toUpperCase()).replace(/ (.)/g, (_, c) => ` ${c.toLowerCase()}`);

/**
 * The page of a plugin that brings none of its own: what it is, what it
 * reports, and its buttons. Pages described by a plugin's manifest, with its
 * settings, come later; until then such a plugin runs with the settings its
 * manifest gives.
 */
export default function PluginPage(props: { plugin: PluginInfo }) {
  const all = useLive('pluginStatus');
  const [busy, setBusy] = createSignal('');
  const status = () => all.data()?.[props.plugin.id];
  const running = () => !!applied() && pluginOn(applied()!, props.plugin.id);
  async function press(id: string, name: string) {
    setBusy(id);
    try { await api.pluginAction(props.plugin.id, id); toast(`${name}: done.`); } catch (e) { toast(`${name} did not work: ${message(e)}`); } finally { setBusy(''); }
  }
  return (
    <div class="page-grid">
      <section class="surface">
        <div class="section-title"><h2>{props.plugin.name}</h2><span class="tiny-tag">{running() ? 'ON' : 'NOT APPLIED YET'}</span></div>
        <p class="section-note">{props.plugin.summary}</p>
        <Show when={!running()}><p class="section-note">This plugin is switched on in your draft. Review &amp; apply to put it into effect on the router.</p></Show>
        <Show when={props.plugin.actions.length && running()}>
          <div class="button-row"><For each={props.plugin.actions}>{a => <button class="button" disabled={!!busy()} onClick={() => void press(a.id, a.label)}>{busy() === a.id ? 'Working…' : a.label}</button>}</For></div>
        </Show>
      </section>
      <Show when={props.plugin.statusSecs > 0}>
        <section class="surface">
          <div class="section-title"><h2>What it reports</h2><span class="tiny-tag">OBSERVED</span></div>
          <Show when={status() && !status().error} fallback={<p class="section-note">{status()?.error || all.error() || (running() ? 'Nothing reported yet.' : 'It reports once it is running.')}</p>}>
            <For each={Object.entries(status() as Record<string, unknown>)}>{([key, value]) => <div class="health-line"><span>{label(key)}</span><b>{say(value)}</b></div>}</For>
          </Show>
        </section>
      </Show>
    </div>
  );
}
