# Bug Zoo benchmark

The Bug Zoo is a small shop with 12 planted faults and a second version without them. A tool or a model
tests both versions without knowing which is which, and reports what it finds in its own words.
The pages of both versions use the same words and never say which one they are.

- **Recall** is the share of the 12 planted faults that were reported.
- **Precision** is the planted faults found, divided by those plus every fault reported on the version that has none.

`t3pt-bugzoo score` decides whether a report describes a planted fault, with fixed patterns and no model.
The faults and the patterns are public, so a model may have read them. Treat a score as a comparison of
hosts and models on simple faults, not as proof of how well they test your product.

## Test a model

```bash
cargo build -p t3rnel-power-testing-bugzoo --bin t3pt-bugzoo
MODEL_API_KEY=... node benchmarks/run.mjs --bugzoo target/debug/t3pt-bugzoo \
  --base https://api.example.com/v1 --model some-model --runs 3 --out result.json
```

The harness gives the model two tools, `http_request` and `report_fault`, the same list of pages and at
most 40 turns. Any service with an OpenAI-compatible chat API works. The result holds every report.

## Test any other tool

```bash
t3pt-bugzoo serve --port 4700            # with the faults
t3pt-bugzoo serve --port 4701 --clean    # without them
t3pt-bugzoo score reports.json
```

`reports.json` is `{"defective": [{"title": "...", "path": "/", "details": "..."}], "clean": []}`.
To have a result listed, open an issue with that file, the tool's version and how you ran it.

## Results

The published results are on [the benchmark page](https://power-testing.t3ratech.co.zw/benchmark). Every report behind
them is in [`results/`](results), so you can judge each false alarm yourself. All of them were made with `run.mjs`, three
runs per model. They compare models with the plain harness and say nothing about the engine.
