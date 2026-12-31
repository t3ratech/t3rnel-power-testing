# Browser Extension Testing Gotchas

Start with `t3pt-audit extension <dir> --headed`: manifest rules, then every page the extension ships opened at the
size a person sees it, with its script errors, nameless controls and sideways scrolling.

## Loading it

- Branded Google Chrome ignores `--load-extension` without saying so: the browser starts and the extension is simply
  absent. Use Chrome for Testing or Chromium, or load it over the DevTools protocol with
  `Extensions.loadUnpacked` (`--remote-debugging-pipe` and `--enable-unsafe-extension-debugging`).
- A file called `chrome` may be a wrapper script that starts branded Chrome. Check `--version` of what actually runs.
- Each browser is its own target: Chrome, Edge, Brave, Opera and Firefox differ in side panel, debugger and store
  rules. A pass in one says nothing about the others.
- A popup or panel page opened in a tab shows how it loads and lays out, not how it behaves on its real surface:
  permission prompts and focus differ. Test behaviour in the real popup and side panel.
- Headed runs on a virtual display need a window manager, or popups and side panels never get focus.

## Driving it

- A side panel and a toolbar popup open only from a real user action (a keystroke or click on the browser's own
  surface). A script inside a page cannot open them.
- `window.prompt` and `window.confirm` stop the page, and a driver that does not answer them sees a timeout.
- Popups are about 400 by 600 pixels and side panels about 360 wide. Testing them in a full window hides every
  layout fault.
- The service worker stops when idle. Test what survives a restart, not only the first run.

## What a signed-in product hides

- When features sit behind sign-in or a licence, a signed-out run shows one message everywhere and proves nothing
  about the features. Sign in a test account, and test signed out separately.
- Do not let tests use up licence activations, send real messages or charge real money.
- Fixtures that fake a backend by host name go stale when the product moves to a new host: the test then talks to
  the real service, or to nothing. Assert that the fake was called.
