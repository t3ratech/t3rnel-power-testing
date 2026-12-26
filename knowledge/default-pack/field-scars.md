# Field Scars: Lessons From Real Systems

Bugs that real systems shipped and that only appeared at the seams between modules, surfaces or
environments. Each lesson names the check it seeds. Use them when you explore, inspect, fuzz,
attack or drive a journey.

## Test data leaks into live-looking feeds

Fixtures and hostile payloads written by earlier test runs (SQL-injection titles, script tags,
"test" listings) showed up in public feeds and search as if they were real content. When you
explore or inspect a public feed, look for fixture-shaped content and report it as data pollution
(`DAT-POLLUTION`). Every record you create must carry the project's test-data marker so it stays
out of public feeds, sitemaps and search.

## Raw transport errors shown to users offline

Offline, the app showed raw exception text (`DioException`, `SocketException`, stack-trace
fragments) instead of a human message. Inspect every interactive path with the network off and on
a slow network; any raw exception, error class name or stack text on screen is a finding
(`RES-OFFLINE-RAW`).

## Empty build configuration boots to a black screen

A release build made without its compile-time configuration started to a black or blank screen.
A cold start must render real UI: a splash that never resolves, a blank canvas or a frozen
spinner is a boot failure (`IDN-BOOT`). Check the release artefact, not only a debug build.

## Contracts come from the live route, never from memory

An accept endpoint took its option as a query parameter, not a body field, and every client
written from memory was wrong. Derive request shapes from the live route, the published schema
or captured traffic, and report a mismatch between documentation and the live contract as a
finding.

## A stale deployment makes a green run meaningless

Testing an old build proves nothing about the release. Before a run, compare the deployment's
build identity (a version or git hash endpoint) with the expected commit; a target with no build
identity endpoint is itself a gap to report.

## A service that calls itself

An outbound base URL pointed back at the calling service, so the "remote" call failed
authentication. When a response should come from another service, assert that it carries that
service's identity.

## The configuration you edited is not the one the process reads

The environment file that was changed was not the one the running process loaded. Read live
configuration from the running process or a diagnostics endpoint, never from the file you think
it uses.

## The on-screen keyboard hides the submit button

On mobile, the keyboard covered the submit button of a form, so the user could not finish
(`OCC-IME`). When you fuzz or drive forms on mobile viewports, confirm the primary action is
reachable while the keyboard is open.

## Authorisation is a matrix, not a login check

Anonymous access, every role, the owner and a non-owner must each be tried against every route.
Request one persona's resource ids with another persona's session; a 2xx where a denial was
expected is a finding. Authenticated surfaces are where most bugs live: an attack or explore task
that stayed anonymous has not tested the product.

## Security headers and edges differ per path

The site's HTML pages, its API and its static assets are often served by different layers.
Inspect headers, caching and error envelopes on each kind of path separately, and report an
error envelope that leaks internal service names or upstream status codes.

## A client error reported as a gateway error

An edge that proxies to an upstream API often turns the upstream's 400 into its own 502 and
writes "upstream answered 400" in the body. Send a request with a missing or malformed
parameter: a 5xx where the caller made the mistake hides the real contract from every client,
and the 5xx rate pages the on-call for user typos. Report the endpoint and the status pair.

## A documented public endpoint that is not served

Endpoint lists in a project's docs drift from the routes the edge actually registers. Call
every documented anonymous endpoint once; a 404 or 5xx on a documented public read is a
finding, not a reason to stop. Compare against the live OpenAPI document when one exists.

## Blocked is not a finding about the product

When the harness cannot do something (no signed-in session, no scope attestation, a tool the
gateway refused), record it with `note` and move to another path. A finding names a defect in
the target with a reproduction; "I could not test X" is a gap in the run, not a bug in X.

## A tool you are offered but refused

If the gateway refuses a tool that your role was given, do not retry it. Note the refusal once
and continue with the tools that work: repeated identical calls end the task.

## A canvas-rendered page is not an empty page

Flutter web and other canvas apps draw pixels and keep the DOM nearly empty until their
semantics layer is switched on (the "Enable accessibility" placeholder). The driver switches it
on before each snapshot. If a page still shows one button and no text, take a screenshot before
reporting missing content, missing policy links, focus traps or unclear purpose: those are what
an empty shell looks like, not what the product shows its users.

## A consent wall is a step, not a blocker

First-run terms, cookie or onboarding screens gate the rest of the product. Test the wall
itself (policy links open, declining is possible and explained, the choice is remembered),
then accept it with the persona and carry on with the assigned work. Stopping at the wall
leaves everything behind it untested.

## A test host that hides from search engines is doing its job

Staging and test hosts should block crawlers (`Disallow: /`, noindex). Report crawl blocking
only on the production host; on a test host, check that production's robots.txt and
canonical tags are right instead, and report any test page whose canonical or links point
search engines at the test host.
