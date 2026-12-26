# T3rnel Power Testing Console

A placeholder management console for T3rnel Power Testing (CLI: `t3pt`), an autonomous
multi-agent QA platform. It is a bare UI shell: every screen shows static data from
`src/data.ts` and nothing is wired to a backend (there is none yet).

Screens: Overview, Runs, Agents, Findings, Documents, Settings.

Stack: Vite, React 19, TypeScript (strict), react-router-dom, plain CSS with theme tokens
(light, dark, system). Strings live in `src/i18n.ts` (English only for now).

## Run

    npm install
    npm run dev        # http://localhost:5173
    npm run typecheck
    npm run build      # tsc -b && vite build, output in dist/

API key fields in Settings never store or log the value.
