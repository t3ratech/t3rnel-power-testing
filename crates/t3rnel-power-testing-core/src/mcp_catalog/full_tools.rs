//! Tools for administration and for looking inside a run. Listed only in the `full` profile.

use super::fields::*;
use super::schema::*;
use super::McpToolDef;
use serde_json::json;

pub(super) fn tools() -> Vec<McpToolDef> {
    let mut all = system();
    all.extend(projects());
    all.extend(journeys());
    all.extend(runs());
    all.extend(knowledge());
    all.extend(tests());
    all.extend(chat_and_sync());
    all
}

fn text_id(description: &str) -> Field {
    req("id", "string", description)
}

fn persona() -> Vec<Field> {
    vec![
        req("id", "string", "Persona ID"),
        req("name", "string", "Persona name"),
        opt("role", "string?", "Role in the product, or null"),
        opt("credential_refs", "[string]", "Names of the vault entries it signs in with"),
        opt("locale", "string?", "Language, or null"),
        opt("theme", "string?", "light or dark, or null"),
    ]
}

fn journey() -> Vec<Field> {
    vec![
        req("id", "string", "Journey ID"),
        req("name", "string", "Journey name"),
        opt("intent", "string?", "What it proves, or null"),
        opt("variant", "string", "Variant, for example happy or invalid"),
        opt("steps", "array", "The steps in order"),
        opt("claim_ids", "[string]", "Claims it proves"),
    ]
}

fn schedule() -> Vec<Field> {
    vec![
        req("id", "string", "Schedule ID"),
        req("name", "string", "Schedule name"),
        opt("cron_expr", "string?", "Five-field cron expression in UTC, or null"),
        opt("interval_secs", "integer?", "Seconds between runs, or null"),
        req("enabled", "boolean", "False while it is paused"),
        opt("next_run_at", "string", "Next start, ISO 8601"),
        opt("last_run_id", "string?", "Last run it started, or null"),
    ]
}

fn system() -> Vec<McpToolDef> {
    vec![
        read("t3pt_system_health", "Check that the server answers",
            "Check that the t3pt server and its database answer, and whether the model provider is failing now. Quick enough to call often; t3pt_system_check examines the whole installation.",
            vec![],
            vec![req("status", "string", "ok when the server works"), opt("version", "string", "Server version"), opt("backend", "string", "Database in use")]),
        read("t3pt_system_version", "Get the server version",
            "Get the version of the t3pt server and of its API. Use it to report a problem or to check an upgrade.",
            vec![],
            vec![req("name", "string", "Program name"), req("version", "string", "Program version"), opt("api_version", "string", "API version"), opt("backend", "string", "Database in use")]),
        read("t3pt_system_probes", "Check drivers and model access",
            "Check only the drivers, the model access and the security settings, without the host checks of t3pt_system_check. Returns no secrets.",
            vec![],
            vec![opt("database", "object", "Whether the database is healthy"), opt("security", "object", "Vault and sign-in settings"), opt("llm", "object", "Whether a model is configured, and from where"), drivers()]),
        read("t3pt_vault_list", "List stored secrets",
            "List the secrets in the encrypted vault by name, provider and date. The values are never returned. Use the names in t3pt_persona_create.",
            vec![],
            vec![list("entries", "Vault entries without their values", vec![req("name", "string", "Entry name"), opt("provider", "string", "What it is for"), opt("hint", "string?", "Masked hint of the value, or null"), opt("updated_at", "string", "Last change, ISO 8601")])]),
        change("t3pt_vault_set", "Store a secret",
            "Encrypt a password or API key and store it under a name; an existing entry with that name is replaced. The value passes through this conversation, so prefer `t3pt vault` in a terminal for important keys.",
            vec![req("name", "string", "Name to refer to it by"), req("secret", "string", "The value to encrypt"), opt("provider", "string", "What it is for, for example openai or persona").default(json!("openai"))],
            vec![opt("entry", "object", "The stored entry without its value")]),
        destroy("t3pt_vault_delete", "Delete a secret",
            "Delete one vault entry for good. Personas that sign in with it can no longer do so. See the names with t3pt_vault_list.",
            vec![req("name", "string", "Name of the entry")],
            vec![opt("deleted", "boolean", "True when an entry was removed")]),
        read("t3pt_setting_list", "List settings",
            "List the server settings that may be changed, their saved values and the values in use. Secrets are not settings; see t3pt_vault_list.",
            vec![],
            vec![opt("allowlist", "[string]", "Settings that may be changed"), opt("settings", "array", "Saved settings"), opt("persisted", "object", "Saved values by name"), opt("active", "object", "Values in use by name")]),
        change("t3pt_setting_set", "Change a setting",
            "Save a new value for one server setting. Only names in the allowlist of t3pt_setting_list are accepted. It applies to every project.",
            vec![req("key", "string", "Setting name, for example T3PT_BROWSER_DRIVER"), req("value", "string", "New value")],
            vec![ok(), opt("key", "string", "Setting that changed"), opt("value", "string", "Value now saved")]),
        destroy("t3pt_setting_reset", "Reset a setting",
            "Remove the saved value of one setting so that its default applies again. To give it another value, use t3pt_setting_set.",
            vec![req("key", "string", "Setting name, from t3pt_setting_list")],
            vec![opt("deleted", "boolean", "True when a saved value was removed"), opt("key", "string", "Setting that was reset")]),
        read("t3pt_agent_list", "List agent roles",
            "List the agent roles, what each does and the workers registered now. Use a role name in t3pt_run_steer.",
            vec![],
            vec![
                list("roles", "All roles", vec![req("role", "string", "Role name"), opt("title", "string", "Display name"), opt("summary", "string", "What it does"), opt("tools", "[string]", "Tools it may use")]),
                opt("registered", "array", "Agents registered with this server"),
            ]),
    ]
}

