//! The tools every MCP client sees: from a new project to a release decision.

use super::fields::*;
use super::schema::*;
use super::McpToolDef;
use serde_json::json;

pub(super) fn tools() -> Vec<McpToolDef> {
    let mut all = setup();
    all.extend(runs());
    all.extend(results());
    for tool in &mut all {
        tool.core = true;
    }
    all
}

fn setup() -> Vec<McpToolDef> {
    vec![
        read(
            "t3pt_system_check",
            "Check the installation",
            "Check that this T3rnel Power Testing installation can test: database, encrypted vault, model access, git, Docker, and the browser and device drivers. Use it first, and again when a run fails to start. It only looks: nothing is installed or repaired. `ok` is false when a check fails; `checks` says which one and what is missing. For the progress of a run use t3pt_run_get.",
            vec![],
            vec![
                req("ok", "boolean", "True when every check passed"),
                list("checks", "One entry for each thing checked", vec![
                    req("name", "string", "What was checked"),
                    req("ok", "boolean", "True when it is ready"),
                    opt("detail", "string", "The value found, or what is missing"),
                ]),
                drivers(),
            ],
        ),
        read(
            "t3pt_project_list",
            "List projects",
            "List every project with its settings. A project is one product under test and holds its surfaces, documents, runs and findings. Use it to find the project_id that most other tools need; use t3pt_project_create when the product has no project yet.",
            vec![],
            vec![list("projects", "All projects", project())],
        ),
        create(
            "t3pt_project_create",
            "Create a project",
            "Create a project for a product you want to test, and return it with its new ID. Add at least one surface with t3pt_surface_create next, then start with t3pt_run_launch. Nothing is tested yet. A second call with the same name makes a second project, so look in t3pt_project_list first.",
            vec![
                req("name", "string", "Name of the product under test, for example \"Shop\""),
                opt("description", "string", "What the product does and what matters most in it; the agents read this"),
                opt("config", "object", "Settings. Common keys: scope_allow and scope_deny (lists of addresses the agents may or may not open), browser_driver, repo_roots (source folders). Leave out for the defaults"),
            ],
            project(),
        ),
        read(
            "t3pt_surface_list",
            "List surfaces",
            "List the surfaces of a project. A surface is one thing the agents can open: a website, an API or a mobile app. Use it to see what a run will cover or to get a surface ID for filters. For the results of one surface, filter t3pt_finding_list or t3pt_claim_list by it.",
            vec![project_id()],
            vec![list("surfaces", "The project's surfaces", surface())],
        ),
        create(
            "t3pt_surface_create",
            "Add a surface",
            "Add a website, API or mobile app to a project, so that runs test it. Only add systems you own or may test. `kind` decides what else is needed: `base` for web and API surfaces, `package` for mobile apps. Set `env` to production for a live system; it is treated as local otherwise. Nothing is opened now: the next cycle of a run picks the surface up. A second call with the same name adds a second surface, so look in t3pt_surface_list first.",
            vec![
                project_id(),
                req("name", "string", "Short name to recognise it by, for example \"web-shop\""),
                opt("kind", "string", "What it is: web.consumer, web.provider, web.admin, web.public, android.consumer, android.provider, ios.consumer, ios.provider, api.rest, api.graphql, mcp, channel.whatsapp, channel.telegram, channel.email or agent.files. Any other word is kept as a custom web kind")
                    .default(json!("web.consumer")),
                opt("base", "string", "Address to open, with http:// or https://, for web and API surfaces"),
                opt("package", "string", "Android package name or iOS bundle ID, for mobile surfaces"),
                opt("driver", "string", "Browser driver for this surface; leave out for the project's own").one_of(DRIVER),
                opt("env", "string", "Which environment the address is. It limits what agents may do: production is the strictest")
                    .one_of(ENVIRONMENT)
                    .default(json!("local")),
                opt("proxy", "boolean", "Send its traffic through the recording proxy").default(json!(false)),
            ],
            surface(),
        ),
        create(
            "t3pt_document_add",
            "Add a specification",
            "Store a Markdown document that says how the product should behave. The next cycle of a run reads it and writes testable claims, which then appear in t3pt_claim_list; this call returns before that, with `extraction` set to pending. Set `extract_claims` to false for background reading that should not be tested. The same text sent again updates the stored document instead of adding one. Use t3pt_finding_report for a bug, not a document.",
            vec![
                project_id(),
                req("title", "string", "Title of the document"),
                req("body", "string", "The full text in Markdown"),
                opt("doc_type", "string", "What it is, for example prd, api, design or terms"),
                opt("source_uri", "string", "Where it comes from, such as a file path or address").default(json!("mcp")),
                opt("extract_claims", "boolean", "False keeps it for reference without making claims").default(json!(true)),
            ],
            vec![
                req("id", "string", "Document ID"),
                req("sha512", "string", "SHA-512 of the text"),
                req("span_count", "integer", "Headings and paragraphs found"),
                opt("extraction", "string", "pending when a run will write claims from it, otherwise none"),
            ],
        ),
    ]
}

