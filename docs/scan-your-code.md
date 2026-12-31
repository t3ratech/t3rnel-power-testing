# Scan your code without sending it anywhere

`t3pt-runner` scans a repository where the code already is: on your own machine or inside your own CI pipeline.
It looks for known vulnerable packages and unsafe configuration (Trivy), leaked secrets (Gitleaks) and unsafe code
(Semgrep).

The service receives three things: how many findings there are of each severity, which scanners ran, and a result
sealed to your project's key. Only the recovery key you were shown when you created the project opens that result.
Your code and the readable findings stay with you.

The scanners download their vulnerability lists and rules while they run, so the machine needs internet access.
These findings come from scanners alone, so none of them is marked as confirmed.

## Before you start

In the [portal](https://power-testing.t3ratech.co.zw):

1. Create a project and keep its recovery key somewhere safe. It is shown once.
2. Under **Scans**, connect your repository host and register the repository.

Choose **Your pipeline signs in** for the pipeline ways below, and **Your runner clones** for a runner of your own.

## In GitHub Actions

No secret is stored. GitHub signs a short-lived token that says which repository the job runs for.

```yaml
name: power-testing
on: [push]
jobs:
  scan:
    runs-on: ubuntu-latest
    permissions:
      contents: read
      id-token: write
    steps:
      - uses: actions/checkout@v4
      - uses: t3ratech/t3rnel-power-testing-action@v0.1.9
        with:
          organisation: YOUR-ORGANISATION-ID
          fail-on: high
```

## In GitLab CI

Set the CI/CD variable `T3PT_ORGANISATION` to your organisation ID, then:

```yaml
include:
  - remote: https://raw.githubusercontent.com/t3ratech/t3rnel-power-testing/v0.1.9/packaging/ci/gitlab.yml
```

## In Bitbucket Pipelines

Register the repository under its UUID, which is in the repository settings under **OpenID Connect**.

```yaml
pipelines:
  default:
    - step:
        name: Power Testing
        image: ghcr.io/t3ratech/t3pt-runner:0.1.9
        oidc:
          audiences:
            - https://power-testing.t3ratech.co.zw/org/YOUR-ORGANISATION-ID
        script:
          - t3pt-runner ci --organisation YOUR-ORGANISATION-ID
```

## On your own machine

A runner asks the service for your organisation's queued scans, one at a time. A push queues a scan when you add the
connection's webhook to your repository; you can also start one from the portal.

Make an API token with the write scope in the portal, then register the machine once:

```bash
T3PT_API_TOKEN=... t3pt-runner register --name build-server
```

Then start it. The address says how this machine reaches your repositories, and Git uses the access it already has:

```bash
t3pt-runner run --clone-url 'https://github.com/{repo}.git'
```

The container image has the scanners in it. Without it, install `trivy`, `gitleaks` and `semgrep` yourself; a
scanner that is missing is skipped, and the result lists the ones that ran.

```bash
docker run -d --restart unless-stopped -v t3pt-runner:/home/runner/.t3pt \
  ghcr.io/t3ratech/t3pt-runner:0.1.9 run --clone-url 'https://github.com/{repo}.git'
```

## Read a result

Download the sealed result from the portal and open it with the project's recovery key:

```bash
t3pt-runner open result.json --recovery-key recovery.key
```

A scan that could not finish is shown as failed, never as clean. Its sealed result says why.
