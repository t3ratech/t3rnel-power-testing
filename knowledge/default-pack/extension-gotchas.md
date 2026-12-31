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

## Call every feature once, in every browser

Unit fakes accept what a real browser refuses. One sweep that calls each feature with no arguments, and sorts the
answers into works, refused for a stated reason, and broken, finds what a green unit suite hides:

- Firefox has no debugger API, so a fallback through `scripting.executeScript` carries the feature. It must `await`
  what the page returns: Firefox refuses a result holding a promise or a function, Chrome silently returns `{}`.
- `Emulation.setUserAgentOverride` needs `userAgent` even to remove the override (send an empty string).
- A screen recording stopped immediately after its start has no frame yet; wait for the first one.
- Each browser words a failed request differently ("Failed to fetch", "NetworkError when attempting to fetch
  resource"). Show your own message, and decide "offline or refused" by the error's type, not its text: a timeout
  is not a `TypeError`, and treating it as a refusal can delete data the user cannot get again.

## Keep the display alive

A nested display shown as a window can be closed by whoever is at the machine. Check it before each suite and stop
with a clear message; otherwise every later suite fails with errors that look like product faults.
