# Gurf

[English](README.md) · **简体中文**

**像用 [Ruff](https://github.com/astral-sh/ruff) 一样检查 Go 项目。** 沿用熟悉的 [gofmt](https://pkg.go.dev/cmd/gofmt) 参数格式化代码，启动服务前就能发现 Gin、GORM、Fiber 和 go-zero 中的常见错误。Gurf 是单个原生 Rust 可执行文件，运行时无需安装 Go 工具链。

## 243 毫秒检查 3,066 个 Go 文件的格式

在 8 个 Go 仓库上，`gurf fmt --check` 耗时 **243 毫秒**，`gofmt -l` 耗时 **473 毫秒**。这次只读格式检查中，Gurf 每秒处理的文件数是 gofmt 的 **1.95 倍**。

![3,066 个 Go 文件的只读格式检查中位耗时。Gurf 243 毫秒，gofmt 473 毫秒。](docs/format-benchmark.svg)

两边标出了**相同的 72 个文件**，生成的 **72 份补丁完全一致**。分别写入临时副本后，3,066 个文件逐字节相同。再加上 `-s` 简化代码，结果依然一致。

单独运行 `gurf check --json`，检查这 3,066 个 Go 文件和 25 个 go-zero `.api` 文件，连同框架规则和静态检查在内，中位耗时 **688 毫秒**。

<details>
<summary>测试方法与仓库版本</summary>

测试环境为 Apple M5 Pro、macOS arm64、Gurf 0.2.0（Rust 1.100.1 release 构建）和 Go 1.27.5。每条命令先预热 1 次，再运行 5 次取中位数。计时包括进程启动、目录遍历、文件读取和输出捕获，排除复制与写入文件的时间。不同机器、代码和缓存状态下的结果会有差异。

两个格式化器使用内容相同的临时目录。保留 `_test.go`，跳过隐藏目录、`vendor`、`testdata`、`target`、`node_modules` 和符号链接。依次核对相对路径、逐文件补丁和写入结果。完整检查直接读取原始仓库，运行 Gurf 时清空 `PATH`。

[gin@27797b1](https://github.com/gin-gonic/gin/tree/27797b1555615c36e807deaa7fe0b8623475c425) · [gorm@ead4e04](https://github.com/go-gorm/gorm/tree/ead4e04ba7c6a49654649131e587133b1d9f3eca) · [fiber@7af275f](https://github.com/gofiber/fiber/tree/7af275fb055d313c5a93df376c1cc71c7ca0602b) · [go-zero@fb4b5a3](https://github.com/zeromicro/go-zero/tree/fb4b5a391509116c62f17dff7b1883ee4192bc79) · [gin-vue-admin@882042d](https://github.com/flipped-aurora/gin-vue-admin/tree/882042d0de697161a87a277a31346b9ee304ba21) · [go-zero-looklook@53b255b](https://github.com/Mikaelemmmm/go-zero-looklook/tree/53b255bfdfb7e33ab120b1e4136504d43af39b70) · [recipes@5ea59c2](https://github.com/gofiber/recipes/tree/5ea59c270ad1448e169dbbd211d2fcdb371e54b5) · [go-admin@78cf9fe](https://github.com/go-admin-team/go-admin/tree/78cf9feea9b54c2be277d0528933d296fe8e6b5d)

</details>

## 2.198 秒，22,914 条诊断逐条一致

Gurf 与 [golangci-lint v2.14.0](https://github.com/golangci/golangci-lint/releases/tag/v2.14.0) 在 8 个 Go 模块上运行[同一份 31 项配置](testdata/combined.yml)。**Gurf 耗时中位数为 2.198 秒，golangci-lint 为 6.326 秒**。这组任务上 Gurf 的处理速度是原版的 **2.88 倍**。

[计时的五轮](docs/combined-benchmark.csv)中，每轮 22,914 条诊断都匹配。我们逐条核对检查项、模块相对路径、行号、字节列号、消息和严重级别，重复项按出现次数计数。Gurf 在空 `PATH` 下运行，可读取本地依赖缓存。两边都把 `gosec` 限定为未处理错误规则 `G104`。

[8 项类型相关检查](testdata/types.yml)单独运行时，两边的 3,970 条诊断全部一致。它们已计入上述总数。另有 21 组类型和数据流样例共 167 条诊断逐条一致，包含[多级指针与堆别名](benchmarks/fixtures/ssaheap/)和[跨包调用](benchmarks/fixtures/ssacross/)。详见[复现步骤](benchmarks/README.md)和[逐模块结果](benchmarks/results.txt)。

<details>
<summary>复现 31 项检查的测速</summary>

使用上面列出的版本，分别进入 Gin、GORM、Fiber、go-zero、go-zero/tools/goctl、gin-vue-admin/server、go-admin 和 go-zero-looklook 的模块根目录。提前缓存 Go 依赖，将 `CFG` 设为 [combined.yml](testdata/combined.yml) 的绝对路径，分别运行以下命令。

```sh
GURF=$(command -v gurf)
GOWORK=off GOPROXY=off GOTOOLCHAIN=local CGO_ENABLED=0 GOMAXPROCS=5 \
  golangci-lint run --modules-download-mode=readonly -c "$CFG" -j 5 \
    --max-issues-per-linter=0 --max-same-issues=0 --uniq-by-line=false --output.json.path=stdout ./...
GOWORK=off CGO_ENABLED=0 PATH="" "$GURF" run --strict-config -c "$CFG" -j 5 \
    --max-issues-per-linter=0 --max-same-issues=0 --uniq-by-line=false --output.json.path=stdout ./...
```

发现问题时两个工具都会返回 1。每个工具先预热一轮，再测五轮。每轮累计 8 个进程的墙钟时间，包含启动和 JSON 输出。测试关闭条数限制和按行去重。这些模块也用于调试规则，其他项目和配置的结果可能不同。

早期测试保留了[四项配置](testdata/four.yml)的[计时记录](docs/four-benchmark.csv)、[五项配置](testdata/expanded.yml)的[计时记录](docs/lint-benchmark.csv)、[17 项配置](testdata/full.yml)的[计时记录](docs/full-benchmark.csv)和 [23 项配置](testdata/extended.yml)的[计时记录](docs/extended-benchmark.csv)。

</details>

## 安装

构建需要 Rust 1.98 或更高版本和 Cargo。可以从 GitHub 安装，也可以在 Gurf 源码目录运行 `cargo install --path . --locked`。

```sh
cargo install --git https://github.com/WwhdsOne/gurf.git --locked gurf
gurf --version
```

进入 Go 项目后，先用 `gurf check ./...` 检查代码，运行 `gurf fmt -d .` 预览改动，确认后再用 `gurf fmt -w .` 写入。

## 直接使用 golangci-lint 配置

`gurf run` 按配置报告格式问题，源码保持不变。`gurf fmt` 沿用 gofmt 的格式化行为。在 Go 模块内运行 `gurf run ./...` 会跳过独立子模块。需要一起检查时，可以显式加上子模块路径，例如 `gurf run ./... ./tools/goctl/...`。

保留原配置文件，在平时运行 [golangci-lint](https://golangci-lint.run/docs/configuration/file/) 的项目目录执行以下命令。

```sh
gurf config path
gurf config verify
gurf config audit
gurf run ./...
```

Gurf 自动查找 `.golangci.yml`、`.golangci.yaml`、`.golangci.json` 或 `.golangci.toml`。用 `-c 路径` 指定文件，或用 `--no-config` 跳过自动发现。整个过程不改写原文件，也不启动 Go。`gurf run` 按配置运行，`gurf check` 保留原有预设。

- `config verify` 使用[随程序内置的官方配置 Schema](schemas/) 离线校验文件，版本固定为 golangci-lint v2.14.0。未写版本号的旧配置按 v1 校验，并在内存中转换常用键。
- `config audit` 列出实际启用的原生检查和无法应用的显式配置。存在迁移警告时返回 1。建议先保留原 CI 任务，在自己的项目上核对结果。
- `run --strict-config` 遇到迁移警告会在扫描前返回 2。审计通过表示配置项已识别，具体规则仍可能给出与原版不同的诊断。
- 跨包分析读取当前模块、`go.work` 成员、`replace` 指向的本地源码、`vendor` 和模块缓存。依赖包和主包使用相同的构建标签。用 `GOWORK=off` 关闭工作区，或用绝对路径指定工作区文件。Gurf 不会启动 Go 或下载依赖。Gurf 会沿本地模块清单解析间接依赖。缓存缺失、深层递归类型及动态分派仍可能导致漏报。
- SA4017 沿同一 Go 模块内的直接调用追踪返回值。遇到递归环、动态分派或无法确认的副作用时，Gurf 会跳过判断。堆别名分析要求控制流合并后仍能确定指针目标。
- golangci-lint v2.14.0 的 61 个 `gosec` 规则编号中，Gurf 已为 60 个实现了检查逻辑。[G408](benchmarks/fixtures/callbackstate/) 在本地桩上核对了 17 条回调写入诊断。G407 仍未实现。建议在 CI 中保留原版安全检查。
- [G101](benchmarks/fixtures/literalrank/) 使用[四份英语词频和姓名数据](THIRD_PARTY_NOTICES.md)，结合大小写、重复字符和连续序列评分。[组合词样例](benchmarks/fixtures/literalwords/)的两条多报已消除。仍未包含上游口令表和厂商特定模式，部分符号和 Unicode 文本的评分可能有差异。JSON 输出会隐藏命中的源码行。
- 61 个编号的配置校验结果都与原版一致。如果生效的规则中仍有未实现的检查，`config audit` 会列出编号，`run --strict-config` 会以状态码 2 退出。详见[配置和诊断对照方法](benchmarks/README.md)。

```sh
gurf linters
gurf run --enable-only errcheck,staticcheck --tests=false ./...
gurf run -E gin,gorm,fiber,gozero --stats ./...
gurf run --new-from-patch changes.diff --whole-files ./...
gurf run --strict-config --output.json.path stdout ./...
```

`gurf run` 默认启用 `errcheck`、`govet`、`ineffassign`、`staticcheck` 和 `unused`。可通过 `-E`、`-D`、`--enable-only` 选择规则。需要局部豁免时，在行尾或声明上方写 `//nolint:errcheck // 原因`。补丁过滤直接读取统一差异文件，无需调用 Git。去掉 `--whole-files` 可只报告新增行。

CI 可以使用 `--json` 获取 Gurf 数组，也可以用 `--output.json.path stdout` 获取包含 `Issues` 和 `Report` 的对象。若仓库配置指定了报告文件路径，Gurf 会给出迁移警告，不会自动写入该路径。

## 在启动前发现 Gin 路由冲突

把下面的代码保存为 `routes.go`。格式已经正确了。你能一眼看出哪条路由注册了两次吗？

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

`Any` 已经注册了 `GET /health`。Gin 在注册第二个处理函数时就会 panic，根本等不到第一个请求。给代理换一条路径，或只注册它需要的方法即可。Gurf 检查这段代码时，无需启动 Gin 或下载项目依赖。

## 常用命令

| 命令 | 作用 |
| --- | --- |
| `gurf run ./...` | 读取项目的 golangci-lint 配置，按选择的原生规则检查。 |
| `gurf check ./...` | 一次检查格式、风格、vet 问题、框架和字段标签。 |
| `gurf ./...` | 只查框架以及 `validate`、`binding` 标签。 |
| `gurf fmt --check .` | 列出需要格式化的文件。有差异时返回 1，适合 CI。 |
| `gurf fmt -l .` | 沿用 gofmt 的列表模式，列出文件后返回 0。 |
| `gurf fmt -d .` | 输出统一差异补丁。与 Go 1.27 一样，有差异时返回 1。 |
| `gurf fmt -w .` | 格式化并写回 Go 文件。使用 `--write` 还会逐个打印改动路径。 |
| `gurf fmt -s -w .` | 简化并格式化代码。可先用 `-s -d` 预览。 |
| `gurf check --fix .` | 先写入格式调整，再报告其余问题。 |
| `gurf stats .` | 汇总文件数、问题数和各条规则的命中次数。 |

默认读取当前目录，可指定多个路径或用 `./...` 递归扫描。只有 `-w`、`--write` 和 `--fix` 会写文件。它们逐个替换 Go 文件，保留权限位，不改动 `.api`。如果中途出错，此前写入的改动仍会保留。

## 在 CI 中运行

在项目测试或 [golangci-lint](https://github.com/golangci/golangci-lint) 任务前运行 `gurf check --json --stats ./...`。标准输出是 JSON 数组，字段为 `file`、`line`、`column`、`code` 和 `message`。行号和字节列号从 1 开始。统计信息写到标准错误。

`gurf check` 通过时返回 **0**，发现问题返回 **1**，参数、读写或解析出错时返回 **2**。输入错误优先。

<details>
<summary>查看诊断编号与修复建议</summary>

- `FMT001` 指向格式化后发生变化的第一行。
- `STYLE001–003` 沿用 [revive](https://github.com/mgechev/revive) 的风格规范，分别检查 `+= 1` / `-= 1`、`range` 多余的第二个空标识符，以及错误消息末尾的标点或换行。
- `VET.*` 包括 [go vet](https://pkg.go.dev/cmd/vet) 中的常见诊断，如丢弃取消函数、可疑的格式字符串、无缓冲信号通道，以及同模块跨包初始化结构体时省略字段名。

| 编号 | 触发条件 | 如何处理 |
| --- | --- | --- |
| GORM001 | 可识别的 GORM 查询 `First/Last/Take/Find` 直接传入非指针结构体或切片字面量 | 传入可写的指针，如 `db.First(&user)` |
| GORM002 | `size`、`precision`、`scale`、`autoIncrementIncrement` 最终值无法解析成十进制整数 | 修正字段参数，避免落到默认值 |
| GORM003 | 同一单值配置在标签里重复且取值不同 | 保留有意设置的最终值。允许多个索引 |
| GIN001 | 同一块内同一路由对象重复注册方法和路径，含常见 `Any` 冲突 | 合并处理函数或修改路径 |
| GIN002 | `Handle` 方法名为空或包含非大写 ASCII 字母 | 例如改为 `GET` |
| FIBER001 | 可识别的注册缺少 handler 或中间件 | 添加处理函数 |
| FIBER002 | `Use` 传入多个独立前缀字符串 | 将前缀合为 `[]string` |
| FIBER003 | 处理函数的上下文指针形式与导入的 Fiber 主版本不符 | v2 用 `*fiber.Ctx`，v3 用 `fiber.Ctx` |
| ZERO001 | 同一 `.api` 文件的同方法路由形状冲突 | 路径参数改名不能消除冲突 |
| ZERO002 | 路径参数重名，或与本文件中可解析的请求类型 `path` 标签不符 | 让参数和标签一一对应 |
| ZERO003 | `.api` 方法或 Go 的 `rest.Route` 方法不在默认路由器支持范围内 | 核实使用的路由器和请求方法 |
| ZERO004 | 服务末尾的 `@handler` 缺少路由 | 补上路由或删除多余声明 |
| [V001](https://github.com/go-playground/validator/blob/v10.30.6/validator.go#L278-L366) | 对已知标量执行 `dive`，包括深入集合后再次对标量执行 | 标量去掉 `dive`，只在数组、切片或 map 处使用 |
| [V002](https://github.com/go-playground/validator/blob/v10.30.6/baked_in.go#L2128-L2211) | `required_if`、`excluded_if`、`required_unless`、`excluded_unless` 或 `skip_unless` 参数个数为奇数 | 按字段和值成对填写，例如 `required_if=Role 'team lead'` |
| [V003](https://github.com/go-playground/validator/blob/v10.30.6/validator_test.go#L12545-L12585) | 同一个 `required_if` 重复引用同名条件字段 | 检查业务条件，确认是否写错字段名。这个检查与旧版 validator 存在差异 |
| [V004](https://github.com/go-playground/validator/blob/v10.30.6/cache.go#L209-L245) | `keys` 位于规则开头，或前面是明确不可能代表 `dive` 的常见规则 | map 键校验可写为 `dive,keys,required,endkeys` |

</details>

## 实现原理

Gurf 借助 [gosyn](https://docs.rs/gosyn/0.3.0/gosyn/) 让 `dupl` 和 `funlen` 共用一棵语法树。Gurf 使用 [rasp-go](https://docs.rs/rasp-go/0.1.6/rasp_go/) 解析、格式化 Go 源码，并执行部分 vet 检查。其余 Rust 规则直接读取源码和本地声明，不执行业务代码。动态路由、构建约束、自定义校验器、类型别名和跨模块导入都可能影响判断。建议在 CI 中保留项目测试。

<details>
<summary>开发与验证</summary>

```sh
cargo test --locked
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
```

Go 差异算法、配置模式和拼写词典的授权信息见[第三方声明](THIRD_PARTY_NOTICES.md)。

</details>
