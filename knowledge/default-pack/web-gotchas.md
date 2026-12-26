# Web Testing Gotchas

- SPAs: wait for network idle or a specific element, never fixed sleeps.
- Lazy-loaded content: scroll before snapshotting or elements will be
  missing from the a11y tree.
- Cookie banners: dismiss once per session; record the dismissal as a
  journey step so replays stay deterministic.
- Feature flags: record the flag state in the observation build block —
  the same URL can render different surfaces per persona.
- Timezones/locale: pin `locale` and `timezone` in the session spec;
  date rendering differs and breaks text assertions.
- Canvas-rendered apps (Flutter web): the accessibility tree is empty until the "Enable accessibility"
  placeholder button is clicked. Click it once per page load, observe again, then drive controls by
  accessible name and role. Routes are usually hash routes (`#/path`).
