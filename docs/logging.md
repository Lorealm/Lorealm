# Logging and profiling

> AI Disclosure: This document was authored with the help of Claude.

The server writes logs to stdout. It can also write a profiling trace that shows where each
request spent its time.

## Settings

All settings are environment variables. They can also go in `.env`.

| Variable | Default | Effect |
| --- | --- | --- |
| `RUST_LOG` | `info` | Which logs to show. |
| `LOREALM_LOG_FORMAT` | `pretty` | `pretty` for people, `json` for log tools. |
| `LOREALM_LOG_SPANS` | off | `1` adds a log line with the duration of each finished span. |
| `LOREALM_TRACE_FILE` | off | Path to write a profiling trace to. |
| `LOREALM_TRACE_FILTER` | `debug` | Which spans go into the trace. Same syntax as `RUST_LOG`. |

`RUST_LOG` takes a level, or a level per crate:

```sh
RUST_LOG=debug                                  # everything
RUST_LOG=info,lorealm_server=debug              # the server in detail, the rest at info
RUST_LOG=info,lorealm_server=debug,tower_http=debug  # also one line per request
```

`sqlx`, `h2`, `hyper_util`, `reqwest`, `wasmtime` and `cranelift` are held at `warn`. Name
one to change it, for example `RUST_LOG=info,sqlx=debug`.

## Requests

Every API request runs in an `http` span with these fields:

| Field | Example |
| --- | --- |
| `method` | `POST` |
| `path` | `/api/v1/chat/386174339327721472/turn` |
| `request_id` | `42` |
| `user_id` | `386174339327721472` (empty before sign-in) |

Every log line written during the request carries these fields.

The response has the same ID in its `x-request-id` header. To find the logs for a failed
request, search for that ID. IDs count up from 1 and restart with the server.

A request that fails with a 5xx status is logged at `error`. Other responses are logged at
`debug` under `tower_http`.

## Profiling a slow request

1. Start the server with a trace file:

   ```sh
   LOREALM_TRACE_FILE=trace.json cargo run
   ```

2. Make the slow request.
3. Stop the server. The file is complete only after the server stops.
4. Open <https://ui.perfetto.dev> and drop `trace.json` onto it.

Each span is a bar. Bars nest under the span that started them. A chat turn looks like this:

```
http                                POST /api/v1/chat/…/turn
└─ chat.turn
   ├─ chat.path_to
   ├─ state.reconstruct
   ├─ plugin.vocabulary
   ├─ chat.open_model_turn
   │  └─ chat.assemble_context
   │     ├─ context.load_character, _persona, _template, _tokenizer
   │     ├─ context.variables
   │     ├─ context.render_widgets
   │     ├─ context.resolve
   │     │  ├─ context.source           one per source node
   │     │  │  └─ lorebook.pipeline     world info only
   │     │  │     ├─ lorebook.load
   │     │  │     ├─ lorebook.setup
   │     │  │     ├─ lorebook.activate
   │     │  │     └─ lorebook.export
   │     │  ├─ context.text             one per text node
   │     │  ├─ context.group            one per group, with its nodes inside
   │     │  └─ context.substitute
   │     ├─ context.load_profile
   │     ├─ context.evaluate            token counting and budget trimming
   │     └─ context.prompt_build
   │        └─ plugin.call → plugin.hook (prompt-build)
   ├─ llm.round                     round 0
   │  ├─ llm.connect
   │  └─ tool.call
   ├─ llm.round                     round 1
   ├─ chat.close_model_turn
   └─ chat.commit
```

`context.source` records the source ID, the slot and the number of blocks it produced.
Nodes are identified by ID, not title. `context.evaluate` records `tokens_kept` and
`tokens_trimmed`. `lorebook.pipeline` records `books` and `activated` entries.

`llm.round` records `first_token_ms`, `deltas`, `tool_calls` and `finish`. `plugin.hook`
records `waited_ms`: the time the plugin spent waiting on the host (fetches, generations)
rather than running.

Work that a request starts in the background, such as the `after-generate` and `turn-end`
plugin hooks, gets its own root span. It is linked to the request but does not stretch it.

The trace includes `debug` spans by default. For less detail, set
`LOREALM_TRACE_FILTER=info`. To see database queries, add `sqlx=debug`.

## Keeping logs anonymous

Logs and traces must not identify a user. Anyone can be asked to share theirs in a bug report.

Record IDs, counts, sizes and durations. Do not record names, message content, file paths, or
full URLs.

```rust
// Bad: a character's name, and a path that contains a username.
tracing::warn!("character '{}' failed to load from {}", name, path.display());

// Good
tracing::warn!(character = %id, file = %redact::path(&path), "character failed to load");
```

`crate::telemetry::redact` shortens values that must appear:

| Function | Input | Output |
| --- | --- | --- |
| `redact::path` | `/home/ada/lorealm/config.yaml` | `…/config.yaml` |
| `redact::url` | `https://user:pw@example.com/u/ada?t=1` | `https://example.com/…` |
| `redact::urls` | `failed for url (http://10.0.0.5:5001/v1)` | `failed for url (http://10.0.0.5/…)` |

Use `redact::urls` on error text from HTTP clients. Their messages often include the URL.

## Adding spans

Put `#[tracing::instrument]` on async functions worth timing. Skip the arguments, and add only
safe fields:

```rust
#[tracing::instrument(level = "debug", name = "state.reconstruct", skip_all, fields(chain = chain.len()))]
pub async fn reconstruct(&self, chain: &[Snowflake]) -> Result<ReconstructedState, StateError> {
```

Use `info` for spans that mark a whole unit of work, such as a request, a turn, or a model
call. Use `debug` for the steps inside one.

A stream that is polled after its function returns needs its span attached to the stream.
The SSE body of a chat turn is an example. Otherwise its work appears outside the request:

```rust
use crate::telemetry::InstrumentStream;

Ok(Box::pin(stream.instrument_stream(span)))
```

A `tokio::spawn` starts with no span. Attach one with `.in_current_span()`, or with
`telemetry::detached(span)` for background work that should not stretch the request.
`telemetry::spawn_blocking` carries the current span onto the blocking thread.
