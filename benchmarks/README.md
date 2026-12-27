# Reproduce the golangci-lint comparison

The [Rust driver](src/bin/config-parity.rs) launches Gurf and golangci-lint v2.14.0 in separate processes. Gurf gets an empty `PATH`. It can read the local Go module cache. The benchmark driver and Go fixtures are outside the Gurf crate's dependency graph.

The [recorded comparison](results.txt) includes 84 fixture runs over 71 small modules. All 752 diagnostics matched with no extra findings. The driver also compares decisions on 11 local configurations, 312 upstream configurations and 124 individual gosec selectors. The comparison suites use the eight module roots from the [main README](../README.md).

- `--types` uses [types.yml](../testdata/types.yml). The eight checks matched on 3,970 issues. This is a subset of the combined run, so the two totals overlap.
- `--eight` uses [eight.yml](fixtures/eight.yml). The tools matched on all 1,766 diagnostics.
- `--combined` uses [combined.yml](../testdata/combined.yml). The tools matched on all 22,914 diagnostics. This includes 486 from `nolintlint`, compared with 3 in the smaller run. Which directives count as unused depends on the other enabled linters. The only gosec rule in this run is G104.

## Isolated regression checks

[Generic enum constraints](fixtures/genericenum/) cover 11 findings involving type sets, aliases and map keys. [Cross-package generic calls](fixtures/crossgeneric/) cover 15 findings involving embedded methods, generic return values and conversions.

[Generic callbacks](fixtures/genericfunc/) add 21 findings from return-type inference through named callbacks, method values, anonymous functions and explicit instantiation. The fixture includes ordinary indexing and handled results to catch false positives. [Enum expressions](fixtures/enumexpr/) add 7 findings from computed constants, including forward references across files and single-byte escapes that differ from UTF-8.

The [transitive dependency fixture](fixtures/transitive/) uses a Go 1.16 module with two paths to a shared dependency. The selected version is v1.10.0. The older v1.9.0 declares different return types. Both tools report the same 3 unchecked errors without downloading dependencies.

[Recursive types](fixtures/deeptypes/) contribute 10 findings across three packages. [Indirect calls](fixtures/indirect/) contribute 23, including closures, returned functions and method values. [Numeric constants](fixtures/bigconst/) contribute 4. These include shifts beyond 128 bits, exact fractions, hexadecimal floats and rounding near a float32 midpoint.

[Method promotion and aliases](fixtures/widetypes/) contribute 10 findings. [Deep calls](fixtures/deepcalls/) contribute 8 across long method chains, grouped selectors and returned callbacks. [Large exponents](fixtures/precision/) contribute 2.

[Nested generic arguments](fixtures/nestedargs/) contribute 3 findings across two packages. [Nested callback signatures](fixtures/deepsignature/) contribute 4. [Constant expressions](fixtures/constexpr/) contribute 4, including conversions through parenthesized types and a complement whose value depends on the target word size. On Linux, the switch in [width.go](fixtures/constexpr/width.go) omits only `NoBits` on `386` and both `LowBits` and `NoBits` on `amd64`.

[Repeated generic arguments](fixtures/deepoperands/) and [wide constants](fixtures/extremeexpr/) contribute 2 findings each. Commit `278964f` matched none of these 4 findings. The native evaluator now reuses repeated arguments and repeated constant initializers, while retaining each declaration's own `iota` value. Conversions from wide floating-point values allow the same four low bits of rounding as Go. Exact rational values still have to be integral.

