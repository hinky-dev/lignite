// Small building blocks shared by the settings pages.
import { createSignal, For, onCleanup, onMount, Show, type Accessor, type JSX } from 'solid-js';
import { Plus, X } from 'lucide-solid';
import type { ZoneInfo } from './topology';
import { message } from './store';

export function Toggle(props: { checked: boolean; onChange: (value: boolean) => void; label: string; disabled?: boolean }) {
  return (
    <button type="button" role="switch" aria-checked={props.checked} aria-label={props.label} class="switch" classList={{ on: props.checked }} disabled={props.disabled} onClick={() => props.onChange(!props.checked)}>
      <span />
    </button>
  );
}

/** A labelled on/off setting with an explanation underneath. */
export function Setting(props: { title: string; note?: string; children: JSX.Element }) {
  return (
    <div class="setting-row">
      <div>
        <strong>{props.title}</strong>
        <Show when={props.note}><small>{props.note}</small></Show>
      </div>
      {props.children}
    </div>
  );
}

export function Field(props: { label: string; hint?: string; children: JSX.Element }) {
  return (
    <label class="field">
      {props.label}
      {props.children}
      <Show when={props.hint}><small>{props.hint}</small></Show>
    </label>
  );
}

export function Modal(props: { title: string; intro?: string; wide?: boolean; onClose?: () => void; children: JSX.Element }) {
  const id = `dialog-${Math.random().toString(36).slice(2)}`;
  const key = (event: KeyboardEvent) => { if (event.key === 'Escape') props.onClose?.(); };
  let panel!: HTMLElement;
  let previous: Element | null = null;
  onMount(() => {
    window.addEventListener('keydown', key);
    // Move focus into the dialog (the autofocus attribute only works on page load) and give it back on close.
    previous = document.activeElement;
    (panel.querySelector<HTMLElement>('[autofocus]') || panel.querySelector<HTMLElement>('form input:not([disabled]), form select, form textarea') || panel.querySelector<HTMLElement>('.button.primary') || panel).focus();
  });
  onCleanup(() => {
    window.removeEventListener('keydown', key);
    if (previous instanceof HTMLElement && document.contains(previous)) previous.focus();
  });
  return (
    <div class="modal-backdrop" onClick={e => e.target === e.currentTarget && props.onClose?.()}>
      <section ref={panel} tabindex="-1" class="modal" classList={{ wide: props.wide }} role="dialog" aria-modal="true" aria-labelledby={id}>
        <div class="section-title">
          <h2 id={id}>{props.title}</h2>
          <Show when={props.onClose}><button class="icon-button" aria-label="Close" onClick={() => props.onClose?.()}><X size={19} /></button></Show>
        </div>
        <Show when={props.intro}><p>{props.intro}</p></Show>
        {props.children}
      </section>
    </div>
  );
}

/** Checkboxes for choosing zones by name. */
export function ZoneChecks(props: { zones: ZoneInfo[]; value: string[]; onChange: (value: string[]) => void }) {
  const toggle = (name: string, on: boolean) => props.onChange(on ? [...props.value.filter(v => v !== name), name] : props.value.filter(v => v !== name));
  return (
    <div class="check-grid">
      <For each={props.zones}>
        {z => (
          <label class="inspector-check">
            <input type="checkbox" checked={props.value.includes(z.name)} onChange={e => toggle(z.name, e.currentTarget.checked)} />
            {z.name}
          </label>
        )}
      </For>
      <Show when={!props.zones.length}><span class="muted-note">No networks to choose from yet.</span></Show>
    </div>
  );
}

/** A list of short strings (domains, expressions) with add and remove. */
export function StringList(props: { value: string[]; onChange: (value: string[]) => void; placeholder?: string; label: string; check?: (value: string) => string }) {
  const [entry, setEntry] = createSignal('');
  const [error, setError] = createSignal('');
  function add() {
    const value = entry().trim();
    if (!value) return;
    const problem = props.check?.(value) || (props.value.includes(value) ? 'Already in the list.' : '');
    if (problem) { setError(problem); return; }
    props.onChange([...props.value, value]);
    setEntry('');
    setError('');
  }
  return (
    <div class="string-list">
      <div class="chips">
        <For each={props.value}>
          {item => (
            <span class="chip"><code>{item}</code><button type="button" aria-label={`Remove ${item}`} onClick={() => props.onChange(props.value.filter(v => v !== item))}><X size={11} /></button></span>
          )}
        </For>
        <Show when={!props.value.length}><span class="muted-note">None</span></Show>
      </div>
      <div class="inline-add">
        <input aria-label={props.label} placeholder={props.placeholder} value={entry()} onInput={e => { setEntry(e.currentTarget.value); setError(''); }} onKeyDown={e => { if (e.key === 'Enter') { e.preventDefault(); add(); } }} />
        <button type="button" class="button" onClick={add}><Plus size={13} />Add</button>
      </div>
      <Show when={error()}><p class="connection-error" role="alert">{error()}</p></Show>
    </div>
  );
}

/** Fetch now and then every `ms` while the calling component is mounted. */
export function usePoll<T>(fetcher: () => Promise<T>, ms: number): { data: Accessor<T | null>; error: Accessor<string>; refresh: () => Promise<void> } {
  const [data, setData] = createSignal<T | null>(null);
  const [error, setError] = createSignal('');
  let alive = true;
  async function refresh() {
    try {
      const value = await fetcher();
      if (alive) { setData(() => value); setError(''); }
    } catch (e) {
      if (alive) setError(message(e));
    }
  }
  onMount(() => {
    void refresh();
    const timer = setInterval(() => { if (!document.hidden) void refresh(); }, ms);
    onCleanup(() => { alive = false; clearInterval(timer); });
  });
  return { data, error, refresh };
}

export const validDomain = (value: string) =>
  value.length <= 253 && value.split('.').every(label => /^[A-Za-z0-9_]([A-Za-z0-9_-]{0,61}[A-Za-z0-9_])?$/.test(label));

/** Parse a numeric field; empty or invalid input becomes `fallback`. */
export function toNumber(value: string, fallback: number | null = null): number | null {
  const trimmed = value.trim();
  if (!/^\d+$/.test(trimmed)) return fallback;
  return Number(trimmed);
}

export function download(filename: string, text: string) {
  const url = URL.createObjectURL(new Blob([text], { type: 'application/json' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = filename;
  link.click();
  URL.revokeObjectURL(url);
}