fn projects() -> Vec<McpToolDef> {
    vec![
        read("t3pt_project_get", "Get a project",
            "Get one project with its settings. Read it before t3pt_project_update, which replaces all settings at once.",
            vec![project_id()], project()),
        change("t3pt_project_update", "Replace project settings",
            "Replace the settings of a project. Keys you leave out go back to their defaults, so start from the config that t3pt_project_get returns.",
            vec![project_id(), req("config", "object", "The complete new settings: scope_allow, scope_deny, browser_driver, browser, repo_roots, emitters, gate, defaults")],
            project()),
        change("t3pt_project_baseline_set", "Choose the baseline run",
            "Choose the run that later runs are compared with, or clear it by leaving out run_id. The comparison appears in t3pt_rating_get.",
            vec![project_id(), opt("run_id", "string", "Run to compare with (UUID); leave out to clear")],
            vec![nested("project", "The changed project", project()).required(), opt("baseline_run_id", "string?", "Baseline now set, or null")]),
        change("t3pt_scope_verify", "Prove control of an address",
            "Prove that you control an address before agents attack it. well_known reads /.well-known/t3pt-ownership there and dns_txt reads the TXT record _t3pt.<host>; both look for expected_token. attestation then issues a signed, time-limited permission. `verified` is false when the token was not found.",
            vec![
                project_id(),
                req("target_url", "string", "Address to prove, with http:// or https://"),
                opt("mode", "string", "How to prove it").one_of(&["well_known", "dns_txt", "attestation"]).default(json!("well_known")),
                opt("expected_token", "string", "Token you placed there; needed for well_known and dns_txt"),
                opt("env", "string", "local allows a private address on a local-only server").one_of(ENVIRONMENT),
                opt("hours", "integer", "How long the proof counts").range(1, 720).default(json!(24)),
            ],
            vec![req("verified", "boolean", "True when control was proven"), opt("mode", "string", "Method used"), opt("project_id", "string", "Project it counts for"), opt("attestation_id", "string?", "ID of the stored proof, or null")]).outside(),
        read("t3pt_rating_get", "Get project ratings",
            "Get grades for a project in ten categories, for each module and surface, and the change since the baseline run. t3pt_gate_get gives the plain yes or no for a release.",
            vec![project_id(), opt("run_id", "string", "Rate this run (UUID); leave out for the latest")],
            vec![opt("overall_grade", "string?", "Letter grade, or null"), opt("overall_score", "number?", "Score from 0 to 100, or null"), opt("insufficient_data", "boolean", "True when too little was tested to trust the grade"), opt("cells", "array", "Grade, coverage and findings for each category, module and surface"), opt("baseline_diff", "object?", "Change since the baseline, or null")]),
        change("t3pt_surface_update", "Change a surface",
            "Change the address, kind, driver or environment of a surface. What you leave out stays; an empty base, package or driver clears it. Add a new one with t3pt_surface_create.",
            vec![
                project_id(),
                req("surface_id", "string", "Surface to change (UUID), from t3pt_surface_list"),
                opt("name", "string", "New name"), opt("kind", "string", "New kind, as in t3pt_surface_create"),
                opt("base", "string", "New address"), opt("package", "string", "New package name or bundle ID"),
                opt("driver", "string", "New browser driver: t3rnel, playwright-mcp, cdp or flutter-web"),
                opt("env", "string", "New environment").one_of(ENVIRONMENT),
                opt("proxy", "boolean", "Send its traffic through the recording proxy"),
            ],
            surface()),
        read("t3pt_surface_summary_get", "Get the state of a surface",
            "Get everything about one surface at once: its latest run, observations, findings, claims and grades. The answer can be long; for one kind of result, filter t3pt_finding_list or t3pt_claim_list by surface.",
            vec![project_id(), opt("surface", "string", "Surface ID, name or kind, for example web.consumer. Needed unless surface_id is given"), opt("surface_id", "string", "Same as surface")],
            vec![
                nested("surface", "The surface", surface()).required(),
                opt("latest_run", "object?", "Latest run, or null"), opt("observations", "array", "What the agents saw, at most 40"),
                list("findings", "Findings on this surface", finding()), list("claims", "Claims about this surface", claim()),
                opt("rating_cells", "array", "Grades for this surface"), opt("counts", "object", "Number of each kind"),
            ]),
        read("t3pt_document_list", "List documents",
            "List the specifications of a project with type, size and checksum, but without their text. Read the text with t3pt_document_span_list; add one with t3pt_document_add.",
            vec![project_id()],
            vec![list("documents", "The project's documents", vec![req("id", "string", "Document ID"), req("title", "string", "Title of the document"), opt("doc_type", "string?", "Type, or null"), opt("source_uri", "string", "Where it came from"), opt("span_count", "integer", "Headings and paragraphs"), opt("sha512", "string", "SHA-512 of the text")])]),
        read("t3pt_document_span_list", "Read a document",
            "Read a stored document as its headings and paragraphs, each with the ID that claims refer to.",
            vec![req("document_id", "string", "Document to read (UUID), from t3pt_document_list")],
            vec![opt("spans", "array", "Headings and paragraphs in order").required()]),
        read("t3pt_claim_get", "Get a claim",
            "Get one claim with its verdict, the reason for it and the sentence it comes from. Use t3pt_claim_list to find the ID.",
            vec![text_id("Claim ID (UUID), from t3pt_claim_list")], claim()),
        change("t3pt_claim_verdict_set", "Set the verdict of a claim",
            "Record the verdict of a claim you tested yourself; it replaces the current verdict and counts in the release gate. Agents set verdicts on their own during a run.",
            vec![text_id("Claim ID (UUID), from t3pt_claim_list"), req("verdict", "string", "Result of the test").one_of(VERDICT), opt("reason", "string", "What shows it"), opt("covered_by", "[string]", "Journeys or tests that prove it")],
            vec![ok(), nested("claim", "The changed claim", claim()).nullable()]),
    ]
}