[Local data flow](fixtures/ssajoins/) compares SA4006 and SA4009 across branches, loops, parallel assignments and field selections. Gurf at [278964f](https://github.com/WwhdsOne/gurf/commit/278964fee90bb904308a2e90c25258dfaa518129) matched 5 of the 17 findings. The current run matches all 17. The [alias fixture](fixtures/ssaalias/) adds 8 SA4006 findings and the [cross-file call fixture](fixtures/ssacalls/) adds 4 SA4017 findings. The [heap fixture](fixtures/ssaheap/) adds 6 SA4006 findings and [calls across packages](fixtures/ssacross/) add 3 SA4017 findings. Commit `037fda6` missed all 9. These 21 type and data flow fixtures contain 167 findings in total, separate from the eight-module runs.

The [SSA implementation](../src/ineffassign/ssa.rs) reuses the control-flow graph for local Go variables and merges up to 1,024 definitions. [Alias analysis](../src/ineffassign/aliases.rs) follows pointer chains through local variables, allocations and fields. A saved pointer keeps its previous target when another pointer changes. At a branch or loop, analysis continues only when the incoming values agree on the target. Escapes and overlapping whole-object and field writes can still make a result unknown. Rust tests exercise 4,000 pointer aliases.

[Call summaries](../src/ineffassign/interproc.rs) let Staticcheck follow direct calls across files and through imports in the same Go module. The [resolver](../src/ineffassign/interproc/imports.rs) honors aliases, package declarations and build constraints. Each resolver can follow 16 import levels, cache summaries for 48 packages and read up to 512 files for summaries with an 8 MiB source budget. SA4017 uses them to identify discarded results of computations with no observable side effects. Rust tests exercise a chain of 3,000 functions. Recursion cycles, unresolved side effects and general cross-function heap updates remain outside this model.

Gurf follows aliases and promoted members until it resolves a type, encounters a cycle or exhausts its work budget. Method lookup budgets 256 KiB for the traversal. Individual type strings are limited to 16 KiB and call expressions to 64 KiB. Nested generic arguments and callback signatures use explicit stacks. Operand evaluation allows up to 2,048 visits and 256 KiB of operand data. Rust tests exercise 512 nested calls, 350 levels of callback signatures and a chain of 2,048 generic calls with repeated inputs.

Integer and rational constants share a package budget of 8,388,608 estimated operations and 4 MiB of cached values. Each expression also has 4 MiB for pending operations and values. For large floating constants, Gurf stores the exponent separately from a 512-bit significand. This lets the fixture compare ratios of values as large as `0x1p2147483646` without materializing all the intervening bits. Rust tests exercise a 32,769-bit integer, a 4,096-step dependency chain, 8,000 unary operators, 5,000 nested conversions and 4,097 declarations with a shared initializer containing the exponent 2,000,000. These tests are separate from the Go comparison because the Go compiler limits integer constant expressions. If the evaluator runs out of resources, the result is treated as unknown.

The [module selection fixture](fixtures/modresolve/) matches 3 findings with `GOWORK=off` and 4 with an explicit `dev.work`. The [build-tag fixture](fixtures/buildtags/) has 2 findings in each mode. Changing the tag changes both the reported call and the missing enum case. These runs check the details of each issue even when the count stays the same.

The [API policy fixture](fixtures/apipolicy/) uses local stubs for three external imports. Both tools produce 25 diagnostics with the fixture's primary configuration and 3 with [the severity and confidence filters](fixtures/apipolicy/filter.yml). The [Go 1.21 fixture](fixtures/legacyloop/) verifies G601. The [permissions fixture](fixtures/gosec/) verifies the file mode checks together with G104. These checks only read source. G116 uses an escaped directional control in a Rust unit test to keep invisible controls out of the repository.

The [local policy fixture](fixtures/flowpolicy/) compares 24 findings for G109, G118 and G124. With [high severity and at least medium confidence](fixtures/flowpolicy/filter.yml), both tools report 11. The fixture covers reassignment, shadowing, cancellation, goroutine arguments and assignment to struct fields. These findings are separate from the eight-module totals.

[Value checks](fixtures/valuepolicy/) match 35 findings for G110, G115 and G602, or 12 with [high confidence](fixtures/valuepolicy/filter.yml). The fixture records a behavior of G602 in golangci-lint v2.14.0. The expression `a[:2]` on `a := make([]int, 1, 3)` is valid Go. Both tools still report it because this check compares the upper bound with the length. [Serialization checks](fixtures/marshalpolicy/) match 7 findings for G117 with the default field pattern and 4 with a [custom pattern](fixtures/marshalpolicy/custom.yml). These fixtures only compile or inspect source and never execute the sample functions.

[Configuration checks](fixtures/configpolicy/) compare 38 findings from G121, G123 and G402. Requiring [high severity and high confidence](fixtures/configpolicy/filter.yml) leaves 27. G121 covers constant cross-origin patterns. The TLS checks cover literals, locally assigned fields and verification callbacks. The fixture also records a v2.14.0 behavior where a version assignment can affect the location of a diagnostic on the next configuration literal. The samples are never run as network services.

The [standard library calls fixture](fixtures/callpolicy/) checks G119, G120, G201, G202 and G204. Both tools report 38 findings and retain 33 at [high confidence](fixtures/callpolicy/filter.yml). When two SQL calls share a query, both can report the same source location. Enabling `--uniq-by-line` cuts the default count to 36.

The [URL and file argument fixture](fixtures/inputpolicy/) compares 16 findings for G107 and G304. The [HTTP header fixture](fixtures/httppolicy/) compares 4 for G113, [directory callbacks](fixtures/walkpolicy/) compare 3 for G122 and [archive metadata](fixtures/archivepolicy/) compares 11 for G305. These checks only read source. The driver never executes the sample functions. The combined benchmark enables G104 alone within gosec.

[Literal policy](fixtures/literalpolicy/) uses dummy labels. Both tools report 6 findings with the default G101 settings and 8 with [a custom naming rule](fixtures/literalpolicy/custom.yml). Gurf emits `[redacted]` in JSON source lines for G101. The comparison checks positions and diagnostic text independently of source excerpts. Gurf combines character classes, repeated runs, sequences and date shapes with [four ranked language tables](../THIRD_PARTY_NOTICES.md). The scorer keeps prefix costs and dictionary offsets. It omits vendor-specific patterns and the upstream password list. Unicode handling and symbol normalization can differ from upstream.

The [entropy fixture](fixtures/literalentropy/) compares 14 findings with the default thresholds and 15 with [nine-byte truncation](fixtures/literalentropy/short.yml). Commit `b232e9d` matched 6 and 0 respectively. Gurf now matches both sets. Both configurations of the [combined-word fixture](fixtures/literalwords/) now require zero diagnostics. Commit `037fda6` reported one extra in each run.

The [ranking fixture](fixtures/literalrank/) has 31 artificial chart labels. With default settings, Gurf went from 28 findings to the same 6 as golangci-lint. With [nine-byte truncation and adjusted thresholds](fixtures/literalrank/short.yml), it went from 31 to the same 15. The comparison checks each occurrence, including its location, message and severity.

The [G408 fixture](fixtures/callbackstate/) checks 17 diagnostics on assignments and composite literals. Its local stub declares only a field of type `func()`. The comparison exercises closure writes, read-only captures, aliases, shadowed variables and suppression comments without running a service.

[Log message policy](fixtures/logpolicy/) compares 16 G706 findings. The fixture includes loop-carried values, parallel assignments, reassignment to constants, quoted strings and structured logging attributes. No sample functions are executed.

The [argument fixture](fixtures/argumentpolicy/) compares 10 findings for G701–G704. The [message and reader fixture](fixtures/formatpolicy/) compares 14 for G705 and G707–G710. Applying [high severity and confidence](fixtures/formatpolicy/high.yml) keeps 10. These checks use local declaration types and SSA definitions within a function. They do not model arbitrary wrappers, cross-package input flow or every third-party API. The eight-module benchmark still enables only G104 within gosec.

## Prepare the inputs

Use Rust, Go 1.27.5 and golangci-lint v2.14.0. Run these commands from the repository root. The checkout step needs network access and an empty `benchmarks/repos` directory. For existing checkouts at the same revisions, set `GURF_BENCH_REPOS` to their absolute parent directory and skip the checkout step.

```sh
cargo build --locked --release
cargo test --locked --manifest-path benchmarks/Cargo.toml
export GURF_BENCH_REPOS="$PWD/benchmarks/repos"
mkdir -p "$GURF_BENCH_REPOS"
while read -r rev name url
do
  git init -q "$GURF_BENCH_REPOS/$name" &&
    git -C "$GURF_BENCH_REPOS/$name" fetch --depth 1 "$url" "$rev" &&
    git -C "$GURF_BENCH_REPOS/$name" checkout -q --detach FETCH_HEAD || exit 1
done < benchmarks/revisions.txt
```

To cache dependencies, allow the Go toolchain to download modules. The Recipes checkout supplies a configuration file only. The go-zero repository supplies two module roots.

```sh
for dir in gin gorm fiber go-zero go-zero/tools/goctl gin-vue-admin/server go-admin go-zero-looklook
do
  (cd "$GURF_BENCH_REPOS/$dir" &&
    GOWORK=off CGO_ENABLED=0 go list -mod=readonly -deps -test ./... >/dev/null) || exit 1
done
```

## Compare

```sh
cargo run --locked --quiet --manifest-path benchmarks/Cargo.toml -- --types --eight --combined --diff
```

The driver matches each occurrence by module, linter, module-relative path, line, byte column, message and severity. The two tools can report identical positions more than once. A minus sign marks an issue reported only by golangci-lint. A plus sign marks one reported only by Gurf. Differences, failed commands, invalid reports or missing checks cause a nonzero exit.

For the [timings](../docs/combined-benchmark.csv), run `--combined` once to warm up and five more times. The total sums eight process times per tool, including startup and output capture. Fixture preparation and the driver's JSON parsing are outside the timers. The reference tool uses five workers, read-only dependencies and no network access. Per-line deduplication and issue count limits are off for both tools.

To include the 312 upstream schema and migration examples, download the matching upstream source and pass the path to the driver. This also runs `config verify` for all 61 gosec IDs and one invalid ID under both `includes` and `excludes`. These 124 configuration checks do not run the analyzers.

```sh
go mod download github.com/golangci/golangci-lint/v2@v2.14.0
cargo run --locked --quiet --manifest-path benchmarks/Cargo.toml -- \
  "$(go env GOMODCACHE)/github.com/golangci/golangci-lint/v2@v2.14.0"
```
