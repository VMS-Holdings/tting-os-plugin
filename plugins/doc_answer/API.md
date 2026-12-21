# doc_answer API

Other plugins call these methods with `host.plugins.call("doc_answer", method, args)`. The UI uses the same methods.

- Every method takes one JSON object `args` and returns one JSON value.
- Errors meant for people have code `-32000` and a locale key as the message (`error.no_question`, `error.model`, ...).
- Scope ids are 16 hex characters. Paragraph ids (`id` in search results) are integers.
- Without `scopes`, searches use the scopes whose checkbox is on.

## Search (the contract other plugins use)

### `search`

Args: `{ "query": string, "limit"?: 1-50 (default 10), "scopes"?: string[] }`

```json
{ "results": [
  { "rank": 1, "id": 13100002, "text": "3. 불량 교환 배송비 상품 불량으로 교환하는 경우 왕복 배송비는 회사가 낸다. 지퍼와 단추 고장도 불량으로 본다.",
    "source": "2026 반품 규정.pdf", "path": "C:/Users/me/.tting/data/plugins/doc_answer/drops/a1/2026 반품 규정.pdf",
    "loc": "p:3", "score": 21.847, "scope": "0afdb6272f61fa53" },
  { "rank": 2, "id": 100002, "text": "상품 불량으로 인한 교환과 반품은 왕복 배송비를 회사가 부담한다. ...",
    "source": "회사/CS/정책/반품정책.md", "path": "C:/Users/me/.tting/vault/회사/CS/정책/반품정책.md",
    "loc": "5절 배송비", "score": 18.2, "scope": "a1a1a1a1a1a1a1a1" }
], "terms": ["불량", "배송비"] }
```

- `source` is what people read: `<vault>/<path in vault>` or the added file's name.
- `loc` is a Markdown heading, `p:<page>` for PDF or `r:<first>-<last>` for CSV rows (header is row 1). Empty when the file has no heading.
- `terms` are the words searched: Korean particles are removed (`배송비는` becomes `배송비`), question words are dropped.
- Ranking is BM25 over the paragraphs that contain any term, weighted by how many terms a paragraph has. No model is called.

### `ask`

Args: `{ "question": string, "scopes"?: string[] }`. Searches 12 paragraphs (plus up to 4 app knowledge passages when that switch is on) and asks the model for an answer. When no paragraph matches, the model is not called and `found` is `false`.

```json
{ "id": "6b0e1c2d3f4a5b6c", "question": "지퍼 불량으로 교환하면 왕복 배송비는 누가 내나요?", "found": true,
  "paragraphs": [[
    { "text": "상품 불량으로 인한 교환이면 왕복 배송비는 회사가 내요.", "cites": [1] },
    { "text": "지퍼, 단추 고장은 불량으로 보고, 받은 날부터 30일 안에 접수하면 돼요.", "cites": [2] }
  ]],
  "citations": [
    { "n": 1, "kind": "doc", "rel": "회사/CS/정책/반품정책.md", "path": "C:/.../반품정책.md", "loc": "5절 배송비", "text": "..." },
    { "n": 2, "kind": "doc", "rel": "회사/CS/정책/반품정책.md", "path": "C:/.../반품정책.md", "loc": "4절 불량 판정", "text": "..." }
  ],
  "searched": 12, "terms": ["지퍼", "불량", "교환", "왕복", "배송비"], "at": "2026-12-21T05:22:53Z" }
```

- Citations are numbered 1, 2, 3 in reading order. A sentence the model gave without a valid citation is dropped.
- `kind: "memory"` is an app knowledge passage (`rel` is its title, `path` its id).
- Each question is kept: `questions { limit? }` returns the latest ones, `question { id }` one of them.

### `passage`

Args: `{ "id": integer }` (a search result id). Returns the paragraph with `text`, `rel`, `path`, `loc`.

## Scopes and index

| method | args | returns |
|---|---|---|
| `overview` | `{}` | `{ scopes, index: { docs, paras, changed, indexed_at, running, done, total }, use_knowledge, vaults, questions }` |
| `scopes` | `{}` | `{ scopes: [{ id, kind, name, vault, folder, file_name, enabled, status, error, files, errors, empty, paras, changed, indexed_at }] }` |
| `add_scope` | `{ kind: "vault", vault?, folder }` or `{ kind: "file", path, name? }` | the scope. Indexing starts in the background |
| `remove_scope` | `{ id }` | `null`. Its paragraphs go; an added file under `drops/` is deleted |
| `set_scope` | `{ id, enabled }` | the scope |
| `vault_folders` | `{ vault? }` | `{ vaults, vault, folders: [{ path, files }] }` (3 levels) |
| `reindex` | `{ id?, all? }` | `{ started }`. Without `all`, only added, changed and removed files |
| `set_option` | `{ use_knowledge }` | `{ use_knowledge }` |

- Scope `status`: `pending`, `indexing`, `ok`, `empty` (a file without text, such as a scanned PDF), `error` (`error` holds a locale key).
- A file is read again when its size or time changed, and indexed again only when its SHA-256 changed.
- `file` scopes must be inside the plugin data folder (shell drops or `import_files`). Kinds read: md, markdown, txt, csv, tsv, html, htm, pdf (text only), 30 MB at most.

## FAQ and reply scripts

They use the data link plugin's `objects` and `records`. When data link is missing or off, `kms_sources` returns `{ "available": false }`.

| method | args | returns |
|---|---|---|
| `kms_sources` | `{}` | `{ available, objects: [{ id, name, rows }] }` |
| `kms_generate` | `{ object, kinds?: ["faq", "script"], q?, filters?, scopes? }` | `{ started: true }`. Runs in the background, notifies when done |
| `kms_items` | `{}` | `{ items, counts: { faq, script, draft, saved, no_evidence }, job: { running, error, object } }` |
| `kms_update` | `{ id, title?, text? }` (FAQ, `[n]` markers) or `{ id, title?, steps: [{ label, text }] }` | the item |
| `kms_save` | `{ id? }` or `{ ids? }`, default every draft | `{ saved, folder }`. Writes `<save_vault>/<save_folder>/<FAQ or Scripts>/<title>.md` and indexes that folder |
| `kms_delete` | `{ id }` | `null` |
| `kms_regenerate` | `{ id }` | `{ started: true }` |

An item:

```json
{ "id": "...", "kind": "faq", "object": "bb560549b4f9232a", "object_name": "문의", "title": "환불은 언제 들어오나요?",
  "answer": [{ "text": "카드 결제는 반품 상품이 창고에 도착한 뒤 3영업일 안에 취소돼요.", "cites": [1] }], "steps": [],
  "citations": [{ "n": 1, "kind": "doc", "rel": "회사/CS/정책/환불일정.md", "loc": "카드 결제", "text": "..." }],
  "records": 74, "status": "draft", "saved_path": null, "edited": false, "text": "카드 결제는 ... 취소돼요.[1]" }
```

`status`: `draft`, `saved`, `no_evidence` (no passage answered it; nothing is written).

## MCP tools

The `mcp` server (`bin/doc_answer mcp`) reads the plugin database directly and has no model.

| tool | args | returns |
|---|---|---|
| `doc_answer_ask` | `question` | up to 12 numbered passages with the instruction to answer only from them and cite `[n]` |
| `doc_answer_search` | `query`, `limit?` (50 at most) | ranked passages |
