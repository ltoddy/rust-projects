# flightaway

> 这是一个个人使用的项目脚手架工具，主要通过 Vibe coding 方式实现。它可以帮助你快速初始化不同编程语言的项目结构和常用配置文件。

## 功能特性

目前支持以下两种语言的快速初始化：

- 🦀 **Rust**
    - 缺少 `Cargo.toml` 时执行 `cargo init --vcs none`，随后尝试 `git init`
    - 使用 Rust 模板创建 `.gitignore`，已有文件不覆盖
    - 自动生成 `rust-toolchain.toml`
    - 自动生成 `rustfmt.toml`

- 🐍 **Python**
    - 自动调用 `uv init` 初始化项目（如果 `pyproject.toml` 不存在）
    - 通过 `uv add --dev ruff ty` 将开发依赖写入 `pyproject.toml` 并提前安装
    - 自动生成 `justfile`，通过 `uv run` 使用项目环境中的工具执行检查和格式化

两种项目都会在根目录生成 `.gitattributes`，以统一文本文件的换行符为 LF；已有文件不会被覆盖。

## 依赖要求

在使用本脚手架生成的环境时，建议（或必须）安装以下工具：

- [Just](https://github.com/casey/just) - 用于运行 Python 项目 `justfile` 中定义的任务。
- [uv](https://github.com/astral-sh/uv) - Python 项目初始化强依赖此工具。

## 安装

作为一个 Rust 编写的命令行工具，你可以通过 `cargo` 直接从源码本地安装：

```bash
git clone https://github.com/ltoddy/rust-projects.git
cd rust-projects
cargo install --path apps/flightaway
```

## 使用方法

命令行基本语法为：

```bash
flightaway init <LANGUAGE> [PATH]
flightaway doctor
```

- `<LANGUAGE>`: 必填，支持 `rust` 或 `python`。
- `[PATH]`: 选填，项目目录路径，默认为当前目录 (`.`)。

### 命令

- `init` - 初始化新项目
- `doctor` - 检查环境依赖是否已安装

### 示例

**初始化 Rust 项目：**

```bash
# 在当前目录初始化
flightaway init rust

# 在指定目录初始化
flightaway init rust ./my-rust-app
```

**初始化 Python 项目：**

```bash
# 在当前目录初始化
flightaway init python

# 在指定目录初始化
flightaway init python ./my-python-app
```

## 技术栈

本项目本身使用 Rust 开发，核心依赖包括：

- `clap` - 强大的命令行参数解析器
- `colored` - 终端文本着色
