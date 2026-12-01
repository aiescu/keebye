# Voice tasks: the contract between Keebye and the Factory

Send to Factory used to drop an idea and stop. With `factory_tasks` on, the
Factory gesture becomes a task: Keebye asks the Factory to compose it, shows a
card, starts it on confirmation, and follows its status.

This file is the contract. The Factory side implements the routes; Keebye
implements the client and the card. Either side may be absent: a Factory
without the tasks scope gets ideas as before.

## Discovery

`<factory state>/integrations/keebye.json` (0600) keeps its version-1 fields
and may carry a `tasks` object:

```json
{
  "version": 1,
  "url": "http://127.0.0.1:8765/api/intake",
  "token": "<intake token>",
  "name": "Aiescu Factory",
  "tasks": {
    "base": "http://127.0.0.1:8765/api/keebye",
    "token": "<tasks token>"
  }
}
```

`tasks.base` must be exactly `http://127.0.0.1:<port>/api/keebye`. The tasks
token is a separate secret from the intake token and from the operator token.
It is accepted only by the routes below, and those routes accept nothing else.

## Rules for every route

- Loopback only; `Host` must be `127.0.0.1:<port>`.
- A request carrying an `Origin` header is refused with 403: a web page must
  never be able to reach these routes.
- `Authorization: Bearer <tasks token>`; anything else is 401.
- JSON in and out, UTF-8, bodies at most 64 KB. Unknown fields are refused
  with 422.
- Errors are `{"error": "<one sentence for the user>"}`.

## Routes

`GET /api/keebye/projects` → `200 {"projects": [{"id": "...", "name": "..."}]}`

`POST /api/keebye/compose`

```json
{"text": "fix the stuck pill in keebye", "spoken_at": "2026-11-23T10:00:00Z",
 "hints": {"project": "keebye", "cwd": "/Users/me/keebye"}}
```

`hints` and both its fields are optional. `text` is at most 4000 characters.

```json
200 {"draft_id": "...",
     "project": {"id": "...", "name": "keebye"},
     "specialist": "builder",
     "task": "Fix the pill staying on Listening after release",
     "label": "keebye · builder",
     "autonomy": "edit",
     "question": null}
```

`project` is null when the Factory could not choose one. `question` is a
clarifying question, or null. `autonomy` is `read`, `edit` or `edit_pr`: the
most this task would do. Nothing runs on compose.

What the current Factory actually sends:

- `specialist` may be null: the Factory could not pick a role. Such a draft
  cannot be started (`start` answers 409 for it). Keebye passes the null on;
  the card says the Factory could not pick who should do this, keeps Start
  disabled and asks for the task to be reworded.
- `autonomy` is `read` or `edit`. `edit_pr` is in the contract and Keebye
  ranks it, but no Factory sends it yet.
- A plan waiting for approval is a job in `needs_you` with a null
  `question`. Plans are approved in the Factory itself, so `respond` answers
  409 for it. The Tasks tab shows "Approve the plan in the Factory" for such
  a job and offers no answer field; Cancel still works.

`POST /api/keebye/start` `{"draft_id": "...", "project_id": "...", "task": "..."}`
→ `202 {"job_id": "...", "label": "..."}`. `project_id` and `task` are
optional overrides of the draft. A draft can be started once; drafts expire
after 15 minutes (410).

`GET /api/keebye/jobs?limit=20` → `200 {"jobs": [Job]}`, newest first, only
jobs started through this scope.

`GET /api/keebye/jobs/<id>` → `200 Job`

```json
{"id": "...", "label": "keebye · builder", "project": "keebye",
 "task": "Fix the pill staying on Listening after release",
 "state": "needs_you", "question": "Should it also cover custom hotkeys?",
 "summary": null, "updated_at": "2026-11-23T10:02:11Z"}
```

`state` is one of `queued`, `running`, `needs_you`, `done`, `failed`,
`cancelled`. `question` is set only in `needs_you`; `summary` only in `done`
or `failed`.

`POST /api/keebye/jobs/<id>/respond` `{"text": "..."}` → `200 Job`. Only valid
in `needs_you` (409 otherwise).

`POST /api/keebye/jobs/<id>/cancel` → `200 Job`. Idempotent.

A job from another scope is 404 here, never 403: this scope cannot learn that
other work exists.

## Keebye's side

- **Project hint.** Before composing, Keebye matches what was said against
  `GET /projects` and the working folder of the focused terminal
  (`keebye_core::tasks`). The order: a project named in the speech, the
  terminal's folder name, the last project used. A match is a hint; the
  Factory decides.
- **Card.** The draft is shown on the dashboard's Start tab. Nothing starts
  until the user confirms. A task whose `autonomy` is above
  `task_autonomy_cap` needs a second confirmation.
- **Status.** Keebye polls `GET /jobs` while any job is `queued`, `running` or
  `needs_you`, every 3 s, and not at all otherwise.
- **Privacy.** Audio never reaches the Factory; only text does. Neither token
  nor task text is logged. The gesture is refused in a secure field.

## Known limits

- **A stopped Factory's port can be taken.** The tasks token lives in the
  discovery file, and Keebye sends it as a bearer token with every request to
  the port that file names. While the Factory is stopped, that port is free.
  Another process on this Mac that binds it receives the token from Keebye's
  next request (the Factory gesture, the dashboard, or a status read), along
  with whatever that request carried: for a compose, the spoken text. This
  comes with keeping a token in a discovery file and is not something Keebye
  can close from its side; the loopback check only says the request stays on
  this Mac, not who answers it. What you can do: run `factory keebye off`
  before stopping the Factory for any length of time, which removes the
  tasks scope from the file, or turn Send to Factory off in Keebye, after
  which Keebye sends nothing. The token is replaced the next time you run
  `factory keebye on`.
- **Responses are read up to 256 KB.** A larger one is refused with "Factory
  sent more than Keebye will read". The job list keeps 20 jobs.
- **Only the dashboard can use the commands below**, and all but
  `tasks_status` only while Send to Factory and Voice tasks are both on. A
  call from another Keebye window, or with tasks off, is rejected with a
  sentence saying which.

## Tauri commands (Rust → dashboard)

| Command | Arguments | Returns |
|---|---|---|
| `tasks_status` | — | `{available: bool, name: string \| null}` |
| `tasks_projects` | — | `[{id, name}]` |
| `tasks_compose` | `{text: string}` | the compose response, plus `hint: string \| null` |
| `tasks_start` | `{draftId, projectId?: string, task?: string, confirmed?: boolean}` | `{job_id, label}` |
| `tasks_pending_draft` | — | a compose response, or null; clears it |
| `tasks_list` | — | `[Job]` |
| `tasks_respond` | `{jobId, text}` | `Job` |
| `tasks_cancel` | `{jobId}` | `Job` |

Events to the dashboard window: `task-draft` (a compose response, sent when
the Factory gesture produced a draft; the dashboard opens on Start with it)
and `tasks-changed` (no payload; re-read `tasks_list`).

Every command rejects with a sentence when it is invoked from a window other
than the dashboard. Every command but `tasks_status` rejects with "Voice tasks
are off. Turn on Send to Factory and Voice tasks in Integrations → AI Factory." while they are.

`tasks_start` refuses a draft whose `autonomy` is above `task_autonomy_cap`
unless `confirmed` is true; a draft Keebye no longer remembers is treated as
the highest level. `tasks_pending_draft` hands over a draft the Factory
gesture made while the dashboard was closed.

Every command rejects with a string the user can read.
