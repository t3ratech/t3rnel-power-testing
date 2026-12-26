import { expect, test } from "@playwright/test";

test.describe("T3rnel Power Testing Console", () => {
  test("enforces in-memory token auth on 401 without touching browser storage and supports core workflows", async ({
    page,
  }) => {
    let authed = false;
    let pinnedBaseline: string | null = null;
    let promptApproved = false;
    const exportedFormats: string[] = [];

    const mockProject = {
      id: "018f0000-0000-7000-8000-000000000001",
      name: "Demo Storefront",
      description: "Multi-surface target",
      baseline_run_id: null as string | null,
      created_at: "2026-12-14T10:00:00Z",
      updated_at: "2026-12-14T10:00:00Z",
    };

    const mockRun = {
      id: "018f0000-0000-7000-8000-000000000010",
      project_id: mockProject.id,
      name: "nightly-audit-1",
      state: "running",
      cycle: 2,
      max_cycles: 8,
      started_at: "2026-12-14T10:05:00Z",
      created_at: "2026-12-14T10:05:00Z",
    };

    const schedules: Array<Record<string, unknown>> = [
      {
        id: "018f0000-0000-7000-8000-000000000020",
        project_id: mockProject.id,
        name: "hourly-smoke",
        cron_expr: "0 * * * *",
        interval_secs: null,
        max_cycles: 4,
        config: {},
        enabled: true,
        next_run_at: "2026-12-14T11:00:00Z",
        last_run_at: null,
        last_run_id: null,
        created_at: "2026-12-14T10:00:00Z",
        updated_at: "2026-12-14T10:00:00Z",
      },
    ];

    await page.route("**/api/v1/**", async (route) => {
      const url = new URL(route.request().url());
      const path = url.pathname;
      const auth = route.request().headers()["authorization"] ?? "";

      if (path === "/api/v1/health") {
        return route.fulfill({
          json: { status: "ok", backend: "neon", pooled: true, version: "0.1.0" },
        });
      }

      if (auth !== "Bearer test-operator-token" && !authed) {
        return route.fulfill({
          status: 401,
          json: { error: "bearer authentication required", status: 401 },
        });
      }
      authed = true;

      if (path === "/api/v1/system/probes") {
        return route.fulfill({
          json: {
            database: { backend: "neon", pooled: true, healthy: true },
            security: {
              vault_algo: "argon2id+hkdf-sha512+xchacha20-poly1305",
              attestation_algo: "hmac-sha512+hkdf-sha512",
              hash_algo: "sha512",
              master_key_custom: true,
            },
            llm: { configured: true, source: "env" },
            drivers: [{ name: "t3rnel-browser", available: true, detail: "ready" }],
          },
        });
      }

      if (path === "/api/v1/projects") {
        return route.fulfill({
          json: { projects: [{ ...mockProject, baseline_run_id: pinnedBaseline }] },
        });
      }

      if (path === `/api/v1/projects/${mockProject.id}/runs`) {
        return route.fulfill({ json: { runs: [mockRun] } });
      }

      if (path === `/api/v1/projects/${mockProject.id}/surfaces`) {
        return route.fulfill({ json: { surfaces: [] } });
      }

      if (path === "/api/v1/inbox") {
        return route.fulfill({ json: { items: [] } });
      }

      if (path === `/api/v1/runs/${mockRun.id}/gate`) {
        return route.fulfill({
          json: {
            run_id: mockRun.id,
            latest_gate: { id: "g1", run_id: mockRun.id, cycle: 2, passed: true, reasons: [], created_at: "2026-12-14T10:06:00Z" },
            metrics: {
              claims_total: 10,
              claims_verified: 9,
              claims_violated: 0,
              claims_untestable: 1,
              claims_not_tested: 0,
              verified_ratio: 0.9,
              findings_critical: 0,
              findings_high: 0,
              findings_medium: 1,
              findings_low: 0,
              flaky_count: 0,
              new_findings: 1,
              check_pass_rate: 0.95,
            },
          },
        });
      }

      if (path === `/api/v1/runs/${mockRun.id}/events`) {
        return route.fulfill({ json: { events: [] } });
      }

      if (path === `/api/v1/runs/${mockRun.id}/events/stream`) {
        const payload = JSON.stringify([
          {
            id: "ev-1",
            run_id: mockRun.id,
            cycle: 2,
            seq: 1,
            kind: "step.executed",
            actor: { agent: "actor", surface: "web.consumer" },
            ts_wall: "2026-12-14T10:06:00Z",
            payload: { ok: true },
          },
        ]);
        return route.fulfill({
          status: 200,
          contentType: "text/event-stream",
          body: `event: events\nid: 1\ndata: ${payload}\n\n`,
        });
      }

      if (path === `/api/v1/runs/${mockRun.id}/tasks`) {
        return route.fulfill({ json: { tasks: [] } });
      }

      if (path === `/api/v1/runs/${mockRun.id}/report`) {
        const fmt = url.searchParams.get("format") ?? "json";
        exportedFormats.push(fmt);
        return route.fulfill({
          status: 200,
          contentType: fmt === "junit" ? "application/xml" : "application/sarif+json",
          body: fmt === "junit" ? "<testsuites />" : '{"version":"2.1.0"}',
        });
      }

      if (path === `/api/v1/projects/${mockProject.id}/baseline`) {
        pinnedBaseline = mockRun.id;
        return route.fulfill({
          json: {
            project: { ...mockProject, baseline_run_id: pinnedBaseline },
            baseline_run_id: pinnedBaseline,
          },
        });
      }

      if (path === `/api/v1/projects/${mockProject.id}/schedules`) {
        if (route.request().method() === "POST") {
          const b = JSON.parse(route.request().postData() ?? "{}");
          const created = {
            id: "018f0000-0000-7000-8000-000000000021",
            project_id: mockProject.id,
            name: b.name,
            cron_expr: b.cron_expr ?? null,
            interval_secs: b.interval_secs ?? null,
            max_cycles: b.max_cycles ?? 8,
            config: {},
            enabled: true,
            next_run_at: "2026-12-14T12:00:00Z",
            last_run_at: null,
            last_run_id: null,
            created_at: "2026-12-14T10:10:00Z",
            updated_at: "2026-12-14T10:10:00Z",
          };
          schedules.push(created);
          return route.fulfill({ json: { schedule: created } });
        }
        return route.fulfill({ json: { schedules } });
      }

      if (path === "/api/v1/agents") {
        return route.fulfill({
          json: {
            roles: [
              {
                role: "actor",
                title: "Actor",
                summary: "Executes UI and API journeys",
                model_tier: "fast",
                task_kinds: ["journey.run"],
                tools: ["browser.click"],
              },
            ],
            registered: [],
          },
        });
      }

      if (path === "/api/v1/prompts/active") {
        return route.fulfill({ json: { active: promptApproved ? { actor: "ROLE: Actor" } : {} } });
      }

      if (path === "/api/v1/prompts") {
        return route.fulfill({
          json: {
            versions: [
              {
                id: "018f0000-0000-7000-8000-000000000099",
                subject: "actor",
                version: 1,
                body: "ROLE: Actor\nPROCEDURE\n1. Run\nDONE WHEN\n- Done",
                status: promptApproved ? "approved" : "proposed",
                lint_report: { passed: true, issues: [] },
                eval_report: { passed: true, mode: "static", checks: [] },
                proposed_by: "operator",
                decided_by: promptApproved ? "console-operator" : null,
                created_at: "2026-12-14T10:00:00Z",
              },
            ],
          },
        });
      }

      if (path === "/api/v1/prompts/018f0000-0000-7000-8000-000000000099/approve") {
        promptApproved = true;
        return route.fulfill({ json: { approved: true } });
      }

      return route.fulfill({ json: {} });
    });

    await page.goto("http://127.0.0.1:3000/");
    await expect(page.getByText(/Bearer authentication required/i)).toBeVisible();

    await page.getByPlaceholder(/Paste T3PT_API_TOKEN/i).fill("test-operator-token");
    await page.getByRole("button", { name: "Connect" }).click();
    await expect(page.getByText("Demo Storefront")).toBeVisible();

    const stored = await page.evaluate(() => ({
      ls: JSON.stringify(localStorage),
      ss: JSON.stringify(sessionStorage),
    }));
    expect(stored.ls).not.toContain("test-operator-token");
    expect(stored.ss).not.toContain("test-operator-token");

    // Verify no internal PQC jargon leaks into DOM text.
    const bodyText = await page.locator("body").innerText();
    expect(bodyText).not.toMatch(/\bPQC\b/i);

    // Navigate to Runs, check SSE stream event, Pin baseline, export SARIF & JUnit, and open Schedules.
    await page.getByRole("link", { name: "Runs & Schedules" }).click();
    await expect(page.getByText("step.executed")).toBeVisible();

    await page.getByRole("button", { name: "SARIF" }).click();
    await page.getByRole("button", { name: "JUNIT" }).click();
    await expect.poll(() => exportedFormats).toEqual(expect.arrayContaining(["sarif", "junit"]));

    await page.getByRole("button", { name: "Pin baseline" }).click();
    await expect(page.getByText("Baseline", { exact: true })).toBeVisible();

    await page.getByRole("tab", { name: /Scheduled Runs/i }).click();
    await expect(page.getByText("hourly-smoke")).toBeVisible();

    // Navigate to Agents & Prompt Governance and approve pending proposal.
    await page.getByRole("link", { name: "Agents & Prompts" }).click();
    await page.getByRole("tab", { name: /Prompt Governance/i }).click();
    await page.getByRole("button", { name: "Approve" }).click();
    await expect(page.getByText("approved", { exact: true })).toBeVisible();
  });
});