fn runs() -> Vec<McpToolDef> {
    vec![
        read(
            "t3pt_run_list",
            "List runs",
            "List test runs, newest first, with their state and cycle: all runs of one project, or the 50 most recent of every project when project_id is left out. Use it to find a run_id; use t3pt_run_get for one run you already know.",
            vec![opt("project_id", "string", "Only runs of this project (UUID, from t3pt_project_list)")],
            vec![list("runs", "The runs, newest first", run())],
        ),
        create(
            "t3pt_run_launch",
            "Start a test run",
            "Create a run and start it at once. AI agents then explore the project's surfaces, test its claims and report findings in the background, for minutes to hours, and use the configured model account. Returns immediately: follow it with t3pt_run_get, guide it with t3pt_run_steer, and end it with t3pt_run_control. It stops by itself after `max_cycles`, so a small number gives a quick first look. Needs a project with at least one surface. Every call starts another run, also with a name used before.",
            vec![
                project_id(),
                req("name", "string", "Name to recognise the run by, for example \"checkout before release 2.4\""),
                max_cycles(),
                opt("config", "object", "Settings for this run only; leave out to use the project's"),
            ],
            launched_run(),
        )
        .outside(),
        read(
            "t3pt_run_get",
            "Get a run",
            "Get the state and cycle of one run. Call it now and then to see whether a run is still active; `ended_at` is null until it ends. For what the run found use t3pt_finding_list, and for whether the product may be released use t3pt_gate_get.",
            vec![run_id()],
            run(),
        ),
        destroy(
            "t3pt_run_control",
            "Pause, resume or stop a run",
            "Pause, resume or stop one run. pause keeps everything and can be resumed. resume continues a paused run, also after the server restarted. stop ends the run; its findings and report stay. To change what the agents work on without stopping them, use t3pt_run_steer.",
            vec![
                run_id(),
                req("action", "string", "What to do with the run").one_of(&["pause", "resume", "stop"]),
            ],
            vec![ok(), req("state", "string", "State after the call: paused, running or stopped")],
        ),
        create(
            "t3pt_run_steer",
            "Guide a running test",
            "Give the agents of an active run an instruction in plain words, such as \"test the refund page next\". They read it at their next step, and it stays in the run's record. Without role and surface_id it goes to all agents. It cannot widen what they are allowed to open. To answer a question they asked, use t3pt_inbox_answer.",
            vec![
                run_id(),
                req("message", "string", "The instruction, 1 to 4,000 characters"),
                opt("role", "string", "Only this agent role, for example actor, input-fuzzer, red-team or judge"),
                surface_filter(),
                opt("issued_by", "string", "Name recorded as the sender").default(json!("mcp-operator")),
            ],
            vec![
                ok(),
                req("run_id", "string", "Run that received it"),
                opt("seq", "integer", "Position in the run's event record"),
                opt("role", "string?", "Role it was sent to, or null for all"),
                opt("surface_id", "string?", "Surface it is about, or null for all"),
            ],
        ),
        read(
            "t3pt_inbox_list",
            "List questions from the agents",
            "List the questions the agents asked a person, such as which test account to use. Work marked `blocking` waits for the answer. Use status open to see what still needs one, and answer with t3pt_inbox_answer.",
            vec![
                opt("project_id", "string", "Only questions of this project (UUID)"),
                opt("status", "string", "Only questions in this state; leave out for both").one_of(&["open", "answered"]),
            ],
            vec![list("items", "The questions", inbox_item())],
        ),
        change(
            "t3pt_inbox_answer",
            "Answer a question",
            "Answer one question from t3pt_inbox_list. The agents that wait for it continue with your answer. A later answer replaces an earlier one. Do not send passwords or keys: the answer is stored as plain text. For an instruction nobody asked for, use t3pt_run_steer.",
            vec![
                req("id", "string", "ID of the question, from t3pt_inbox_list"),
                req("answer", "string", "The answer: one of the offered options, or your own words"),
            ],
            vec![ok(), nested("item", "The question with its answer", inbox_item()).required()],
        ),
    ]
}

