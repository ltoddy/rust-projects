# cargo-cruft

不带选项的 `cargo clean` 会清空构建目录；`cargo-cruft` 根据当前锁文件和磁盘上的构建目录，只挑出以下四类清理候选。这些是启发式判定，不保证候选以后都不会被
Cargo 复用：

- **packages that left Cargo.lock** —— 按包名与能从 `.d` 文件推断出的版本匹配，在当前 `Cargo.lock` 中找不到对应的包；不比对包来源。
- **units whose artifacts are gone** —— `out` 目录存在，但没找到 `.d` 依赖信息以外的普通文件。
- **leftovers no build owns** —— `build/<package>/<hash>` 目录下没有 `fingerprint` 目录。
- **incremental data** —— 已识别出构建单元的 profile 下，匹配 `<crate>-<hash>` 命名的增量缓存；清理后后续构建可能变慢。

> **没有预览模式。** `cargo cruft` 会在打印报告后立即删除候选项，不等待确认。
> 额外参数会被忽略，`cargo cruft --help` 和 `cargo cruft --dry-run` 同样可能触发删除。

## 输出

```console
$ cargo cruft
target: /Users/me/github/myapp/target
size:   4.6 MiB

packages that left Cargo.lock:
  aarch64-apple-darwin/release:
    serde                                           1 unit  900.0 KiB
  debug:
    serde 1.0.219                                   1 unit    2.0 MiB

units whose artifacts are gone:
  debug:
    regex                                           1 unit  512.0 KiB

leftovers no build owns:
  debug:
    3c6f8e2b0d1a5f47                                1 unit  256.0 KiB

incremental data:
  debug:
    myapp                                           1 config  700.0 KiB
    regex                                           1 config  300.0 KiB

reclaimable: 4.6 MiB of 4.6 MiB
deleted 7 paths, freed 4.6 MiB
```

先按 profile 分组、再按对象名聚合，右侧是各条目预计可回收的磁盘空间；每个 profile 下每类只展示可回收空间最大的 12 条。
未展示的候选项也会被清理。

条目名的来源各不相同：`serde 1.0.219` 的版本号是从 dep-info 文件里反推出来的（目录名只带包名和哈希）；`3c6f8e2b0d1a5f47`
是没有归主的残留，只能显示哈希目录名；`incremental` 下的目录名形如 `<crate>-<hash>`，按 crate 名聚合。

## 安装

```console
$ cargo install cargo-cruft
```

从源码构建：

```console
$ git clone https://github.com/ltoddy/rust-projects.git
$ cd rust-projects
$ cargo install --path apps/cargo-cruft
```

## 用法

```
Usage: cargo cruft
```

在包含 `target/` 和 `Cargo.lock` 的项目或工作区根目录运行。程序只检查当前目录，不向上查找工作区根目录，也不读取 Cargo 的自定义
target 或 build 目录设置。
`target/` 不存在时直接退出；`Cargo.lock` 读不到时会发出警告，跳过离开锁文件的包这一类，仍会清理其余候选项。

## 细节

- Unix 上按 `st_blocks` 统计空间，同一 inode 只计一次。`<profile>/` 和 `<profile>/examples/`
  中识别到的产物硬链接会随对应单元删除；如果还有不在删除范围内的硬链接，相应空间不会计入可回收空间。其他平台按路径区分文件，以文件长度向上取整到
  4 KiB 估算。
- 带有 `run-build-script-*` fingerprint JSON 的构建单元不参与 `units whose artifacts are gone` 的判定。
- 扫描前必须打开每个已识别 profile 的 `.cargo-lock` 并取得独占锁。任意一个锁文件缺失、无法打开或无法加锁，都会在扫描和删除之前退出。
- 退出码：`0` 表示清理成功或没有可清理项；`1` 表示执行失败，例如无法加锁或有路径删除失败，错误写入 stderr。

## 范围

候选项来自 `<profile>/build` 和 `<profile>/incremental`；`target/doc`、`target/package` 等不在清理范围内。
构建单元只支持 `build/<package>/<hash>/fingerprint` 这一新版布局，其中 `<hash>` 是 16 位十六进制字符串。旧布局
`build/<package>-<hash>` 不会被识别为构建单元；如果一个 profile 里没有识别出带 fingerprint JSON 的构建单元，也不会清理该
profile 的增量缓存。

目录中出现 `.cargo-lock`、`build`、`incremental`、`deps`、`.fingerprint` 中的任一标记即可识别为 profile；
`target/<triple>/<profile>` 下的交叉编译产物也会单独统计。

此工具不会仅因 Cargo feature 组合或 `[profile]` 改动就判定旧单元应被删除，也不会清理 `target/tmp` 等 Cargo 临时目录。如需彻底清理，使用
`cargo clean`。
