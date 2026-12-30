use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

static ICONS: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    let mut icons = HashMap::new();
    icons.insert("cargo.toml", "📦");
    icons.insert("package.json", "📦");
    icons.insert("readme.md", "📖");
    icons.insert("dockerfile", "🐳");
    icons.insert("makefile", "⚙️");
    icons.insert(".gitignore", "🙈");
    icons.insert(".gitattributes", "🙈");
    icons.insert("license", "📄");
    icons.insert("changelog", "📝");
    icons.insert("contributing", "🤝");
    icons.insert("code_of_conduct", "📋");

    icons.insert("rs", "🦀");
    icons.insert("py", "🐍");
    icons.insert("js", "📜");
    icons.insert("ts", "📘");
    icons.insert("doc", "📘");
    icons.insert("docx", "📘");
    icons.insert("jsx", "⚛️");
    icons.insert("tsx", "⚛️");
    icons.insert("html", "🌐");
    icons.insert("css", "🎨");
    icons.insert("scss", "🎨");
    icons.insert("sass", "🎨");
    icons.insert("svg", "🎨");
    icons.insert("json", "📋");
    icons.insert("log", "📋");
    icons.insert("toml", "⚙️");
    icons.insert("ini", "⚙️");
    icons.insert("cfg", "⚙️");
    icons.insert("conf", "⚙️");
    icons.insert("exe", "⚙️");
    icons.insert("dll", "⚙️");
    icons.insert("so", "⚙️");
    icons.insert("dylib", "⚙️");
    icons.insert("md", "📖");
    icons.insert("sql", "🗄️");
    icons.insert("db", "🗄️");
    icons.insert("sqlite", "🗄️");
    icons.insert("sqlite3", "🗄️");
    icons.insert("sh", "🐚");
    icons.insert("bash", "🐚");
    icons.insert("zsh", "🐚");
    icons.insert("fish", "🐟");
    icons.insert("ps1", "💻");
    icons.insert("bat", "💻");
    icons.insert("cmd", "💻");
    icons.insert("jar", "☕");
    icons.insert("war", "☕");
    icons.insert("ear", "☕");
    icons.insert("class", "☕");
    icons.insert("java", "☕");
    icons.insert("kt", "🟣");
    icons.insert("scala", "🔴");
    icons.insert("go", "🐹");
    icons.insert("php", "🐘");
    icons.insert("rb", "💎");
    icons.insert("pl", "🐪");
    icons.insert("lua", "🌙");
    icons.insert("r", "📊");
    icons.insert("xls", "📊");
    icons.insert("xlsx", "📊");
    icons.insert("ods", "📊");
    icons.insert("csv", "📊");
    icons.insert("tsv", "📊");
    icons.insert("m", "🍎");
    icons.insert("swift", "🦉");
    icons.insert("dart", "🎯");
    icons.insert("elm", "🌳");
    icons.insert("clj", "🟢");
    icons.insert("hs", "🔷");
    icons.insert("ml", "🟠");
    icons.insert("fs", "🔵");
    icons.insert("vb", "🔵");
    icons.insert("cs", "🔵");
    icons.insert("cpp", "⚡");
    icons.insert("c", "⚡");
    icons.insert("h", "⚡");
    icons.insert("hpp", "⚡");
    icons.insert("cc", "⚡");
    icons.insert("cxx", "⚡");
    icons.insert("png", "🖼️");
    icons.insert("jpg", "🖼️");
    icons.insert("jpeg", "🖼️");
    icons.insert("gif", "🖼️");
    icons.insert("ico", "🖼️");
    icons.insert("bmp", "🖼️");
    icons.insert("tiff", "🖼️");
    icons.insert("webp", "🖼️");
    icons.insert("mp4", "🎬");
    icons.insert("avi", "🎬");
    icons.insert("mov", "🎬");
    icons.insert("wmv", "🎬");
    icons.insert("flv", "🎬");
    icons.insert("webm", "🎬");
    icons.insert("mkv", "🎬");
    icons.insert("mp3", "🎵");
    icons.insert("wav", "🎵");
    icons.insert("flac", "🎵");
    icons.insert("aac", "🎵");
    icons.insert("ogg", "🎵");
    icons.insert("zip", "📦");
    icons.insert("rar", "📦");
    icons.insert("7z", "📦");
    icons.insert("tar", "📦");
    icons.insert("gz", "📦");
    icons.insert("bz2", "📦");
    icons.insert("xz", "📦");
    icons.insert("pdf", "📕");
    icons.insert("ppt", "📽️");
    icons.insert("pptx", "📽️");
    icons.insert("odp", "📽️");
    icons.insert("lock", "🔒");
    icons.insert("key", "🔑");
    icons.insert("pem", "🔐");
    icons.insert("crt", "🔐");
    icons.insert("p12", "🔐");
    icons.insert("pfx", "🔐");
    icons
});

pub fn get_icon_by_path(path: impl AsRef<Path>, is_dir: bool) -> &'static str {
    // is_dir 作为参数是因为, PathBuf.is_dir() 会进行一次系统调用(io)

    if is_dir {
        return "📁";
    }

    let path = path.as_ref();
    if let Some(name) = path.file_name().and_then(|name| name.to_str())
        && let Some(icon) = ICONS.get(name.to_ascii_lowercase().as_str())
    {
        return icon;
    }
    let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else { return "📁" };

    ICONS.get(extension.to_ascii_lowercase().as_str()).unwrap_or(&"📁")
}