fn journeys() -> Vec<McpToolDef> {
    vec![
        read("t3pt_persona_list", "List personas",
            "List the personas of a project: the kinds of user the agents act as, with the names of their stored sign-ins.",
            vec![project_id()], vec![list("personas", "The project's personas", persona())]),
        create("t3pt_persona_create", "Add a persona",
            "Add a kind of user for the agents to act as. Store its sign-in with t3pt_vault_set first and pass only the entry names here, never a password.",
            vec![
                project_id(), req("name", "string", "Name, for example \"shop owner\""), opt("role", "string", "Role in the product"),
                opt("credential_refs", "[string]", "Names of vault entries to sign in with"), opt("locale", "string", "Language, for example en-GB"),
                opt("theme", "string", "light or dark"), opt("viewport", "string", "Screen size, for example 390x844"), opt("notes", "string", "Anything else the agents should know"),
            ],
            persona()),
        read("t3pt_journey_list", "List journeys",
            "List the journeys of a project. A journey is a fixed sequence of steps that proves one or more claims. Run one with t3pt_journey_run.",
            vec![project_id()], vec![list("journeys", "The project's journeys", journey())]),
        create("t3pt_journey_create", "Add a journey",
            "Store a journey: steps on screens and APIs with checks between them. It does nothing until t3pt_journey_run or a run uses it.",
            vec![
                project_id(), req("name", "string", "Name of the journey"), opt("variant", "string", "Which case it tests, for example happy, invalid or empty").default(json!("happy")),
                opt("intent", "string", "What it proves, in one sentence"),
                opt("steps", "array", "Steps in order. Each has an ID and a hop, such as ui (surface, goal), api (method, path, body), db_assert, wait or check"),
                opt("claim_ids", "[string]", "Claims it proves (UUIDs)"),
            ],
            journey()),
        create("t3pt_journey_run", "Run a journey",
            "Run one stored journey now and wait for its result. It opens the project's surfaces and may create data there, within the project's allowed addresses. Attacks are refused. To let agents explore freely, use t3pt_run_launch.",
            vec![
                req("journey_id", "string", "Journey to run (UUID), from t3pt_journey_list"),
                opt("run_id", "string", "Add the result to this run (UUID); leave out to make a new run"),
                opt("action_class", "string", "Kind of action you intend, for example read or write_safe. hostile is refused; other values change nothing"),
            ],
            vec![
                req("journey_id", "string", "Journey that ran"), req("run_id", "string", "Run that holds the result"),
                req("verified", "boolean", "True when every step and check passed"),
                Field::any("failure", "What failed first, or null"), Field::any("trace", "Every step with what was seen"),
            ]).outside(),
        read("t3pt_schedule_list", "List schedules",
            "List the schedules that start runs of a project by themselves, with the next start of each.",
            vec![project_id()], vec![list("schedules", "The project's schedules", schedule())]),
        create("t3pt_schedule_create", "Add a schedule",
            "Start runs of a project by themselves, by a cron expression or at an interval; give one of the two. Each run uses the model account. For a single run now, use t3pt_run_launch.",
            vec![
                project_id(), req("name", "string", "Name of the schedule"),
                opt("cron_expr", "string", "Five-field cron expression in UTC, for example \"0 2 * * *\""),
                opt("interval_secs", "integer", "Seconds between starts, instead of cron_expr"), max_cycles(),
                opt("enabled", "boolean", "False creates it paused").default(json!(true)),
            ],
            vec![nested("schedule", "The new schedule", schedule()).required()]),
        change("t3pt_schedule_set_enabled", "Pause or resume a schedule",
            "Pause or resume a schedule without losing it. Runs already started go on. To remove it, use t3pt_schedule_delete.",
            vec![text_id("Schedule ID (UUID), from t3pt_schedule_list"), req("enabled", "boolean", "True to resume, false to pause")],
            vec![nested("schedule", "The changed schedule", schedule()).required()]),
        destroy("t3pt_schedule_delete", "Delete a schedule",
            "Delete a schedule for good. Runs it started stay. To stop it for a while, use t3pt_schedule_set_enabled.",
            vec![text_id("Schedule ID (UUID), from t3pt_schedule_list")], vec![ok()]),
    ]
}

