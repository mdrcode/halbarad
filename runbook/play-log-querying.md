# Querying Play Logs with jq and DuckDB

**Status:** active
**Last updated:** 2026-12-31
**Tools:** jq 1.8.2+, DuckDB 2.0.x LTS

Play logs are UTF-8 MUD JSONL files with one `TranscriptLine` object per line:

```json
{"id":1,"ts":"2026-12-30T12:34:56.123Z","kind":"server_output","text":"Hello, world"}
```

Fields:

- `id` — monotonically increasing transcript line ID within the run.
- `ts` — RFC 3339 UTC timestamp with milliseconds.
- `kind` — `server_output`, `server_prompt_echo`, `user_input`, `script_output`,
  `client_notice`, or `client_banner`.
- `level` — present only for `client_notice` (`info`, `warning`, or `error`).
- `text` — stored line text, including ANSI/OSC sequences. Annotation callout
  presentation is not materialized into this text.
- `annotations` — optional array of structured annotations, omitted when empty.
  Each annotation has required `kind`, optional `text` and `value`, and optional
  `render` (`format`, plus optional `text` and `value`). `value` is
  heterogeneous: a JSON number, string, boolean, or null.

Logs are one flat file per app run under the resolved play logs directory.
The default is `~/Documents/halbarad/logs`; override it with
`[play_logs] directory` in `config.toml`. See
[Files and directories](../helpdocs/files-and-directories.md).

Set the directory once for the examples below:

```sh
LOGS="$HOME/Documents/halbarad/logs"
```

## Which tool?

- Use **jq** for quick filters, field extraction, text output, and JSON
  reshaping. It streams one JSON value at a time with low memory use.
- Use **DuckDB** for queries involving counting, grouping, sorting, joins,
  timestamps, multiple files, or schema-aware analysis. It reads JSONL
  directly with SQL.

```sh
jq --version
duckdb --version
```

## jq recipes

jq processes a JSONL file line by line by default; do **not** use `-s` (slurp)
on large logs unless the query genuinely needs the whole dataset in memory.

Find the newest log file:

```sh
LATEST="$(ls -t "$LOGS"/*.mud.jsonl | head -n 1)"
```

Count line kinds:

```sh
jq -r '.kind' "$LATEST" | sort | uniq -c | sort -nr
```

Show only server output:

```sh
jq -r 'select(.kind == "server_output") | .text' "$LATEST"
```

Show submitted input with timestamps:

```sh
jq -r 'select(.kind == "user_input") | "\(.ts)\t\(.text)"' "$LATEST"
```

Show client notices, defaulting missing levels to `info`:

```sh
jq -r 'select(.kind == "client_notice") | "\(.level // "info"): \(.text)"' "$LATEST"
```

Regex search across line text:

```sh
jq -r 'select(.text | test("dragon"; "i")) | "\(.id) \(.kind): \(.text)"' "$LATEST"
```

Reshape selected records back to compact JSONL:

```sh
jq -c 'select(.kind == "server_output") | {id, ts, text}' "$LATEST"
```

Search all logs together:

```sh
jq -r 'select(.kind == "server_output" and (.text | test("dragon"; "i"))) | .text' \
  "$LOGS"/*.mud.jsonl
```

ANSI sequences may remain in `text`. Strip common SGR color sequences for
human-readable output:

```sh
jq -r 'select(.kind == "server_output")
       | .text
       | gsub("\u001b\\[[0-9;]*m"; "")' "$LATEST"
```

### Truncated or malformed final line

A crash can leave the final JSONL record incomplete. Normal jq JSON input stops
at a malformed line. Read raw lines and parse each with `fromjson?` to skip bad
lines:

```sh
jq -Rr 'fromjson? | select(.kind == "server_output") | .text' "$LATEST"
```

This only runs the filter on lines that parse as JSON values. Prefer normal jq
when the log is known to be complete.

## DuckDB recipes

DuckDB reads JSONL directly with `read_ndjson_auto` (or `read_json_auto` with
`format = 'newline_delimited'`). Use `$HOME` rather than `~` inside SQL file
paths. DuckDB infers `ts` as `TIMESTAMP WITH TIME ZONE`; set the session
timezone to UTC when displaying timestamps:

```sh
duckdb -c "
SET TimeZone = 'UTC';
SELECT *
FROM read_ndjson_auto('$LOGS/*.mud.jsonl')
LIMIT 5;"
```

