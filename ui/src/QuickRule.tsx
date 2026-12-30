// A firewall rule, or a DNS block, made from an address or a name wherever the console shows one.
// Pages put a <RuleLink> beside what they show; the dialog it opens is mounted once, in main.tsx.
// What the rule says and where it goes is worked out in quickrule.ts.
import { createMemo, createSignal, For, Show } from 'solid-js';
import { ShieldPlus } from 'lucide-solid';
import type { Rule } from './api';
import { adoptEndpoints } from './map';
import { useMap } from './mapData';
import { addressEnd, addressFamily, buildRule, concerns, listName, localRanges, nameChoices, otherEnds, place, ruleName, type Choice, type Known, type Subject } from './quickrule';
import { cfg, setPage, status, toast, update, zones } from './store';
import { setEditRequest } from './pages/Firewall';
import { Modal } from './ui';

export type { Subject } from './quickrule';

const [subject, setSubject] = createSignal<Subject | null>(null);
/** Opens the dialog for an address or a name. */
export const makeRuleFor = (s: Subject) => setSubject(s);

const canName = (s: Subject) => nameChoices(s).length > 0;
const canAddress = (s: Subject) => !!addressFamily(s.address);

/** The small button beside an address or a name. It is not drawn for something no rule could be made from. */
export function RuleLink(props: { subject: Subject; class?: string }) {
  const what = () => props.subject.address || props.subject.name || '';
  return (
    <Show when={canAddress(props.subject) || canName(props.subject)}>
      <button type="button" class={`rule-link ${props.class || ''}`} aria-label={`Make a rule for ${what()}`} title={`Make a rule for ${what()}`} onClick={e => { e.stopPropagation(); makeRuleFor(props.subject); }}>
        <ShieldPlus size={13} />
      </button>
    </Show>
  );
}