fn runs() -> Vec<McpToolDef> {
    vec![
        create("t3pt_run_create", "Create a run without starting it",
            "Create a run as a draft, so that it can be prepared before t3pt_run_start starts it. To create and start in one call, use t3pt_run_launch.",
            vec![project_id(), req("name", "string", "Name of the run"), max_cycles(), opt("auto_start", "boolean", "True starts it at once, like t3pt_run_launch").default(json!(false)), opt("config", "object", "Settings for this run only")],
            launched_run()).outside(),
        change("t3pt_run_start", "Start a draft run",
            "Start a run that t3pt_run_create made. The agents work in the background and use the model account. A paused run is resumed with t3pt_run_control.",
            vec![run_id()], vec![ok(), opt("run_id", "string", "Run that started"), opt("started", "boolean", "True when agents have started")]).outside(),
        destroy("t3pt_run_stop_all", "Stop every run",
            "Emergency stop: end all active, paused and draft runs of every project on this server. Findings stay. To end one run, use t3pt_run_control.",
            vec![], vec![ok(), req("stopped_count", "integer", "Runs that were stopped"), opt("stopped_runs", "[string]", "Their IDs")]),
        change("t3pt_run_state_set", "Repair the state of a run",
            "Write the state of a run directly, to repair one that no longer matches reality after a crash. It does not start or stop agents; for that use t3pt_run_control.",
            vec![run_id(), req("state", "string", "State to write").one_of(&["draft", "preflight", "mapping", "running", "saturating", "gated", "stopped", "failed", "paused"]), opt("cycle", "integer", "Cycle to write; leave out to keep it")],
            vec![ok(), req("state", "string", "State now stored")]),
        read("t3pt_run_task_list", "List the tasks of a run",
            "List the tasks the agents of a run have done, are doing or will do. Use it to see why a run seems slow or stuck.",
            vec![run_id()],
            vec![list("tasks", "The run's tasks", vec![req("id", "string", "ID of the task"), req("kind", "string", "Kind of work"), req("state", "string", "Task state"), opt("agent_id", "string?", "Agent working on it, or null"), opt("cycle", "integer", "Cycle it belongs to"), opt("status_message", "string?", "Latest message, or null")])]),
        read("t3pt_run_observation_list", "List what the agents saw",
            "List the pages and responses the agents recorded in a run: address, title, errors and stored screenshots. Fetch a file with t3pt_artefact_get.",
            vec![run_id(), surface_filter(), opt("limit", "integer", "Most entries to return").range(1, 500).default(json!(100))],
            vec![list("observations", "What was seen, newest first", vec![req("id", "string", "Observation ID"), opt("url", "string?", "Address, or null"), opt("surface_id", "string?", "Surface, or null"), opt("summary", "object", "Title, headings and error counts"), opt("artefacts", "array", "Stored files with their SHA-512"), opt("captured_at", "string", "When, ISO 8601")])]),
        read("t3pt_run_event_list", "Read the event record of a run",
            "Read the tamper-evident event record of a run in order. Pass the last seq you saw as since_seq to continue from there.",
            vec![run_id(), opt("since_seq", "integer", "Only events after this position").default(json!(0)), opt("limit", "integer", "Most events to return").default(json!(200))],
            vec![list("events", "The events in order", vec![req("seq", "integer", "Position in the record"), req("kind", "string", "What happened, for example finding_confirmed"), opt("payload", "object", "Details of the event, by kind"), opt("ts_wall", "string", "When, ISO 8601"), opt("hash_chain", "string", "Hash that links it to the event before")])]),
        change("t3pt_finding_note", "Add a note to a finding",
            "Add a cause, a fix or a release to the history of a finding and change nothing else. t3pt_finding_update can do the same together with a new status.",
            vec![finding_id(), req("note", "string", "Text to add")], vec![ok(), opt("id", "string", "Finding that got the note")]),
        read("t3pt_artefact_get", "Get a stored file",
            "Get a file that a run stored, such as a screenshot, log or trace, by its SHA-512. The hash is in t3pt_finding_get and t3pt_run_observation_list.",
            vec![req("sha", "string", "SHA-512 of the file, in hex")], vec![opt("text", "string", "The content, when it is text")]),
        create("t3pt_inbox_ask", "Ask a person",
            "Put a question for a person in the project's inbox. The answer appears in t3pt_inbox_list once somebody gives it.",
            vec![project_id(), req("question", "string", "The question"), opt("run_id", "string", "Run it is about (UUID)"), opt("blocking", "boolean", "True when work must wait for the answer").default(json!(false)), opt("options", "[string]", "Suggested answers")],
            vec![req("id", "string", "ID of the question")]),
    ]
}