Count lines by kind across all logs:

```sh
duckdb -c "
SELECT kind, count(*) AS lines
FROM read_ndjson_auto('$LOGS/*.mud.jsonl')
GROUP BY kind
ORDER BY lines DESC;"
```

Summarize runs by file (`filename` is a virtual column):

```sh
duckdb -c "
SET TimeZone = 'UTC';
SELECT filename, count(*) AS lines, min(ts) AS first_ts, max(ts) AS last_ts
FROM read_ndjson_auto('$LOGS/*.mud.jsonl')
GROUP BY filename
ORDER BY first_ts DESC;"
```

Search server output text. Strip ANSI/CSI first so styling in the middle of a word
does not break the match:

```sh
duckdb -c "
SET TimeZone = 'UTC';
WITH logs AS (
  SELECT
    filename,
    id,
    ts,
    regexp_replace(
      text,
      chr(27) || '\[[0-9;]*[A-Za-z]',
      '',
      'g'
    ) AS text
  FROM read_ndjson_auto('$LOGS/*.mud.jsonl')
  WHERE kind = 'server_output'
)
SELECT filename, id, ts, text
FROM logs
WHERE text ILIKE '%dragon%'
ORDER BY ts;"
```

Raw `text ILIKE '%dragon%'` only works when `dragon` is contiguous in the raw
string; ANSI styling inside a word breaks it. Anchored or exact regex search
needs the same stripped text:

```sh
duckdb -c "
WITH logs AS (
  SELECT
    id,
    ts,
    regexp_replace(
      text,
      chr(27) || '\[[0-9;]*[A-Za-z]',
      '',
      'g'
    ) AS text
  FROM read_ndjson_auto('$LOGS/*.mud.jsonl')
  WHERE kind = 'server_output'
)
SELECT id, ts, text
FROM logs
WHERE regexp_matches(text, '^dragon');"
```

DuckDB does not interpret or strip ANSI itself: `text` is ordinary `VARCHAR`
containing ESC characters. Raw substring matches like `ILIKE '%dragon%'` work
only when the searched text has no escape sequence inside it; `text = 'dragon'`,
`length(text)`, and anchored regexes include the escape sequences. The pattern
above handles common SGR colors and CSI sequences but not OSC hyperlinks/titles.

Show a line range from one file:

```sh
duckdb -c "
SET TimeZone = 'UTC';
SELECT id, ts, kind, text
FROM read_ndjson_auto('$LOGS/halbarad-20261230-123456.mud.jsonl')
WHERE id BETWEEN 100 AND 120
ORDER BY id;"
```

Find gaps in the line ID sequence (for example after a retention or import
boundary):

```sh
duckdb -c "
WITH lines AS (
  SELECT filename, id
  FROM read_ndjson_auto('$LOGS/*.mud.jsonl')
  WHERE id IS NOT NULL
), gaps AS (
  SELECT filename, id,
         lag(id) OVER (PARTITION BY filename ORDER BY id) AS previous_id
  FROM lines
)
SELECT filename, previous_id, id, id - previous_id - 1 AS missing
FROM gaps
WHERE previous_id IS NOT NULL AND id - previous_id > 1
ORDER BY filename, id;"
```

Emit CSV instead of a table:

```sh
duckdb -csv -c "
SELECT filename, kind, count(*) AS lines
FROM read_ndjson_auto('$LOGS/*.mud.jsonl')
GROUP BY filename, kind
ORDER BY filename, kind;"
```

### Malformed lines and heterogeneous schemas

For a potentially truncated final line, use `ignore_errors = true`. DuckDB
emits a NULL-filled row for an unparseable line instead of aborting, so filter
on a required field:

```sh
duckdb -c "
SELECT count(*) AS malformed
FROM read_ndjson_auto('$LOGS/*.mud.jsonl', ignore_errors = true)
WHERE id IS NULL;"
```

For files whose keys or types vary across runs, combine schemas and scan the
whole input when inferring types:

```sql
read_ndjson_auto(
    '/path/to/logs/*.mud.jsonl',
    union_by_name = true,
    sample_size = -1
)
```

The default `sample_size` is 20,480 objects. `sample_size = -1` scans all
objects for type inference, which is slower but avoids missing fields that
appear only in later files.

### Projecting annotation values into typed columns