function AddressForm(props: { subject: Subject; onDone: () => void; onName?: () => void }) {
  const map = useMap();
  const known = createMemo<Known>(() => ({ zones: zones(), hosts: cfg().hosts, candidates: map.candidates(), ranges: localRanges(cfg(), status()?.interfaces) }));
  const address = () => props.subject.address!.trim();
  const end = createMemo(() => addressEnd(address(), props.subject.name, known()));
  const others = createMemo(() => otherEnds(end(), props.subject.peer, known()));
  const outside = () => zones().find(z => z.name === end().zone)?.kind === 'wan';
  const [action, setAction] = createSignal<Rule['action']>('Block');
  const [direction, setDirection] = createSignal<'to' | 'from'>(props.subject.direction ?? (outside() ? 'to' : 'from'));
  const [otherId, setOtherId] = createSignal('');
  const [only, setOnly] = createSignal(false);
  const [name, setName] = createSignal('');
  const other = () => others().find(o => o.id === otherId()) ?? others()[0];
  const choice = (): Choice => ({ action: action(), direction: direction(), other: other(), service: only() ? props.subject.service ?? null : null, name: name() });
  const rule = createMemo(() => buildRule(end(), choice(), 'draft'));
  const where = createMemo(() => place(cfg().rules, rule()));
  const worry = createMemo(() => concerns(rule(), zones()));
  const service = () => props.subject.service;
  const serviceLabel = () => { const s = service(); return !s ? '' : s.protocol === 'ICMP' ? 'Ping only' : s.port ? `Only ${s.protocol} port ${s.port}` : `Only ${s.protocol}`; };
  const family = () => addressFamily(address());
  const peerLeftOut = () => { const a = props.subject.peer?.address; return !!a && !!addressFamily(a) && addressFamily(a) !== family() && !others().some(o => o.id === 'peer'); };

  function add(thenEdit: boolean) {
    if (worry().problem || where().already) return;
    const made = buildRule(end(), choice(), crypto.randomUUID());
    const result = adoptEndpoints(made, cfg().hosts, map.candidates(), () => crypto.randomUUID());
    const at = where().index;
    update(c => {
      c.hosts.push(...result.added);
      c.rules.splice(Math.min(at, c.rules.length), 0, result.rule);
    });
    props.onDone();
    if (thenEdit) { setPage('Firewall'); setEditRequest(result.rule); }
    else toast('Rule added to your draft. Review & apply to put it on the router.');
  }

  return (
    <form class="quick-rule" onSubmit={e => { e.preventDefault(); add(false); }}>
      <p class="quick-subject"><code>{address()}</code>
        <Show when={end().host || props.subject.name}><span>{end().host ? end().label.replace(` (${address()})`, '') : props.subject.name}</span></Show>
        <small>{outside() ? 'outside your networks' : `on ${end().zone}`}</small>
      </p>
      <div class="span-choice" role="radiogroup" aria-label="What the rule does">
        <button type="button" role="radio" aria-checked={action() === 'Block'} onClick={() => setAction('Block')}>Block</button>
        <button type="button" role="radio" aria-checked={action() === 'Allow'} onClick={() => setAction('Allow')}>Allow</button>
      </div>
      <div class="form-grid plain">
        <label class="field">Which connections
          <select value={direction()} onChange={e => setDirection(e.currentTarget.value as 'to' | 'from')}>
            <option value="to">Those made to it</option>
            <option value="from">Those it makes</option>
          </select>
        </label>
        <label class="field">{direction() === 'to' ? 'Made by' : 'Made to'}
          <select value={other().id} onChange={e => setOtherId(e.currentTarget.value)}>
            <For each={others()}>{o => <option value={o.id}>{o.label}</option>}</For>
          </select>
        </label>
      </div>
      <Show when={service()}>
        <label class="field">For what
          <select value={only() ? 'only' : 'all'} onChange={e => setOnly(e.currentTarget.value === 'only')}>
            <option value="all">Everything</option>
            <option value="only">{serviceLabel()}</option>
          </select>
        </label>
      </Show>
      <label class="field">Rule name
        <input maxlength={100} placeholder={ruleName(end(), choice())} value={name()} onInput={e => setName(e.currentTarget.value)} />
      </label>

      <div class="quick-summary" role="status">
        <Show when={worry().problem} fallback={
          <Show when={where().already} fallback={
            <p><Show when={where().before} fallback={action() === 'Block' ? 'No rule in your draft lets this through, so it is blocked already. This rule says so in its own right, at the end of the list.' : 'It goes at the end of the list: no rule before it blocks this.'}>
              It goes in front of <b>{where().before!.name}</b>, which would otherwise {where().before!.action === 'Allow' ? 'let this through' : 'block this'}.
            </Show></p>
          }>
            <p><b>{where().already!.name}</b> already {action() === 'Block' ? 'blocks' : 'allows'} all of this. There is nothing to add.</p>
          </Show>
        }>
          <p class="quick-problem">{worry().problem}</p>
        </Show>
        <For each={worry().notes}>{n => <p>{n}</p>}</For>
        <Show when={peerLeftOut()}><p>A rule about an IPv6 address cannot name one machine: the router knows machines by their IPv4 addresses. It can cover the machine’s whole network.</p></Show>
        <Show when={action() === 'Block'}><p>Connections that are open when you apply carry on until they end.</p></Show>
        <Show when={props.onName}>
          <p>A site usually answers from several addresses, and they change. <button type="button" class="text-button" onClick={() => props.onName!()}>Block it by name instead</button></p>
        </Show>
      </div>

      <div class="modal-actions">
        <button type="button" class="button" disabled={!!worry().problem || !!where().already} onClick={() => add(true)}>Add and fine-tune</button>
        <button type="submit" class="button primary" disabled={!!worry().problem || !!where().already}>Add to draft</button>
      </div>
    </form>
  );
}