fn knowledge() -> Vec<McpToolDef> {
    let entry = || vec![opt("title", "string", "Title of the lesson"), opt("body", "string", "The lesson"), opt("tags", "[string]", "Tags it can be found by")];
    let version = || vec![req("id", "string", "Version ID"), opt("subject", "string", "Role it is for, or constitution"), opt("version", "integer", "Version number"), opt("status", "string", "proposed, active, rejected or replaced")];
    vec![
        read("t3pt_knowledge_search", "Search lessons",
            "Search what earlier runs learned about a project, such as how to sign in or which page is slow. To read all of it, use t3pt_knowledge_list.",
            vec![project_id(), req("q", "string", "Words to look for"), opt("limit", "integer", "Most results to return").range(1, 200).default(json!(10))],
            vec![list("hits", "Lessons that match, best first", entry())]),
        read("t3pt_knowledge_list", "List lessons",
            "List every active lesson of a project. To find something specific, use t3pt_knowledge_search.",
            vec![project_id()], vec![list("entries", "Active lessons", entry())]),
        create("t3pt_knowledge_add", "Add a lesson",
            "Add a lesson that agents will read in later runs of the project. It is checked for secrets and unsafe text first; `decision` says whether it was accepted, and `id` is null when it was not.",
            vec![project_id(), req("title", "string", "Lesson in one line"), req("body", "string", "What to know and why"), opt("tags", "[string]", "Tags to find it by"), opt("diff", "string", "Code change it is based on"), opt("write_to_pack", "boolean", "True also writes it to the knowledge pack folder").default(json!(false))],
            vec![opt("decision", "object", "Whether it was accepted, and why"), opt("id", "string?", "ID of the lesson, or null")]),
        read("t3pt_prompt_list", "List prompt versions",
            "List all versions of the agents' instructions with their test results. For the text in use now, use t3pt_prompt_active_get.",
            vec![opt("subject", "string", "Only this role, or constitution for the shared rules")], vec![list("versions", "Prompt versions", version())]),
        read("t3pt_prompt_active_get", "Get the instructions in use",
            "Get the custom instructions in use, by role. A role that is not listed uses the built-in text.",
            vec![], vec![req("active", "object", "Text by role")]),
        create("t3pt_prompt_propose", "Propose new instructions",
            "Propose new instructions for an agent role and test them at once. Nothing changes until t3pt_prompt_approve accepts the version.",
            vec![req("subject", "string", "Role to change, or constitution for the shared rules"), req("body", "string", "The full new text"), opt("proposed_by", "string", "Name recorded as the author").default(json!("operator"))],
            vec![req("id", "string", "Version ID"), opt("lint", "object", "Result of the text checks"), opt("eval", "object", "Result of the behaviour tests")]),
        change("t3pt_prompt_approve", "Approve instructions",
            "Put a proposed version into use for every project. It is refused unless both of its tests passed. Reject one with t3pt_prompt_reject.",
            vec![text_id("Version ID (UUID), from t3pt_prompt_list"), opt("decided_by", "string", "Person who decided")], vec![req("approved", "boolean", "True when it is in use")]),
        change("t3pt_prompt_reject", "Reject instructions",
            "Turn down a proposed version, so that it cannot be approved later. The version in use stays.",
            vec![text_id("Version ID (UUID), from t3pt_prompt_list"), opt("decided_by", "string", "Person who decided")], vec![req("rejected", "boolean", "True when it was turned down")]),
    ]
}

