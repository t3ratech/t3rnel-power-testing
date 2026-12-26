# T3rnel Power Testing for VS Code

See the test runs and findings of your own [T3rnel Power Testing](https://power-testing.t3ratech.co.zw) engine beside your code. It works in VS Code and in editors built on it, such as Cursor and Windsurf.

- Every project, its runs with their state, and the findings of each run, the worst first.
- Open a finding to read what was seen and the steps to see it again.
- Open the console in the browser for everything else.

## Set it up

1. [Install the engine](https://github.com/t3ratech/t3rnel-power-testing#install) and start it with `t3pt-server`.
2. Open **Power Testing** in the activity bar.
3. If your engine asks for a token, choose **Enter the token**. It is kept in the editor's secret storage and sent only to your engine.

The engine is expected at `http://127.0.0.1:8080`. Change `t3pt.apiUrl` in your user settings when yours is elsewhere; a workspace cannot change it.

The extension only reads. It sends nothing anywhere except to your engine.
