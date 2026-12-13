# Lignite console

The web console for the Lignite router: SolidJS, Vite and Three.js. It is a
static bundle that the `lignite` daemon embeds and serves; all state comes from
the management API described in `../docs/API.md`.

```sh
npm ci
npm run build   # type-check, then write dist/
npm test        # policy, topology and formatting helpers (Node 24+)
npm run dev     # Vite dev server; /api is proxied to https://127.0.0.1:8443
```

For `npm run dev`, run a daemon locally first, for example `lignite daemon --demo`.

## Layout

- `src/api.ts` — API types and fetch wrapper (`X-Lignite: 1` on writes, 401 → sign-in screen)
- `src/store.ts` — session, the draft and applied configuration, observed status
- `src/ApplyFlow.tsx` — review, preview, apply, and the keep-or-roll-back countdown
- `src/pages/` — one file per page
- `src/TopologyStudio.tsx`, `TopologyCanvas.tsx`, `DropRuleModal.tsx` — topology-first rule editor
- `src/NetworkScene.tsx` — overview 3D scene
- `src/policy.ts`, `topology.ts`, `format.ts` — pure helpers covered by `tests/`

Every edit changes one in-memory draft `Config`. Nothing is sent to the router
until **Review & apply**, and the router rolls back by itself unless the change
is confirmed within the countdown.
