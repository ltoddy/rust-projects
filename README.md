# rust-projects

## 工具

- [cargo-cruft](apps/cargo-cruft) — 清理 Cargo `target` 目录中的残留构建产物和增量缓存
- [cloc](apps/cloc) — 统计目录下各语言的代码行、注释行与空行
- [dirsketch](apps/dirsketch) — 用颜色和图标展示目录结构
- [flightaway](apps/flightaway) — 初始化 Rust 和 Python 项目并检查环境依赖
- [tokstat](apps/tokstat) — 统计目录下文本文件经 tokenizer 处理后的 token 量

## 库

- [headmatter](crates/headmatter) — 切分文档头部的 frontmatter 与正文，零拷贝切片并可直接反序列化为结构体
- [tokio-jsonl](crates/tokio-jsonl) — 面向 tokio 的带缓冲、追加友好的 JSON Lines 读写
