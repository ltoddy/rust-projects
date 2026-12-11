# tokstat

统计目录下文本文件经 tokenizer 处理后的 token 量。类似 cloc 统计代码行数，只是指标换成了 token。

## 输出

```console
$ tokstat --top 5 ~/github/ltoddy/aries
 TOKENS   SHARE  FILE
175,467   24.3%  scripts/uv.lock
117,447   16.3%  Cargo.lock
  6,922    1.0%  crates/aries-runtime/src/tools/grep/tests.rs
  5,078    0.7%  crates/aries-acp/src/v1/prompt/session_update.rs
  4,773    0.7%  crates/aries-runtime/src/tools/task.rs
… 还有 516 个文件
---------------------
720,810  100.0%  521 files, 5 skipped
```

结果按 token 数降序，路径相对传入的目录。`--top` 只限制展示的条数，不影响总计。

遍历目录时默认跳过隐藏项，并遵循 `.ignore` 和适用的 Git 忽略规则。这些过滤项不计入 `skipped`；
`skipped` 只统计已尝试计数但无法读取、未识别为 UTF-8 文本或分词失败的文件。遍历错误另记为 `dir errors`。

## 安装

```console
$ cargo install tokstat
```

从源码构建：

```console
$ git clone https://github.com/ltoddy/rust-projects.git
$ cd rust-projects
$ cargo install --path apps/tokstat
```

## 用法

```
Usage: tokstat [OPTIONS] [PATH]

Arguments:
  [PATH]

Options:
      --top <N>  最多展示的文件数，0 表示全部 [default: 20]
  -h, --help     Print help
  -V, --version  Print version
```

`PATH` 可以是目录或单个文件，默认统计当前工作目录。
