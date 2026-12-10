# Database flow page

A page that steps through every write the Rust daemon makes to its database
during one chat's life. It is recorded from a real run, not drawn by hand:
`orcd` with the fake ACP agent, driven through the HTTP API, with every table
copied after each write.

```bash
node rust/tools/db-flow/run.mjs
# → rust/target/db-flow/database-flow.html
```

Open the output in a browser. It is one self-contained file. Use the arrow
keys or the slider to move between moments, and click a row to see all of it.

Needs Node 24 or newer (for `node:sqlite`), `git` and `cargo`. It costs no
tokens, because the agent is `fake-acp-agent`.

| Option | Effect |
| --- | --- |
| `--out <file>` | Where to write the page (default `rust/target/db-flow/database-flow.html`) |
| `--json <file>` | Also write the raw recording |
| `--skip-build` | Use the binaries already in `rust/target/debug` |
| `--keep` | Keep the run's throwaway home and repository, to look at the database yourself |

## The scenario

1. Start the daemon.
2. Add a project.
3. Start a chat with a first message.
4. Send a message that needs permission.
5. Approve it.
6. Change the model and permission mode.
7. Stream a long reply.
8. Interrupt it.
9. Quit.
10. Start again.
11. Send a message, which resumes the chat.
12. End the chat.

## Files

| File | What it does |
| --- | --- |
| `run.mjs` | The command: builds the binaries, records, writes the page, checks it. |
| `record.mjs` | Runs the scenario against the real daemon and copies the tables after each step. While a step runs, it also copies them each time a `change_log` row commits. |
| `page.mjs` | Embeds the recording in the template. Its check renders every moment against a stub DOM and fails on `undefined`/`NaN` or a step with no explanation. |
| `template.html` | The page. `META` holds the written explanation of each step. |

## When the backend changes

Run it again. The tables, rows, changes and API calls on the page all come
from the recording, so they are always current. Only the explanation for each
step in `template.html` (`META`) is written by hand. Update it when a step's
behaviour changes. If you add a step to `record.mjs`, add its id to `STEP_IDS`
and give it an entry in `META`; the check fails until you do.

Writes that commit within a millisecond or two of each other can share one
moment on the page.
