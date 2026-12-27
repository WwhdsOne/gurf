# Gurf

**English** · [简体中文](README.zh-CN.md)

**A [Ruff](https://github.com/astral-sh/ruff)-style workflow for Go.** Format code with familiar [gofmt](https://pkg.go.dev/cmd/gofmt) flags and catch mistakes in Gin, GORM, Fiber and go-zero before you start the server. Gurf ships as one native Rust binary and runs without a Go toolchain.

## Check formatting across 3,066 Go files in 243 ms

On eight Go repositories, `gurf fmt --check` took **243 ms** versus **473 ms** for `gofmt -l`. That's **1.95× the throughput** for this read-only formatting check.

![Median read-only check time on 3,066 Go files. Gurf 243 ms, gofmt 473 ms.](docs/format-benchmark.svg)

Both tools flagged the **same 72 files** and produced **72 identical patches**. After writing to separate copies, all 3,066 files matched byte for byte. They still matched after `-s` simplification.

The full `gurf check --json` run took a median of **688 ms** for all 3,066 Go files and 25 go-zero `.api` files, including framework and lint checks.

<details>
<summary>Benchmark method and repository revisions</summary>

Apple M5 Pro, macOS arm64, Gurf 0.2.0 (Rust 1.100.1 release), Go 1.27.5. Each command ran once to warm up, then five times. Times are median wall time including process startup, traversal, reads and output capture. The timers exclude copying files and writing formatted code. Results depend on the machine, checkout and cache.

The formatters received identical temporary source trees. The sample includes `_test.go` and skips hidden directories, `vendor`, `testdata`, `target`, `node_modules` and symlinks. We compared relative paths, per-file diffs and the bytes written by each formatter. The full check ran on the original trees with an empty `PATH`.

[gin@27797b1](https://github.com/gin-gonic/gin/tree/27797b1555615c36e807deaa7fe0b8623475c425) · [gorm@ead4e04](https://github.com/go-gorm/gorm/tree/ead4e04ba7c6a49654649131e587133b1d9f3eca) · [fiber@7af275f](https://github.com/gofiber/fiber/tree/7af275fb055d313c5a93df376c1cc71c7ca0602b) · [go-zero@fb4b5a3](https://github.com/zeromicro/go-zero/tree/fb4b5a391509116c62f17dff7b1883ee4192bc79) · [gin-vue-admin@882042d](https://github.com/flipped-aurora/gin-vue-admin/tree/882042d0de697161a87a277a31346b9ee304ba21) · [go-zero-looklook@53b255b](https://github.com/Mikaelemmmm/go-zero-looklook/tree/53b255bfdfb7e33ab120b1e4136504d43af39b70) · [recipes@5ea59c2](https://github.com/gofiber/recipes/tree/5ea59c270ad1448e169dbbd211d2fcdb371e54b5) · [go-admin@78cf9fe](https://github.com/go-admin-team/go-admin/tree/78cf9feea9b54c2be277d0528933d296fe8e6b5d)

</details>

## 22,914 matching diagnostics in 2.198 s

Gurf checked eight Go modules in **2.198 s** at the median. [golangci-lint v2.14.0](https://github.com/golangci/golangci-lint/releases/tag/v2.14.0) took **6.326 s** with [the same 31 checks](testdata/combined.yml). Gurf processed this workload at **2.88× the throughput**.

[All five timed runs](docs/combined-benchmark.csv) matched on linter, module-relative path, line, byte column, message and severity. We counted each occurrence, including duplicates. Gurf ran with an empty `PATH` and could read locally cached dependencies. Both tools restricted `gosec` to the unchecked-error rule `G104`.

With [eight type-related checks](testdata/types.yml) enabled separately, all 3,970 diagnostics matched. They are already included in the total above. Another 21 type and data flow fixtures match on 167 diagnostics, including [multi-level pointers and heap aliases](benchmarks/fixtures/ssaheap/) and [calls across packages](benchmarks/fixtures/ssacross/). See the [comparison driver](benchmarks/README.md) and [module results](benchmarks/results.txt).

<details>
<summary>Reproduce the 31-check benchmark</summary>

Use the revisions above for Gin, GORM, Fiber, go-zero, go-zero/tools/goctl, gin-vue-admin/server, go-admin and go-zero-looklook. Cache the Go dependencies and set `CFG` to the absolute path of [combined.yml](testdata/combined.yml). Run each command from each module root.

```sh
GURF=$(command -v gurf)
GOWORK=off GOPROXY=off GOTOOLCHAIN=local CGO_ENABLED=0 GOMAXPROCS=5 \
  golangci-lint run --modules-download-mode=readonly -c "$CFG" -j 5 \
    --max-issues-per-linter=0 --max-same-issues=0 --uniq-by-line=false --output.json.path=stdout ./...
GOWORK=off CGO_ENABLED=0 PATH="" "$GURF" run --strict-config -c "$CFG" -j 5 \
    --max-issues-per-linter=0 --max-same-issues=0 --uniq-by-line=false --output.json.path=stdout ./...
```

Both tools exit with code 1 when they find issues. After one warm-up, we timed five trials per tool. Each trial sums eight wall times, including startup and JSON output. Issue limits and per-line deduplication were off. We used these modules to develop the checks. Results can vary on other codebases and configurations.

Earlier runs used [four checks](testdata/four.yml) ([times](docs/four-benchmark.csv)), [five checks](testdata/expanded.yml) ([times](docs/lint-benchmark.csv)), [17 checks](testdata/full.yml) ([times](docs/full-benchmark.csv)) and [23 checks](testdata/extended.yml) ([times](docs/extended-benchmark.csv)).

</details>

## Install

You need Rust 1.98 or later and Cargo to build Gurf. Install from GitHub or run `cargo install --path . --locked` from the Gurf source directory.

```sh
cargo install --git https://github.com/WwhdsOne/gurf.git --locked gurf
gurf --version
```

In a Go project, start with `gurf check ./...`. Preview formatting with `gurf fmt -d .` and apply it with `gurf fmt -w .`.

## Bring your golangci-lint config

Keep your existing file. From the same directory where you run [golangci-lint](https://golangci-lint.run/docs/configuration/file/), try these commands.

```sh
gurf config path
gurf config verify
gurf config audit
gurf run ./...
```

Gurf looks for `.golangci.yml`, `.golangci.yaml`, `.golangci.json` or `.golangci.toml`. Select a file with `-c PATH`, or use `--no-config` to ignore discovered files. Gurf reads the config without rewriting it or starting Go. `gurf run` uses the configuration. `gurf check` keeps its original preset.

`gurf run` reports formatting issues without changing source files. `gurf fmt` keeps its gofmt-style behavior. When you run `./...` inside a Go module, Gurf skips nested modules. To include one, pass its path explicitly, for example `gurf run ./... ./tools/goctl/...`.

- `config verify` checks the file offline against the [schemas bundled from golangci-lint v2.14.0](schemas/). Versionless legacy files use the v1 schema and key translations in memory.
- `config audit` lists the active native checks and reports explicit settings that cannot be applied. It exits 1 for migration warnings. Keep the original CI job until you have compared the results on your project.
- `run --strict-config` stops with exit 2 on migration warnings. A clean audit confirms that Gurf recognized the options. Individual analyzers can still produce different findings.
- Gurf resolves declarations using the module, `go.work` members, local `replace` targets, `vendor` and cached modules. Imports use the same build tags as the main package. Use `GOWORK=off` to disable workspace discovery or set it to an absolute work file path. Gurf never downloads dependencies or launches Go. Gurf follows transitive requirements through available local manifests. Missing cache entries, deeply recursive types and dynamic dispatch can lead to missed findings.
- SA4017 follows direct calls within the same Go module. Analysis stops at recursive cycles, dynamic dispatch or uncertain side effects. Heap aliases need a known target after control flow merges.
- Gurf implements checks for 60 of the 61 `gosec` IDs in golangci-lint v2.14.0. [G408](benchmarks/fixtures/callbackstate/) matched 17 diagnostics on callback writes using a local stub. G407 remains unsupported. Keep the upstream security checks in CI.
- [G101](benchmarks/fixtures/literalrank/) combines [four English and name frequency lists](THIRD_PARTY_NOTICES.md) with capitalization, repetitions and sequences. Both [combined-word false positives](benchmarks/fixtures/literalwords/) are fixed. The scorer omits the upstream password list and vendor-specific patterns. Symbol and Unicode scores can differ. JSON output redacts source lines for G101.
- All 61 IDs pass the same configuration checks as upstream. When the effective rule selection includes a pending check, `config audit` lists the missing IDs and `run --strict-config` exits with status 2. The [benchmark guide](benchmarks/README.md) explains the separate configuration and diagnostic tests.

```sh
gurf linters
gurf run --enable-only errcheck,staticcheck --tests=false ./...
gurf run -E gin,gorm,fiber,gozero --stats ./...
gurf run --new-from-patch changes.diff --whole-files ./...
gurf run --strict-config --output.json.path stdout ./...
```

`gurf run` starts with `errcheck`, `govet`, `ineffassign`, `staticcheck` and `unused`. Select checks with `-E`, `-D` or `--enable-only`. Use `//nolint:errcheck // reason` on a line or above a declaration for a targeted exception. The patch filter reads unified diffs and never invokes Git. Omit `--whole-files` to report added lines only.

For CI, `--json` returns Gurf's array. `--output.json.path stdout` emits an object with `Issues` and `Report`. Configured file destinations are reported as migration warnings. Gurf will not write arbitrary report files from a repository's config.

## Catch a Gin panic before startup

Save this as `routes.go`. The file is already formatted. Can you spot the duplicate route?

```go
package api

import "github.com/gin-gonic/gin"

func routes(r *gin.Engine, proxy, health gin.HandlerFunc) {
	path := "/health"
	r.Any(path, proxy)
	r.GET("/health", health)
}
```

```console
$ gurf check routes.go
routes.go:8:4: GIN001 duplicate Gin route GET /health on r
```

`Any` already registers `GET /health`. Gin panics when it registers the second handler, before it serves a request. Give the proxy a different path or register only the methods it needs. Gurf finds the conflict without starting Gin or downloading its dependencies.

## Commands

| Command | Result |
| --- | --- |
| `gurf run ./...` | Load the project's golangci-lint configuration and run the selected native linters. |
| `gurf check ./...` | Run formatting, style, vet, framework and tag checks. |
| `gurf ./...` | Focus on frameworks and `validate` / `binding` tags. |
| `gurf fmt --check .` | List files that need formatting. Exit 1 on differences. |
| `gurf fmt -l .` | List those paths with gofmt's list-mode exit status of 0. |
| `gurf fmt -d .` | Print a unified diff. Exit 1 on differences, as in Go 1.27. |
| `gurf fmt -w .` | Write the formatted Go files. `--write` also logs each change. |
| `gurf fmt -s -w .` | Simplify and format Go code in place. Preview with `-s -d`. |
| `gurf check --fix .` | Apply formatting, then report remaining issues. |
| `gurf stats .` | Print totals and counts per rule. |

By default, Gurf reads the current directory. You can pass multiple paths or use `./...` for recursive scanning. Only `-w`, `--write` and `--fix` write files. They replace one Go file at a time, preserve permission bits and leave `.api` files untouched. An error on a later file leaves earlier edits in place.

## CI

Run `gurf check --json --stats ./...` before your tests or [golangci-lint](https://github.com/golangci/golangci-lint) job. Standard output is a JSON array of `file`, `line`, `column`, `code` and `message`. Lines and byte columns start at 1. The summary goes to standard error.

`gurf check` exits **0** when clean, **1** with findings and **2** on argument, I/O or parse errors. Input errors take precedence.

<details>
<summary>Diagnostic reference</summary>

- `FMT001` points to the first line that would change.
- `STYLE001–003` flag `+= 1` / `-= 1`, a redundant second blank variable in `range`, and trailing punctuation or newlines in error messages. The conventions follow [revive](https://github.com/mgechev/revive).
- `VET.*` includes [go vet](https://pkg.go.dev/cmd/vet) diagnostics for discarded cancel functions, suspicious format strings, unbuffered signal channels and unkeyed struct literals from another package in the same module.

| ID | What Gurf reports | Suggested fix |
| --- | --- | --- |
| GORM001 | A recognized `First`, `Last`, `Take` or `Find` query receives a non-pointer struct or slice literal. | Pass a writable pointer, e.g. `db.First(&user)`. |
| GORM002 | The final `size`, `precision`, `scale` or `autoIncrementIncrement` value fails decimal parsing. | Use a decimal integer. |
| GORM003 | Conflicting values for a single GORM setting. | Keep the intended value. Multiple indexes are fine. |
| GIN001 | The same router registers a method and path twice in one block, including overlaps with `Any`. | Keep one handler per method and path. |
| GIN002 | An empty or invalid method in `Handle`. | Use uppercase ASCII letters, e.g. `GET`. |
| FIBER001 | A route or middleware registration has no handler. | Add a handler. |
| FIBER002 | `Use` takes several separate string prefixes. | Pass one `[]string`. |
| FIBER003 | The handler's context pointer form conflicts with the imported Fiber version. | Use `*fiber.Ctx` for v2 and `fiber.Ctx` for v3. |
| ZERO001 | Routes in the same `.api` file have the same method and path shape. | Change the method or a static path segment. |
| ZERO002 | A route parameter repeats or conflicts with a local request type's `path` tags. | Match each parameter to one tagged field. |
| ZERO003 | An `.api` method or Go `rest.Route` method is unsupported by the default router. | Verify the method and router. |
| ZERO004 | A service ends with a dangling `@handler`. | Add the route or remove the annotation. |
| [V001](https://github.com/go-playground/validator/blob/v10.30.6/validator.go#L278-L366) | `dive` reaches a known scalar, including inside a collection. | Use `dive` on arrays, slices and maps. |
| [V002](https://github.com/go-playground/validator/blob/v10.30.6/baked_in.go#L2128-L2211) | `required_if`, `excluded_if`, `required_unless`, `excluded_unless` or `skip_unless` has an odd argument count. | Supply field/value pairs, e.g. `required_if=Role 'team lead'`. |
| [V003](https://github.com/go-playground/validator/blob/v10.30.6/validator_test.go#L12545-L12585) | `required_if` repeats a condition field. | Check the field names and your validator version. |
| [V004](https://github.com/go-playground/validator/blob/v10.30.6/cache.go#L209-L245) | `keys` appears at the start of a rule or after a known incompatible rule. | Try `dive,keys,required,endkeys`. |

</details>

## How it works

Gurf uses [gosyn](https://docs.rs/gosyn/0.3.0/gosyn/) to share a syntax tree between `dupl` and `funlen`. It uses [rasp-go](https://docs.rs/rasp-go/0.1.6/rasp_go/) for Go parsing, formatting and some vet checks. Its Rust rules inspect source files and resolve local declarations without running your code. Dynamic routes, build constraints, custom validators, type aliases and imports across modules can affect the results. Keep your project tests in CI.

<details>
<summary>Development checks</summary>

```sh
cargo test --locked
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
```

See [third-party notices](THIRD_PARTY_NOTICES.md) for the Go diff algorithm, configuration schemas and spelling dictionaries.

</details>