Keep heterogeneous annotation `value` fields as JSON at scan time and project
them into typed columns at query time. Do not rely on automatic inference for
`annotations`: a numeric-only sample makes DuckDB infer a concrete numeric
`value` column, while mixed number/string/boolean/null values require JSON.

Specify the annotation columns explicitly with `annotations: 'JSON[]'`, unnest
the array, and branch by type:

```sh
duckdb -c "
WITH logs AS (
  SELECT *
  FROM read_json(
    '$LATEST',
    format = 'newline_delimited',
    columns = {
      id: 'BIGINT',
      ts: 'TIMESTAMP WITH TIME ZONE',
      kind: 'VARCHAR',
      text: 'VARCHAR',
      level: 'VARCHAR',
      annotations: 'JSON[]'
    }
  )
)
SELECT
  l.id,
  json_extract_string(a, '$.kind') AS annotation_kind,
  json_extract_string(a, '$.text') AS annotation_text,
  json_type(json_extract(a, '$.value')) AS value_type,
  TRY_CAST(json_extract_string(a, '$.value') AS DOUBLE) AS number_value,
  TRY_CAST(json_extract_string(a, '$.value') AS BOOLEAN) AS bool_value,
  CASE
    WHEN json_type(json_extract(a, '$.value')) = 'VARCHAR'
      THEN json_extract_string(a, '$.value')
  END AS string_value,
  CASE
    WHEN json_exists(a, '$.value')
      AND json_type(json_extract(a, '$.value')) = 'NULL'
      THEN true
    ELSE false
  END AS is_null,
  json_extract_string(a, '$.render.text') AS callout
FROM logs l,
     UNNEST(l.annotations) AS t(a)
WHERE l.annotations IS NOT NULL
ORDER BY l.id;"
```

`json_extract` returns JSON so `json_type` can identify the dynamic value type
(`UBIGINT`/`BIGINT`/`DOUBLE`, `VARCHAR`, `BOOLEAN`, or `NULL`).
`json_extract_string` returns unquoted text and SQL `NULL` for JSON null;
`TRY_CAST` returns `NULL` instead of failing when a value is another type.
Use `json_exists` to distinguish an omitted `value` field from an explicit
JSON null.

For numeric values that must stay exact, such as integer XP totals, cast to
`BIGINT` instead of `DOUBLE` and filter by the kinds or numeric JSON types you
intend to include:

```sh
duckdb -c "
WITH logs AS (
  SELECT *
  FROM read_json(
    '$LATEST',
    format = 'newline_delimited',
    columns = {
      id: 'BIGINT',
      ts: 'TIMESTAMP WITH TIME ZONE',
      text: 'VARCHAR',
      annotations: 'JSON[]'
    }
  )
)
SELECT
  l.id,
  l.ts,
  TRY_CAST(json_extract_string(a, '$.value') AS BIGINT) AS xp
FROM logs l,
     UNNEST(l.annotations) AS t(a)
WHERE json_extract_string(a, '$.kind') = 'mume.trophy'
  AND json_type(json_extract(a, '$.value')) IN ('UBIGINT', 'BIGINT')
ORDER BY l.id;"
```

The same approach works when reading a glob; keep the explicit
`annotations: 'JSON[]'` column definition so type inference cannot narrow
`value` based on the first sampled files.

## Practical notes

- **Start with a narrow file.** Use the newest log or one explicit filename for
  exploratory queries; globs are best for aggregate questions.
- **Grep is a valid prefilter.** For a literal substring, `rg`/`grep` avoids
  JSON parsing entirely; pipe the matching lines into jq or load them in
  DuckDB when structure matters.
- **ANSI and OSC sequences are in `text`.** Raw `ILIKE` matches only when the
  searched substring is contiguous; escape sequences inside a word break it.
  Exact regexes and exports should also account for escape sequences; strip
  them with `regexp_replace` in DuckDB or `gsub` in jq when matching on visible
  text.
- **Querying logs while Halbarad is running** reads the file as it exists at
  query time; restart or rerun the query for lines appended later.
- **Do not load huge logs with jq `-s`.** Let jq stream, or use DuckDB for
  aggregation.
- **DuckDB output modes:** `-csv`, `-json`, `-jsonlines`, `-markdown`, and
  `-line` are useful for scripting or sharing results.

## Related

- [Files and directories](../helpdocs/files-and-directories.md)
- [Play logs configuration](../helpdocs/configuration.md)
- [Diagnostics CLI](diagnostics-cli.md)