function NameForm(props: { subject: Subject; onDone: () => void }) {
  const choices = () => nameChoices(props.subject);
  const [name, setName] = createSignal(choices()[0]);
  const [list, setList] = createSignal<'deny' | 'allow'>(props.subject.refused ? 'allow' : 'deny');
  const blocking = () => cfg().dns.blocking;
  const result = createMemo(() => listName(blocking(), name(), list()));
  function add() {
    if (result().already) return;
    update(c => { c.dns.blocking.allow = result().allow; c.dns.blocking.deny = result().deny; });
    props.onDone();
    toast(list() === 'deny' ? `${name()} is blocked in your draft. Review & apply to put it on the router.` : `${name()} is always answered in your draft. Review & apply to put it on the router.`);
  }
  return (
    <form class="quick-rule" onSubmit={e => { e.preventDefault(); add(); }}>
      <div class="span-choice" role="radiogroup" aria-label="What to do with the name">
        <button type="button" role="radio" aria-checked={list() === 'deny'} onClick={() => setList('deny')}>Always block</button>
        <button type="button" role="radio" aria-checked={list() === 'allow'} onClick={() => setList('allow')}>Always allow</button>
      </div>
      <fieldset class="quick-names">
        <legend>Which name</legend>
        <For each={choices()}>{n => (
          <label class="inspector-check"><input type="radio" name="quick-name" checked={name() === n} onChange={() => setName(n)} /><code>{n}</code>{list() === 'deny' ? ' and every name under it' : ''}</label>
        )}</For>
      </fieldset>
      <div class="quick-summary" role="status">
        <Show when={result().already} fallback={
          <p>{list() === 'deny'
            ? 'The router’s DNS will answer that this name does not exist, to every machine that asks it. This is not a firewall rule: it applies to all networks alike.'
            : 'The router’s DNS will always look this name up, whatever the block lists say.'}</p>
        }>
          <p><b>{result().already}</b> is on that list already{result().already !== name() ? ', and covers this name' : ''}. There is nothing to add.</p>
        </Show>
        <Show when={!blocking().enabled}><p class="quick-problem">DNS blocking is switched off, so the lists do nothing until it is switched on, on the DNS &amp; blocking page.</p></Show>
        <Show when={list() === 'deny'}>
          <p>{cfg().dns.intercept
            ? 'A machine that already knows the address, or that looks names up over an encrypted connection of its own, is not stopped.'
            : 'A machine that uses another DNS server, or already knows the address, is not stopped. Sending every DNS question to the router is a switch on the DNS & blocking page.'}</p>
        </Show>
      </div>
      <div class="modal-actions"><button type="submit" class="button primary" disabled={!!result().already}>Add to draft</button></div>
    </form>
  );
}

/** Mounted once. Shows nothing until a RuleLink is pressed. */
export default function QuickRuleDialog() {
  return (
    <Show when={subject()} keyed>
      {s => {
        const both = canAddress(s) && canName(s);
        const [tab, setTab] = createSignal<'address' | 'name'>(canAddress(s) && !s.refused ? 'address' : 'name');
        const close = () => setSubject(null);
        return (
          <Modal title={tab() === 'address' ? 'A firewall rule for this address' : 'Block or allow this name'} onClose={close}>
            <Show when={both}>
              <div class="span-choice quick-tabs" role="tablist">
                <button type="button" role="tab" aria-selected={tab() === 'address'} aria-checked={tab() === 'address'} onClick={() => setTab('address')}>By address · firewall</button>
                <button type="button" role="tab" aria-selected={tab() === 'name'} aria-checked={tab() === 'name'} onClick={() => setTab('name')}>By name · DNS</button>
              </div>
            </Show>
            <Show when={tab() === 'address'} fallback={<NameForm subject={s} onDone={close} />}>
              <AddressForm subject={s} onDone={close} onName={canName(s) ? () => setTab('name') : undefined} />
            </Show>
          </Modal>
        );
      }}
    </Show>
  );
}
