# dirsketch

`dirsketch` 是一个用 Rust 编写的命令行工具，像 `tree` 一样按层级列出目录和文件，并用颜色和图标区分不同类型的条目。输出末尾会统计列出的目录数和文件数，不计起始目录本身。

## 安装

从 [crates.io](https://crates.io/crates/dirsketch) 安装：

```bash
cargo install dirsketch
```

如果要从源码安装：

```bash
git clone https://github.com/ltoddy/rust-projects.git
cd rust-projects
cargo install --path apps/dirsketch
```

## 用法

```text
dirsketch [OPTIONS] [ENTRY]
```

`ENTRY` 是要查看的目录，默认是当前目录（`.`）。默认不限深度，隐藏项不显示；扫描时会遵循 `.gitignore` 和 `.ignore` 规则。

| 选项 | 说明 |
| --- | --- |
| `-L, --level <LEVEL>` | 限制最大深度。`-L 1` 只列出直属条目。 |
| `-a, --all` | 显示隐藏项，仍遵循忽略规则。 |
| `-f, --full-path` | 显示条目的路径而非仅显示名称；如果传入相对路径，显示的路径也是相对路径。 |
| `-h, --help` | 显示帮助。 |
| `-V, --version` | 显示版本。 |

```bash
dirsketch
dirsketch -L 2 apps/dirsketch
dirsketch -a -f apps/dirsketch
```

例如，在仓库根目录运行：

```console
$ dirsketch apps/dirsketch/src
src
|-- 🦀 args.rs
|-- 🦀 icons.rs
|-- 🦀 main.rs
`-- 🦀 walk.rs

0 directories, 4 files
```

## 许可证

[MIT](https://github.com/ltoddy/rust-projects/blob/main/LICENSE)