fn results() -> Vec<McpToolDef> {
    vec![
        read(
            "t3pt_finding_list",
            "List findings",
            "List the bugs found in a project, or in one run when only run_id is given. The other filters need project_id and narrow the list together. Each entry has its severity, status and steps to see it again. Use t3pt_finding_get for one finding and t3pt_report_get for a document to share.",
            vec![
                opt("project_id", "string", "Project to list (UUID). Needed unless run_id is given"),
                opt("run_id", "string", "Only findings of this run (UUID)"),
                opt("status", "string", "Only this status; confirmed means the Judge agent saw the bug again").one_of(FINDING_STATUS),
                opt("severity", "string", "Only this severity").one_of(SEVERITY),
                surface_filter(),
            ],
            vec![list("findings", "The findings that match", finding())],
        ),
        read(
            "t3pt_finding_get",
            "Get a finding",
            "Get one finding in full: what was seen, the steps to see it again, the stored evidence, the claims it breaks and its history. Use it before fixing a bug or changing its status. `id` is the full ID from t3pt_finding_list, not the title; an ID that does not exist is answered with an error, never with an empty finding.",
            vec![finding_id()],
            finding(),
        ),
        create(
            "t3pt_finding_report",
            "Report a bug",
            "Record a bug you saw yourself, as you saw it. It starts as a candidate and joins the project's newest run, so the project needs at least one run. If an open finding has the same title, that one is updated and `deduplicated` is true. Add causes and fixes later with t3pt_finding_update.",
            vec![
                project_id(),
                req("title", "string", "What is wrong, in one line"),
                req("description", "string", "What you saw and what you expected, without guessing the cause"),
                opt("severity", "string", "How bad it is for a user").one_of(SEVERITY).default(json!("medium")),
                opt("repro", "[string]", "Steps to see it again, one per item"),
            ],
            vec![
                req("id", "string", "ID of the new or existing finding"),
                req("deduplicated", "boolean", "True when an open finding with this title already existed"),
                opt("reopened", "boolean", "True when that finding was closed before and is open again"),
            ],
        ),
        change(
            "t3pt_finding_update",
            "Update a finding",
            "Change the status or severity of a finding, or add a note about its cause or fix. Give at least one of the three; what you leave out stays. Set status fixed only after you saw that the fix works. To accept a bug and let the release pass, use t3pt_finding_waive, which records who decided.",
            vec![
                finding_id(),
                opt("status", "string", "New status").one_of(FINDING_STATUS),
                opt("severity", "string", "New severity").one_of(SEVERITY),
                opt("note", "string", "Cause, fix or reason, added to the finding's history"),
            ],
            finding(),
        ),
        change(
            "t3pt_finding_waive",
            "Accept a finding",
            "Accept a known bug so that it no longer blocks the release gate. Only do this when a person has decided it: the reason and the name are recorded. The finding stays visible with status waived. For any other status use t3pt_finding_update.",
            vec![
                finding_id(),
                req("reason", "string", "Why the bug is acceptable"),
                opt("waived_by", "string", "Person who decided it").default(json!("mcp-operator")),
            ],
            vec![ok(), nested("finding", "The waived finding", finding()).required()],
        ),
        read(
            "t3pt_claim_list",
            "List claims",
            "List the claims of a project, which are single testable statements taken from its documents, each with its verdict. Use it to see what is proven, broken or not tested yet; a broken claim usually has a finding in t3pt_finding_list. `verdict` and `surface_id` narrow the list together; `rollup` still counts the whole project by verdict.",
            vec![
                project_id(),
                opt("verdict", "string", "Only claims with this verdict").one_of(VERDICT),
                surface_filter(),
            ],
            vec![
                list("claims", "The claims that match", claim()),
                nested("rollup", "Counts for the whole project", vec![
                    opt("total", "integer", "All claims"),
                    opt("stale", "integer", "Claims whose document changed after the verdict"),
                    opt("by_verdict", "object", "Number of claims for each verdict"),
                ]),
            ],
        ),
        read(
            "t3pt_gate_get",
            "Get the release decision",
            "Say whether the product may be released, according to one run. `latest_gate` is the decision made at the end of the last finished cycle, with its reasons, or null before the first one ends. `metrics` are counted at the moment you ask, so in an active run they can be newer than the decision. `run_id` picks the run: take the newest from t3pt_run_list; an unknown one is an error. To explain the decision to others use t3pt_report_get.",
            vec![run_id()],
            vec![
                req("run_id", "string", "Run that was judged"),
                nested("latest_gate", "The last decision, or null", vec![
                    req("passed", "boolean", "True when the product may be released"),
                    opt("reasons", "[string]", "Why it failed; empty when it passed"),
                    opt("cycle", "integer", "Cycle it was decided in"),
                    opt("created_at", "string", "When it was decided, ISO 8601"),
                ]).nullable(),
                nested("metrics", "Numbers at this moment", metrics()),
            ],
        ),
        read(
            "t3pt_report_get",
            "Get a run report",
            "Get the full report of one run: claims, findings, gate and verdict. json returns fields to work with; md and html return a document in `text`; junit returns XML in `text` for a build server; sarif returns fields for code scanning tools. For a few findings t3pt_finding_list is shorter.",
            vec![
                run_id(),
                opt("format", "string", "Form of the report").one_of(&["json", "md", "html", "sarif", "junit"]).default(json!("json")),
            ],
            vec![
                opt("text", "string", "The document, for md, html and junit"),
                opt("verdict", "string", "json: the result in one word"),
                opt("run_name", "string", "json: name of the run"),
                opt("summary", "object", "json: findings counted by severity and status"),
                opt("claims", "object", "json: claims counted by verdict, with coverage"),
                opt("findings", "array", "json: every finding with its steps"),
                nested("gate", "json: the release decision, or null", vec![
                    opt("passed", "boolean", "True when the product may be released"),
                    opt("reasons", "[string]", "Why it failed"),
                ]).nullable(),
                opt("version", "string", "sarif: format version"),
                opt("runs", "array", "sarif: results for code scanning tools"),
            ],
        ),
    ]
}