fn tests() -> Vec<McpToolDef> {
    vec![
        read("t3pt_test_list", "List regression tests",
            "List the regression tests written from proven journeys, with the framework and file of each and whether it caught a planted bug.",
            vec![project_id()], vec![opt("tests", "array", "The project's tests").required()]),
        create("t3pt_test_register", "Register a regression test",
            "Record a test file that already exists, so that the project tracks it. It does not write the file. Check it with t3pt_test_sabotage next.",
            vec![
                project_id(), req("name", "string", "Test name"),
                opt("emitter", "string", "Framework of the test").one_of(&["playwright", "maestro", "native-runner", "k6", "http"]).default(json!("playwright")),
                opt("repo_path", "string", "Folder of the repository"), opt("rel_path", "string", "Path of the file inside it, in a test folder"),
                opt("claim_ids", "[string]", "Claims it proves (UUIDs)"), opt("journey_id", "string", "Journey it comes from (UUID)"),
            ],
            vec![req("id", "string", "ID of the new test")]),
        change("t3pt_test_sabotage", "Check that a test can fail",
            "Check that a test would notice a bug, by changing copies of its source and seeing whether each change is caught. The file itself is not touched; the result is stored with the test.",
            vec![text_id("Test ID (UUID), from t3pt_test_list"), project_id(), opt("source", "string", "Source to check; leave out to read the registered file")],
            vec![req("passed", "boolean", "True when the changes were caught")]),
        read("t3pt_bugzoo_run", "Measure the checks",
            "Measure the built-in checks against Bug Zoo, a small website with known bugs that this tool starts on this computer. defective shows how many bugs are found; clean shows false alarms. It does not touch your product.",
            vec![opt("mode", "string", "Which version of the site to test").one_of(&["defective", "clean"]).default(json!("defective"))],
            vec![opt("mode", "string", "Version tested"), req("recall", "number", "Share of planted bugs found, 0 to 1"), req("precision", "number", "Share of reports that were right, 0 to 1"), opt("false_positive_rate", "number", "Share of false alarms, 0 to 1"), opt("missed_check_ids", "[string]", "Checks that missed their bug"), opt("total_seeded", "integer", "Bugs planted")]),
        read("t3pt_interposer_rule_list", "List proxy rules",
            "List the rules of the recording proxy, which adds headers to requests for chosen hosts.",
            vec![], vec![opt("rules", "array", "The rules with their IDs").required()]),
        create("t3pt_interposer_rule_create", "Add a proxy rule",
            "Make the recording proxy add headers to requests for one host, for example to mark test traffic. The host must be exact; wildcards are refused.",
            vec![req("host", "string", "Exact host name"), opt("path_regex", "string", "Only paths that match this regular expression"), opt("headers", "object", "Headers to add, by name"), opt("persona", "string", "Only traffic of this persona")],
            vec![opt("rule", "object", "The new rule").required()]),
        destroy("t3pt_interposer_rule_delete", "Delete a proxy rule",
            "Delete one proxy rule for good. See the IDs with t3pt_interposer_rule_list.",
            vec![req("id", "integer", "ID of the rule to delete")], vec![ok()]),
        read("t3pt_interposer_request_list", "List recorded requests",
            "List the latest requests that passed the recording proxy. Use it to see what a page really sent.",
            vec![opt("limit", "integer", "Most requests to return").range(1, 500).default(json!(100))], vec![opt("requests", "array", "Requests, newest first").required()]),
    ]
}

fn chat_and_sync() -> Vec<McpToolDef> {
    let cloud = || opt("cloud_project_id", "string", "Project ID in the customer portal; needed the first time only");
    let stack = || opt("stack_tag", "string", "Technology of the product, for example rust or web");
    let thread = || req("thread_id", "string", "Chat thread (UUID), from t3pt_chat_thread_list");
    vec![
        read("t3pt_chat_thread_list", "List chats", "List the chats between people and agents. Read one with t3pt_chat_message_list.",
            vec![opt("project_id", "string", "Only chats of this project (UUID)")], vec![opt("threads", "array", "The chats").required()]),
        create("t3pt_chat_thread_create", "Start a chat", "Start an empty chat with the agents and return its ID for t3pt_chat_message_send.",
            vec![opt("project_id", "string", "Project it is about (UUID)"), opt("run_id", "string", "Run it is about (UUID)"), opt("title", "string", "Title of the chat").default(json!("Operator session"))],
            vec![opt("thread", "object", "The new chat with its ID").required()]),
        read("t3pt_chat_message_list", "Read a chat", "Read all messages of one chat, oldest first. Get the ID of the chat from t3pt_chat_thread_list.",
            vec![thread()], vec![opt("messages", "array", "The messages").required()]),
        create("t3pt_chat_message_send", "Send a chat message",
            "Send a message to an agent and wait for its answer, which uses the model account. With an active run_id the message also guides that run, and text that starts with / is a command. To guide a run without a chat, use t3pt_run_steer.",
            vec![thread(), req("body", "string", "The message"), opt("role_target", "string", "Agent role that answers").default(json!("conductor")), opt("project_id", "string", "Project it is about (UUID)"), opt("run_id", "string", "Active run to guide (UUID)")],
            vec![opt("user_message", "object", "Your message as stored"), opt("assistant_message", "object", "The answer").required()]).outside(),
        read("t3pt_sync_status", "Get the state of cloud sync",
            "Say whether encrypted cloud sync is set up, and how many findings and lessons are here and in the cloud. Changes nothing.",
            vec![opt("project_id", "string", "Count this project's items (UUID)")],
            vec![opt("cloud_url", "string", "Cloud service"), opt("vault_master_key", "boolean", "True when the encryption key exists here"), opt("cloud_token", "boolean", "True when a portal token is set"), opt("cloud_project_id", "string?", "Linked cloud project, or null"), opt("cloud_items", "integer?", "Items in the cloud, or null"), opt("cloud_error", "string?", "Why the cloud did not answer, or null")]),
        change("t3pt_sync_push", "Copy to the cloud",
            "Encrypt a project's findings and lessons on this computer and store them in its cloud copy. Addresses and secrets are removed first. Needs a plan with sync. Get them on another computer with t3pt_sync_pull.",
            vec![project_id(), cloud(), stack()],
            vec![req("pushed", "integer", "Items stored"), opt("unchanged", "integer", "Items already there"), opt("skipped_invalid", "integer", "Items left out")]).outside(),
        change("t3pt_sync_pull", "Copy from the cloud",
            "Fetch a project's cloud copy, decrypt it on this computer and add what is new as lessons. Nothing here is overwritten. The opposite of t3pt_sync_push.",
            vec![project_id(), cloud(), stack(), opt("limit", "integer", "Most items to fetch")],
            vec![req("imported", "integer", "Lessons added"), opt("skipped_duplicate", "integer", "Items already here"), opt("unreadable", "integer", "Items this computer's key cannot open"), opt("titles", "[string]", "Titles of the added lessons")]).outside(),
        destroy("t3pt_sync_delete", "Delete from the cloud",
            "Delete a project's items from its cloud copy for good. The copy on this computer stays.",
            vec![project_id(), req("filter", "object", "What to delete: {\"kind\":\"project\"} for all, {\"kind\":\"item\",\"id\":…}, {\"kind\":\"stack\",\"stack_tag\":…}, or {\"kind\":\"date_range\",\"from\":…,\"to\":…} with ISO 8601 times")],
            vec![req("deleted", "integer", "Items deleted")]).outside(),
        create("t3pt_script_run", "Run a script over the tools",
            "Run a short JavaScript-like script that calls these tools as t3pt.<name>(args) and returns only what you need, which saves many calls. It runs in a sandbox with step and time limits, without files or network, and can change data like the tools it calls.",
            vec![req("script", "string", "The script; its return value is the result"), opt("params", "object", "Values the script reads as params")],
            vec![ok(), Field::any("result", "What the script returned"), opt("steps", "integer", "Steps used"), opt("sdk_calls", "integer", "Tool calls made")]),
    ]
}
